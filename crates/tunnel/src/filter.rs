//! Decides about every packet, on both ends. Guests open connections to the
//! ports of the round, the host only answers.
use etherparse::{NetSlice, SlicedPacket, TransportSlice};
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};
use wyrmlink_core::{Opening, Protocol};

const UDP_IDLE: Duration = Duration::from_secs(60);
const TCP_IDLE: Duration = Duration::from_secs(2 * 3600);
/// After an end was announced, for what is still on its way.
const TCP_ENDING: Duration = Duration::from_secs(30);
/// A connection that nobody answered.
const TCP_OPENING: Duration = Duration::from_secs(30);
const MOST_FLOWS: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Refusal {
    /// Not a complete IPv4 packet without options.
    Malformed,
    Fragment,
    Protocol,
    Address,
    Port,
    /// Nobody asked for this answer.
    Unasked,
    TooMany,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    ToHost,
    ToGuest,
}
#[derive(PartialEq, Eq, Hash, Clone, Copy)]
struct Flow {
    protocol: Protocol,
    guest: u16,
    host: u16,
}
struct Seen {
    at: Instant,
    keep: Duration,
    /// An end was announced. From then on nothing makes it last longer.
    ending: bool,
}
/// One guest and the host. The state is separate on each end.
pub struct Filter {
    guest: Ipv4Addr,
    host: Ipv4Addr,
    open: Vec<Opening>,
    flows: HashMap<Flow, Seen>,
}
struct Parsed {
    from: Ipv4Addr,
    to: Ipv4Addr,
    protocol: Protocol,
    source: u16,
    target: u16,
    syn: bool,
    ack: bool,
    end: bool,
}
fn parse(packet: &[u8]) -> Result<Parsed, Refusal> {
    use Refusal::*;
    // Only what is certain to be IPv4 without options is looked at further.
    if packet.len() < 20 || packet[0] != 0x45 {
        return Err(Malformed);
    }
    if u16::from_be_bytes([packet[2], packet[3]]) as usize != packet.len() {
        return Err(Malformed);
    }
    let part = u16::from_be_bytes([packet[6], packet[7]]);
    if part & 0x3fff != 0 {
        return Err(Fragment);
    }
    if !matches!(packet[9], 6 | 17) {
        return Err(Protocol);
    }
    let all = SlicedPacket::from_ip(packet).map_err(|_| Malformed)?;
    let Some(NetSlice::Ipv4(ip)) = all.net else {
        return Err(Malformed);
    };
    let (from, to) = (ip.header().source_addr(), ip.header().destination_addr());
    match all.transport {
        Some(TransportSlice::Tcp(t)) => Ok(Parsed {
            from,
            to,
            protocol: wyrmlink_core::Protocol::Tcp,
            source: t.source_port(),
            target: t.destination_port(),
            syn: t.syn(),
            ack: t.ack(),
            end: t.fin() || t.rst(),
        }),
        Some(TransportSlice::Udp(u)) => Ok(Parsed {
            from,
            to,
            protocol: wyrmlink_core::Protocol::Udp,
            source: u.source_port(),
            target: u.destination_port(),
            syn: false,
            ack: false,
            end: false,
        }),
        _ => Err(Malformed),
    }
}
impl Filter {
    pub fn new(guest: Ipv4Addr, host: Ipv4Addr, open: Vec<Opening>) -> Self {
        Self {
            guest,
            host,
            open,
            flows: HashMap::new(),
        }
    }
    pub fn check(&mut self, way: Direction, packet: &[u8], now: Instant) -> Result<(), Refusal> {
        let p = parse(packet)?;
        let (from, to) = match way {
            Direction::ToHost => (self.guest, self.host),
            Direction::ToGuest => (self.host, self.guest),
        };
        if p.from != from || p.to != to {
            return Err(Refusal::Address);
        }
        let flow = match way {
            Direction::ToHost => Flow {
                protocol: p.protocol,
                guest: p.source,
                host: p.target,
            },
            Direction::ToGuest => Flow {
                protocol: p.protocol,
                guest: p.target,
                host: p.source,
            },
        };
        let wanted = Opening {
            protocol: p.protocol,
            port: flow.host,
        };
        if !self.open.contains(&wanted) {
            return Err(Refusal::Port);
        }
        let known = self
            .flows
            .get(&flow)
            .is_some_and(|s| now.saturating_duration_since(s.at) < s.keep);
        let begins = way == Direction::ToHost
            && match p.protocol {
                Protocol::Tcp => p.syn && !p.ack,
                Protocol::Udp => true,
            };
        if !known && !begins {
            return Err(Refusal::Unasked);
        }
        if !known && self.flows.len() >= MOST_FLOWS {
            self.flows
                .retain(|_, s| now.saturating_duration_since(s.at) < s.keep);
            if self.flows.len() >= MOST_FLOWS {
                return Err(Refusal::TooMany);
            }
        }
        // Only the guest keeps a way for UDP open.
        if p.protocol == Protocol::Udp && way == Direction::ToGuest {
            return Ok(());
        }
        if known && !begins && self.flows.get(&flow).is_some_and(|s| s.ending) {
            return Ok(());
        }
        let ending = p.protocol == Protocol::Tcp && p.end;
        let keep = match p.protocol {
            Protocol::Udp => UDP_IDLE,
            Protocol::Tcp if ending => TCP_ENDING,
            Protocol::Tcp if begins => TCP_OPENING,
            Protocol::Tcp => TCP_IDLE,
        };
        let at = now;
        self.flows.insert(flow, Seen { at, keep, ending });
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::{Direction::*, *};
    use etherparse::PacketBuilder;
    const G: [u8; 4] = [10, 77, 0, 2];
    const H: [u8; 4] = [10, 77, 0, 1];
    fn udp(from: [u8; 4], to: [u8; 4], source: u16, target: u16) -> Vec<u8> {
        let mut v = vec![];
        PacketBuilder::ipv4(from, to, 64)
            .udp(source, target)
            .write(&mut v, b"game")
            .unwrap();
        v
    }
    fn tcp(there: bool, guest: u16, host: u16, flags: &str) -> Vec<u8> {
        let (ip, a, b) = if there {
            (PacketBuilder::ipv4(G, H, 64), guest, host)
        } else {
            (PacketBuilder::ipv4(H, G, 64), host, guest)
        };
        let mut t = ip.tcp(a, b, 1, 1000);
        for f in flags.chars() {
            t = match f {
                's' => t.syn(),
                'a' => t.ack(1),
                'f' => t.fin(),
                _ => t.rst(),
            }
        }
        let mut v = vec![];
        t.write(&mut v, b"").unwrap();
        v
    }
    fn filter() -> Filter {
        let open = [(Protocol::Tcp, 25565), (Protocol::Udp, 7777)];
        let open = open.map(|(protocol, port)| Opening { protocol, port });
        Filter::new(G.into(), H.into(), open.into())
    }
    #[test]
    fn a_game_works_and_nothing_else() {
        let (mut f, t) = (filter(), Instant::now());
        // The host may not begin.
        assert_eq!(
            f.check(ToGuest, &udp(H, G, 7777, 500), t),
            Err(Refusal::Unasked)
        );
        assert_eq!(f.check(ToHost, &udp(G, H, 500, 7777), t), Ok(()));
        assert_eq!(f.check(ToGuest, &udp(H, G, 7777, 500), t), Ok(()));
        assert_eq!(
            f.check(ToGuest, &udp(H, G, 7777, 501), t),
            Err(Refusal::Unasked)
        );
        // Another service, also with the right number of the other protocol.
        assert_eq!(
            f.check(ToHost, &udp(G, H, 500, 25565), t),
            Err(Refusal::Port)
        );
        assert_eq!(
            f.check(ToHost, &tcp(true, 500, 22, "s"), t),
            Err(Refusal::Port)
        );
        // Somebody else's address, and the home network behind the host.
        assert_eq!(
            f.check(ToHost, &udp([10, 77, 0, 3], H, 500, 7777), t),
            Err(Refusal::Address)
        );
        assert_eq!(
            f.check(ToHost, &udp(G, [192, 168, 1, 1], 500, 7777), t),
            Err(Refusal::Address)
        );
        let late = t + UDP_IDLE;
        assert_eq!(
            f.check(ToGuest, &udp(H, G, 7777, 500), late),
            Err(Refusal::Unasked)
        );
    }
    #[test]
    fn tcp_follows_its_life() {
        let (mut f, t) = (filter(), Instant::now());
        assert_eq!(
            f.check(ToHost, &tcp(true, 9, 25565, "a"), t),
            Err(Refusal::Unasked)
        );
        assert_eq!(
            f.check(ToHost, &tcp(true, 9, 25565, "sa"), t),
            Err(Refusal::Unasked)
        );
        assert_eq!(f.check(ToHost, &tcp(true, 9, 25565, "s"), t), Ok(()));
        assert_eq!(f.check(ToGuest, &tcp(false, 9, 25565, "sa"), t), Ok(()));
        assert_eq!(f.check(ToHost, &tcp(true, 9, 25565, "a"), t), Ok(()));
        let hour = t + Duration::from_secs(3600);
        assert_eq!(f.check(ToGuest, &tcp(false, 9, 25565, "a"), hour), Ok(()));
        assert_eq!(f.check(ToGuest, &tcp(false, 9, 25565, "f"), hour), Ok(()));
        // Traffic after the end does not keep it alive.
        let soon = hour + Duration::from_secs(20);
        assert_eq!(f.check(ToHost, &tcp(true, 9, 25565, "a"), soon), Ok(()));
        let over = hour + TCP_ENDING;
        assert_eq!(
            f.check(ToHost, &tcp(true, 9, 25565, "a"), over),
            Err(Refusal::Unasked)
        );
        assert_eq!(f.check(ToHost, &tcp(true, 9, 25565, "s"), over), Ok(()));
    }
    #[test]
    fn odd_packets_are_refused() {
        let (mut f, t) = (filter(), Instant::now());
        let good = udp(G, H, 500, 7777);
        for n in 0..good.len() {
            assert_eq!(
                f.check(ToHost, &good[..n], t),
                Err(Refusal::Malformed),
                "{n}"
            );
        }
        let with = |at: usize, v: u8| {
            let mut p = good.clone();
            p[at] = v;
            p
        };
        assert_eq!(f.check(ToHost, &with(0, 0x46), t), Err(Refusal::Malformed));
        assert_eq!(f.check(ToHost, &with(0, 0x65), t), Err(Refusal::Malformed));
        assert_eq!(f.check(ToHost, &with(6, 0x20), t), Err(Refusal::Fragment));
        assert_eq!(f.check(ToHost, &with(7, 1), t), Err(Refusal::Fragment));
        // Not splitting is allowed and usual.
        assert_eq!(f.check(ToHost, &with(6, 0x40), t), Ok(()));
        for other in [1, 2, 41, 47, 50, 58, 132] {
            assert_eq!(f.check(ToHost, &with(9, other), t), Err(Refusal::Protocol));
        }
    }
    #[test]
    fn a_flood_of_ports_ends() {
        let (mut f, t) = (filter(), Instant::now());
        for n in 0..MOST_FLOWS as u16 {
            assert_eq!(f.check(ToHost, &udp(G, H, 1000 + n, 7777), t), Ok(()));
        }
        assert_eq!(
            f.check(ToHost, &udp(G, H, 9, 7777), t),
            Err(Refusal::TooMany)
        );
        // Who was there already goes on, and old ones make room.
        assert_eq!(f.check(ToHost, &udp(G, H, 1000, 7777), t), Ok(()));
        assert_eq!(f.check(ToHost, &udp(G, H, 9, 7777), t + UDP_IDLE), Ok(()));
    }
    #[test]
    fn random_bytes_never_panic() {
        let (mut f, t) = (filter(), Instant::now());
        let mut x = 1u64;
        let base = tcp(true, 9, 25565, "s");
        for _ in 0..200_000 {
            let mut p = base.clone();
            for _ in 0..3 {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                let at = x as usize % p.len();
                p[at] = (x >> 32) as u8;
            }
            p.truncate(p.len() - (x >> 40) as usize % 3);
            if f.check(ToHost, &p, t).is_ok() {
                // Whatever passes goes to the open port of the host.
                assert_eq!((&p[12..16], &p[16..20]), (&G[..], &H[..]));
                let port = u16::from_be_bytes([p[22], p[23]]);
                assert_eq!(port, if p[9] == 6 { 25565 } else { 7777 });
            }
        }
    }
}
