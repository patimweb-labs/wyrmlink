//! Moves packets between the network adapter and the relay.
use crate::filter::{Direction, Filter, Refusal};
use crate::link::Link;
use crate::probe::{self, Kind, Probe, Quality};
use anyhow::{Result, ensure};
use boringtun::noise::{Tunn, TunnResult};
use boringtun::x25519::{PublicKey, StaticSecret};
use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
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
    /// From the invitation. Without it no handshake succeeds.
    pub shared: Option<[u8; 32]>,
}
/// Changes while the round is running.
pub enum Order {
    Add(Peer),
    /// Nothing more goes to or comes from this seat.
    Remove(u8),
}
/// Why the engine stopped.
#[derive(Debug)]
pub enum End {
    /// The relay is gone. After `relink` it can go on.
    Way(anyhow::Error),
    Device(std::io::Error),
}
impl From<std::io::Error> for End {
    fn from(e: std::io::Error) -> Self {
        End::Device(e)
    }
}
impl From<anyhow::Error> for End {
    fn from(e: anyhow::Error) -> Self {
        End::Way(e)
    }
}
impl From<quinn::ConnectionError> for End {
    fn from(e: quinn::ConnectionError) -> Self {
        End::Way(e.into())
    }
}
#[derive(Default, Clone, Debug)]
pub struct Numbers {
    pub received: u64,
    pub sent: u64,
    pub too_large: u64,
    /// Not from a known key, or changed on the way.
    pub undecipherable: u64,
    pub refused: HashMap<(Side, Refusal), u64>,
    /// Seats whose key was confirmed by a handshake and who are still heard.
    pub connected: Vec<u8>,
    pub received_bytes: u64,
    pub sent_bytes: u64,
    pub seats: BTreeMap<u8, Measured>,
}
/// One partner. Only packets of the game count, not our own.
#[derive(Default, Clone, Copy, Debug)]
pub struct Measured {
    pub received: u64,
    pub sent: u64,
    pub received_bytes: u64,
    pub sent_bytes: u64,
    pub quality: Quality,
    /// Since the keys were last agreed on.
    pub handshake: Option<Duration>,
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
    probe: Probe,
    heard: Option<Instant>,
    /// The guest has asked for keys once. After that the timers take over.
    greeted: bool,
}
/// Partners send something every second.
const SILENT: Duration = Duration::from_secs(10);
pub struct Engine<D> {
    device: D,
    link: Link,
    secret: StaticSecret,
    me: Ipv4Addr,
    open: Vec<Opening>,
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
        let mut me = Self {
            device,
            link,
            secret,
            me,
            open,
            partners: BTreeMap::new(),
            numbers: Arc::default(),
        };
        peers.into_iter().try_for_each(|p| me.add(p))?;
        Ok(me)
    }
    pub fn add(&mut self, p: Peer) -> Result<()> {
        ensure!(
            may_talk(self.link.seat, p.seat),
            "Gäste erreichen nur den Gastgeber"
        );
        let (guest, host) = if self.link.seat == HOST {
            (p.address, self.me)
        } else {
            (self.me, p.address)
        };
        let mut others = self.partners.values();
        ensure!(
            others.all(|o| o.address != p.address) && p.address != self.me,
            "Adresse doppelt vergeben"
        );
        ensure!(!self.partners.contains_key(&p.seat), "Platz doppelt");
        let index = p.seat as u32 + 1;
        let secret = self.secret.clone();
        let partner = Partner {
            tunnel: Tunn::new(secret, p.key, p.shared, Some(20), index, None),
            filter: Filter::new(guest, host, self.open.clone()),
            address: p.address,
            probe: Probe::default(),
            heard: None,
            greeted: self.link.seat == HOST,
        };
        self.partners.insert(p.seat, partner);
        Ok(())
    }
    /// Forgets the keys of this seat and everything that was open with it.
    pub fn remove(&mut self, seat: u8) {
        self.partners.remove(&seat);
        self.count(|n| {
            n.connected.retain(|s| *s != seat);
            n.seats.remove(&seat);
        });
    }
    /// To measure the way to the relay.
    pub fn way_there(&self) -> quinn::Connection {
        self.link.connection.clone()
    }
    pub fn relink(&mut self, link: Link) -> Result<()> {
        ensure!(link.seat == self.link.seat, "Anderer Platz");
        self.link = link;
        Ok(())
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
    /// Runs until the relay or the adapter is gone, or nobody gives orders any more.
    pub async fn run(&mut self, orders: &mut mpsc::Receiver<Order>) -> Result<(), End> {
        let mut packet = vec![0; 65536];
        let mut out = vec![0; 65536 + 32];
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        loop {
            tokio::select! {
                // Removing somebody comes before the packets of that person.
                biased;
                o = orders.recv() => match o {
                    Some(Order::Add(p)) => self.add(p)?,
                    Some(Order::Remove(seat)) => self.remove(seat),
                    None => return Ok(()),
                },
                _ = tick.tick() => self.timers(&mut out)?,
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
        let bytes = packet.len() as u64;
        self.count(|n| {
            n.sent += 1;
            n.sent_bytes += bytes;
            let m = n.seats.entry(seat).or_default();
            m.sent += 1;
            m.sent_bytes += bytes;
        });
        Ok(())
    }
    async fn arrive(&mut self, seat: u8, data: &[u8], out: &mut [u8]) -> Result<(), End> {
        let way = self.way(false);
        let Some(p) = self.partners.get_mut(&seat) else {
            self.count(|n| n.undecipherable += 1);
            return Ok(());
        };
        let me = self.me;
        let mut input = data;
        loop {
            let done = p.tunnel.decapsulate(None, input, out);
            if !matches!(done, TunnResult::Err(_)) {
                p.heard = Some(Instant::now())
            }
            match done {
                TunnResult::WriteToNetwork(m) => {
                    if !self.link.send(seat, m)? {
                        self.numbers.lock().unwrap().too_large += 1
                    }
                    // There may be more that waited for the handshake.
                    input = &[];
                }
                TunnResult::WriteToTunnelV4(m, _) => {
                    let now = Instant::now();
                    match probe::read(m, p.address, me) {
                        Some((Kind::Ask, number)) => {
                            if let Some(a) = p.probe.answer(me, p.address, number, now)
                                && let TunnResult::WriteToNetwork(m) = p.tunnel.encapsulate(&a, out)
                            {
                                self.link.send(seat, m)?;
                            }
                            return Ok(());
                        }
                        Some((Kind::Answer, number)) => {
                            p.probe.answered(number, now);
                            return Ok(());
                        }
                        None => (),
                    }
                    let verdict = p.filter.check(way, m, Instant::now());
                    self.count(|n| match verdict {
                        Ok(()) => {
                            let bytes = m.len() as u64;
                            n.received += 1;
                            n.received_bytes += bytes;
                            let s = n.seats.entry(seat).or_default();
                            s.received += 1;
                            s.received_bytes += bytes;
                        }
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
        let now = Instant::now();
        let mut connected = vec![];
        for (&seat, p) in &mut self.partners {
            // Not only with the first packet of the game.
            if !std::mem::replace(&mut p.greeted, true)
                && let TunnResult::WriteToNetwork(m) =
                    p.tunnel.format_handshake_initiation(out, false)
            {
                self.link.send(seat, m)?;
            }
            if let TunnResult::WriteToNetwork(m) = p.tunnel.update_timers(out) {
                self.link.send(seat, m)?;
            }
            // Keys change every two minutes. Older than three means gone.
            let handshake = p.tunnel.stats().0;
            let keys = handshake.is_some_and(|age| age < Duration::from_secs(180));
            if keys
                && let Some(a) = p.probe.ask(self.me, p.address, now)
                && let TunnResult::WriteToNetwork(m) = p.tunnel.encapsulate(&a, out)
            {
                self.link.send(seat, m)?;
            }
            let near = |t| now.saturating_duration_since(t) < SILENT;
            if keys && p.heard.is_some_and(near) {
                connected.push(seat)
            }
            let mut n = self.numbers.lock().unwrap();
            let m = n.seats.entry(seat).or_default();
            (m.quality, m.handshake) = (p.probe.quality(now), handshake);
        }
        self.numbers.lock().unwrap().connected = connected;
        Ok(())
    }
}
