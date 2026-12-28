//! The way to the relay: QUIC datagrams with the place of the other end in
//! front. The relay sees only what WireGuard has already encrypted.
use anyhow::{Context, Result, bail, ensure};
use quinn::crypto::rustls::QuicClientConfig;
use quinn::{ClientConfig, Connection, Endpoint, TransportConfig};
use rustls::RootCertStore;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use wyrmlink_core::{LARGEST_DATAGRAM, QUIC_MTU, RELAY_PROTOCOL, SEATS, Secret};

pub struct Link {
    pub connection: Connection,
    pub seat: u8,
    _endpoint: Endpoint,
}
impl Link {
    pub async fn connect(
        relay: SocketAddr,
        name: &str,
        roots: RootCertStore,
        ticket: &Secret,
    ) -> Result<Self> {
        let mut crypto = rustls::crypto::aws_lc_rs::default_provider();
        // Both ends are ours, so there is no weaker choice to fall back to.
        crypto.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768];
        let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(crypto))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_root_certificates(roots)
            .with_no_client_auth();
        tls.alpn_protocols = vec![RELAY_PROTOCOL.to_vec()];
        let mut transport = TransportConfig::default();
        transport
            .initial_mtu(QUIC_MTU)
            .keep_alive_interval(Some(Duration::from_secs(5)))
            .max_idle_timeout(Some(Duration::from_secs(15).try_into()?))
            // Old game data is worth nothing: do not pile it up.
            .datagram_send_buffer_size(64 << 10);
        let mut config = ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls)?));
        config.transport_config(Arc::new(transport));
        let here: SocketAddr = match relay {
            SocketAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
            SocketAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
        };
        let endpoint = Endpoint::client(here)?;
        let connection = endpoint
            .connect_with(config, relay, name)?
            .await
            .context("Relay nicht erreichbar")?;
        let (mut send, mut receive) = connection.open_bi().await?;
        send.write_all(&ticket.0).await?;
        send.finish()?;
        let mut seat = [0];
        receive
            .read_exact(&mut seat)
            .await
            .context("Das Relay hat die Berechtigung abgelehnt")?;
        ensure!(seat[0] < SEATS, "Unerwartete Antwort des Relays");
        // Better a clear message now than packets that vanish later.
        let fits = connection.max_datagram_size().unwrap_or(0);
        if fits < LARGEST_DATAGRAM {
            bail!("Pakete bis {LARGEST_DATAGRAM} Byte nötig, der Weg erlaubt {fits}")
        }
        Ok(Self {
            connection,
            seat: seat[0],
            _endpoint: endpoint,
        })
    }
    /// False if the packet does not fit through the way any more.
    pub fn send(&self, to: u8, packet: &[u8]) -> Result<bool> {
        let mut m = Vec::with_capacity(packet.len() + 1);
        m.push(to);
        m.extend(packet);
        match self.connection.send_datagram(m.into()) {
            Ok(()) => Ok(true),
            Err(quinn::SendDatagramError::TooLarge) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
}
/// The one certificate the server has told us about, and no other.
pub fn only(der: Vec<u8>) -> Result<RootCertStore> {
    let mut one = RootCertStore::empty();
    one.add(der.into())?;
    Ok(one)
}
/// Certificates in PEM form that the relay is checked against.
pub fn roots(pem: &[u8]) -> Result<RootCertStore> {
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    let mut all = RootCertStore::empty();
    for c in CertificateDer::pem_slice_iter(pem) {
        all.add(c?)?
    }
    ensure!(!all.is_empty(), "Kein Zertifikat gefunden");
    Ok(all)
}
