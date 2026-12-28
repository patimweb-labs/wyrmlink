//! The relay: passes encrypted packets on between the host and its guests.
//! It cannot read them, and it is no open door to other addresses.
use anyhow::{Context, Result, ensure};
use quinn::crypto::rustls::QuicServerConfig;
use quinn::{Connection, Endpoint, ServerConfig, TransportConfig, VarInt};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde::Deserialize;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wyrmlink_core::{LARGEST_DATAGRAM, QUIC_MTU, RELAY_PROTOCOL, SEATS, Secret, may_talk};

/// Bytes per second one device may send, and at once.
const RATE: f64 = 2_500_000.;
const BURST: f64 = 300_000.;
const MOST_CONNECTIONS: usize = 512;
const REFUSED: VarInt = VarInt::from_u32(1);
const REPLACED: VarInt = VarInt::from_u32(2);

/// Permission of one device to use one seat of one round.
#[derive(Clone, Deserialize)]
pub struct Ticket {
    pub ticket: Secret,
    pub room: u64,
    pub seat: u8,
}
type Seats = Mutex<HashMap<(u64, u8), Connection>>;
struct Relay {
    tickets: Mutex<HashMap<Secret, (u64, u8)>>,
    seats: Seats,
}
pub struct Running {
    endpoint: Endpoint,
    relay: Arc<Relay>,
    pub address: SocketAddr,
}
impl Running {
    /// Lets one more device in.
    pub fn grant(&self, t: Ticket) -> Result<()> {
        ensure!(t.seat < SEATS, "Platz {} gibt es nicht", t.seat);
        let mut known = self.relay.tickets.lock().unwrap();
        let taken = known.values().any(|v| *v == (t.room, t.seat));
        ensure!(!taken, "Platz {} doppelt vergeben", t.seat);
        ensure!(!known.contains_key(&t.ticket), "Berechtigung doppelt");
        known.insert(t.ticket, (t.room, t.seat));
        Ok(())
    }
    /// Takes the permission back and ends the connection at once.
    pub fn revoke(&self, room: u64, seat: u8) {
        let place = (room, seat);
        self.relay
            .tickets
            .lock()
            .unwrap()
            .retain(|_, v| *v != place);
        if let Some(c) = self.relay.seats.lock().unwrap().remove(&place) {
            c.close(REFUSED, b"")
        }
    }
    pub fn close(&self) {
        self.endpoint.close(VarInt::from_u32(0), b"");
    }
    pub async fn wait(&self) {
        self.endpoint.wait_idle().await
    }
}
pub fn start(
    listen: SocketAddr,
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
    tickets: Vec<Ticket>,
) -> Result<Running> {
    let mut crypto = rustls::crypto::aws_lc_rs::default_provider();
    // Both ends are ours, so there is no weaker choice to fall back to.
    crypto.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768];
    let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(crypto))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(chain, key)?;
    tls.alpn_protocols = vec![RELAY_PROTOCOL.to_vec()];
    let mut transport = TransportConfig::default();
    transport
        .initial_mtu(QUIC_MTU)
        .max_concurrent_bidi_streams(1u8.into())
        .max_concurrent_uni_streams(0u8.into())
        .stream_receive_window(1024u32.into())
        .max_idle_timeout(Some(Duration::from_secs(15).try_into()?))
        .datagram_send_buffer_size(256 << 10);
    let mut config = ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls)?));
    config.transport_config(Arc::new(transport));
    let relay = Arc::new(Relay {
        tickets: Default::default(),
        seats: Default::default(),
    });
    let endpoint = Endpoint::server(config, listen).context("Port belegt?")?;
    let address = endpoint.local_addr()?;
    let running = Running {
        endpoint: endpoint.clone(),
        relay: relay.clone(),
        address,
    };
    for t in tickets {
        running.grant(t)?
    }
    let door = endpoint;
    tokio::spawn(async move {
        while let Some(incoming) = door.accept().await {
            if door.open_connections() >= MOST_CONNECTIONS {
                incoming.refuse();
                continue;
            }
            // A made-up address costs its sender a second packet first.
            if !incoming.remote_address_validated() && incoming.may_retry() {
                let _ = incoming.retry();
                continue;
            }
            let relay = relay.clone();
            tokio::spawn(async move {
                let Ok(c) = incoming.await else { return };
                let _ = serve(&relay, c).await;
            });
        }
    });
    Ok(running)
}
async fn enter(relay: &Relay, c: &Connection) -> Result<(u64, u8)> {
    let (mut send, mut receive) = c.accept_bi().await?;
    let mut ticket = [0; 32];
    receive.read_exact(&mut ticket).await?;
    let place = relay.tickets.lock().unwrap().get(&Secret(ticket)).copied();
    let place = place.context("ticket")?;
    send.write_all(&[place.1]).await?;
    send.finish()?;
    Ok(place)
}
async fn serve(relay: &Relay, c: Connection) -> Result<()> {
    let place = tokio::time::timeout(Duration::from_secs(5), enter(relay, &c)).await;
    let Ok(Ok((room, seat))) = place else {
        c.close(REFUSED, b"");
        return Ok(());
    };
    let old = {
        // Taken back in this very moment? Both locks, in the order of `revoke`.
        let tickets = relay.tickets.lock().unwrap();
        if !tickets.values().any(|v| *v == (room, seat)) {
            c.close(REFUSED, b"");
            return Ok(());
        }
        relay.seats.lock().unwrap().insert((room, seat), c.clone())
    };
    if let Some(old) = old {
        old.close(REPLACED, b"")
    }
    let (mut left, mut at) = (BURST, Instant::now());
    while let Ok(m) = c.read_datagram().await {
        let now = Instant::now();
        left = (left + now.duration_since(at).as_secs_f64() * RATE).min(BURST);
        at = now;
        if m.len() < 33 || m.len() > LARGEST_DATAGRAM || left < m.len() as f64 {
            continue;
        }
        left -= m.len() as f64;
        let to = m[0];
        if !may_talk(seat, to) {
            continue;
        }
        let other = relay.seats.lock().unwrap().get(&(room, to)).cloned();
        if let Some(other) = other {
            let mut out = m.to_vec();
            out[0] = seat;
            let _ = other.send_datagram(out.into());
        }
    }
    let mut seats = relay.seats.lock().unwrap();
    if seats
        .get(&(room, seat))
        .is_some_and(|o| o.stable_id() == c.stable_id())
    {
        seats.remove(&(room, seat));
    }
    Ok(())
}
