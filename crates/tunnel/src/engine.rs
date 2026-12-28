//! Moves packets between the network adapter and the relay.
use crate::filter::{Direction, Filter, Refusal};
use crate::link::Link;
use anyhow::{Result, ensure};
use boringtun::noise::{Tunn, TunnResult};
use boringtun::x25519::{PublicKey, StaticSecret};
use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wyrmlink_core::{HOST, Opening, may_talk};

/// The network adapter, or something that stands in for it in a test.
pub trait Device {
    fn receive(&self, buf: &mut [u8]) -> impl Future<Output = std::io::Result<usize>> + Send;
    fn send(&self, packet: &[u8]) -> impl Future<Output = std::io::Result<()>> + Send;
}
pub struct Peer {
    pub seat: u8,
    pub key: PublicKey,
    pub address: Ipv4Addr,
}
#[derive(Default, Clone, Debug)]
pub struct Numbers {
    pub received: u64,
    pub sent: u64,
    pub too_large: u64,
    /// Not from a known key, or changed on the way.
    pub undecipherable: u64,
    pub refused: HashMap<(Side, Refusal), u64>,
    /// Seats whose key was confirmed by a handshake.
    pub connected: Vec<u8>,
}
/// Where a packet came from that was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Here,
    There,
}
struct Partner {
    tunnel: Tunn,
    filter: Filter,
    address: Ipv4Addr,
}
pub struct Engine<D> {
    device: D,
    link: Link,
    partners: BTreeMap<u8, Partner>,
    numbers: Arc<Mutex<Numbers>>,
}
impl<D: Device> Engine<D> {
    pub fn new(
        device: D,
        link: Link,
        secret: StaticSecret,
        me: Ipv4Addr,
        peers: Vec<Peer>,
        open: Vec<Opening>,
    ) -> Result<Self> {
        let mut partners = BTreeMap::new();
        for p in peers {
            ensure!(
                may_talk(link.seat, p.seat),
                "Gäste erreichen nur den Gastgeber"
            );
            let (guest, host) = if link.seat == HOST {
                (p.address, me)
            } else {
                (me, p.address)
            };
            let tunnel = Tunn::new(
                secret.clone(),
                p.key,
                None,
                Some(20),
                p.seat as u32 + 1,
                None,
            );
            let partner = Partner {
                tunnel,
                filter: Filter::new(guest, host, open.clone()),
                address: p.address,
            };
            ensure!(
                partners.values().all(|o: &Partner| o.address != p.address) && p.address != me,
                "Adresse doppelt vergeben"
            );
            ensure!(partners.insert(p.seat, partner).is_none(), "Platz doppelt");
        }
        Ok(Self {
            device,
            link,
            partners,
            numbers: Arc::default(),
        })
    }
    pub fn numbers(&self) -> Arc<Mutex<Numbers>> {
        self.numbers.clone()
    }
    fn way(&self, outward: bool) -> Direction {
        if (self.link.seat == HOST) == outward {
            Direction::ToGuest
        } else {
            Direction::ToHost
        }
    }
    fn count(&self, change: impl FnOnce(&mut Numbers)) {
        change(&mut self.numbers.lock().unwrap())
    }
    fn deliver(&self, seat: u8, packet: &[u8]) -> Result<()> {
        if !self.link.send(seat, packet)? {
            self.count(|n| n.too_large += 1)
        }
        Ok(())
    }
    /// Runs until the relay or the adapter is gone.
    pub async fn run(&mut self) -> Result<()> {
        let mut packet = vec![0; 65536];
        let mut out = vec![0; 65536 + 32];
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        loop {
            tokio::select! {
                m = self.link.connection.read_datagram() => {
                    let m = m?;
                    if let Some((&seat, data)) = m.split_first() {
                        self.arrive(seat, data, &mut out).await?
                    }
                }
                n = self.device.receive(&mut packet) => {
                    let n = n?;
                    self.leave(&packet[..n], &mut out)?
                }
                _ = tick.tick() => self.timers(&mut out)?,
            }
        }
    }
    fn leave(&mut self, packet: &[u8], out: &mut [u8]) -> Result<()> {
        let refuse = |n: &mut Numbers, r| *n.refused.entry((Side::Here, r)).or_default() += 1;
        let Some(to) = Tunn::dst_address(packet) else {
            self.count(|n| refuse(n, Refusal::Malformed));
            return Ok(());
        };
        let way = self.way(true);
        let Some((&seat, p)) = self.partners.iter_mut().find(|(_, p)| p.address == to) else {
            self.count(|n| refuse(n, Refusal::Address));
            return Ok(());
        };
        if let Err(r) = p.filter.check(way, packet, Instant::now()) {
            self.count(|n| refuse(n, r));
            return Ok(());
        }
        if let TunnResult::WriteToNetwork(m) = p.tunnel.encapsulate(packet, out) {
            self.deliver(seat, m)?
        }
        self.count(|n| n.sent += 1);
        Ok(())
    }
    async fn arrive(&mut self, seat: u8, data: &[u8], out: &mut [u8]) -> Result<()> {
        let way = self.way(false);
        let Some(p) = self.partners.get_mut(&seat) else {
            self.count(|n| n.undecipherable += 1);
            return Ok(());
        };
        let mut input = data;
        loop {
            match p.tunnel.decapsulate(None, input, out) {
                TunnResult::WriteToNetwork(m) => {
                    if !self.link.send(seat, m)? {
                        self.numbers.lock().unwrap().too_large += 1
                    }
                    // There may be more that waited for the handshake.
                    input = &[];
                }
                TunnResult::WriteToTunnelV4(m, _) => {
                    let verdict = p.filter.check(way, m, Instant::now());
                    self.count(|n| match verdict {
                        Ok(()) => n.received += 1,
                        Err(r) => *n.refused.entry((Side::There, r)).or_default() += 1,
                    });
                    if verdict.is_ok() {
                        self.device.send(m).await?
                    }
                    return Ok(());
                }
                TunnResult::WriteToTunnelV6(..) => {
                    let mut n = self.numbers.lock().unwrap();
                    *n.refused
                        .entry((Side::There, Refusal::Malformed))
                        .or_default() += 1;
                    return Ok(());
                }
                TunnResult::Err(_) => {
                    self.numbers.lock().unwrap().undecipherable += 1;
                    return Ok(());
                }
                TunnResult::Done => return Ok(()),
            }
        }
    }
    fn timers(&mut self, out: &mut [u8]) -> Result<()> {
        let mut connected = vec![];
        for (&seat, p) in &mut self.partners {
            if let TunnResult::WriteToNetwork(m) = p.tunnel.update_timers(out) {
                self.link.send(seat, m)?;
            }
            // Keys change every two minutes. Older than three means gone.
            if p.tunnel
                .stats()
                .0
                .is_some_and(|age| age < Duration::from_secs(180))
            {
                connected.push(seat)
            }
        }
        self.numbers.lock().unwrap().connected = connected;
        Ok(())
    }
}
