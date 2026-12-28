//! A whole round without a network adapter: relay, host and guests.
use boringtun::noise::{Tunn, TunnResult};
use boringtun::x25519::{PublicKey, StaticSecret};
use etherparse::PacketBuilder;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::{Receiver, Sender, channel};
use tokio::time::timeout;
use wyrmlink_core::{HOST, Opening, Protocol, Secret};
use wyrmlink_relay::{Running, Ticket, start};
use wyrmlink_tunnel::engine::{Device, Engine, Numbers, Order, Peer, Side};
use wyrmlink_tunnel::filter::Refusal;
use wyrmlink_tunnel::link::{Link, roots};

const GAME: u16 = 7777;
fn address(seat: u8) -> Ipv4Addr {
    Ipv4Addr::new(10, 77, 0, seat + 1)
}
struct Pipe {
    out: tokio::sync::Mutex<Receiver<Vec<u8>>>,
    arrived: Sender<Vec<u8>>,
}
impl Device for Pipe {
    async fn receive(&self, buf: &mut [u8]) -> std::io::Result<usize> {
        let p = self.out.lock().await.recv().await;
        let p = p.ok_or(std::io::ErrorKind::BrokenPipe)?;
        buf[..p.len()].copy_from_slice(&p);
        Ok(p.len())
    }
    async fn send(&self, packet: &[u8]) -> std::io::Result<()> {
        let _ = self.arrived.send(packet.to_vec()).await;
        Ok(())
    }
}
struct Machine {
    orders: Sender<Order>,
    write: Sender<Vec<u8>>,
    read: Receiver<Vec<u8>>,
    numbers: Arc<Mutex<Numbers>>,
}
impl Machine {
    async fn gets(&mut self) -> Option<Vec<u8>> {
        let wait = Duration::from_millis(700);
        timeout(wait, self.read.recv()).await.ok().flatten()
    }
    async fn put(&self, packet: Vec<u8>) {
        self.write.send(packet).await.unwrap()
    }
    fn refused(&self, side: Side, why: Refusal) -> u64 {
        let n = self.numbers.lock().unwrap();
        n.refused.get(&(side, why)).copied().unwrap_or(0)
    }
}
struct Table {
    relay: Running,
    pem: String,
}
fn ticket(room: u64, seat: u8) -> Secret {
    Secret([room as u8 * 16 + seat + 1; 32])
}
fn key() -> StaticSecret {
    let mut b = [0; 32];
    getrandom::fill(&mut b).unwrap();
    b.into()
}
impl Table {
    fn new() -> Self {
        let made = rcgen::generate_simple_self_signed(["relay.test".into()]).unwrap();
        let key = PrivatePkcs8KeyDer::from(made.key_pair.serialize_der());
        let mut tickets = vec![];
        for room in 1..3 {
            for seat in 0..4 {
                let ticket = ticket(room, seat);
                tickets.push(Ticket { ticket, room, seat })
            }
        }
        let here: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let chain = vec![made.cert.der().clone()];
        Self {
            relay: start(here, chain, PrivateKeyDer::Pkcs8(key), tickets).unwrap(),
            pem: made.cert.pem(),
        }
    }
    async fn link(&self, ticket: &Secret) -> anyhow::Result<Link> {
        let roots = roots(self.pem.as_bytes())?;
        Link::connect(self.relay.address, "relay.test", roots, ticket).await
    }
    async fn sit(
        &self,
        room: u64,
        seat: u8,
        key: &StaticSecret,
        peers: &[(u8, &StaticSecret)],
    ) -> Machine {
        let link = self.link(&ticket(room, seat)).await.unwrap();
        let (write, out) = channel(64);
        let (arrived, read) = channel(64);
        let out = out.into();
        let pipe = Pipe { out, arrived };
        let peers = peers.iter().map(|&(seat, key)| Peer {
            seat,
            key: PublicKey::from(key),
            address: address(seat),
            shared: Some([7; 32]),
        });
        let open = vec![Opening {
            protocol: Protocol::Udp,
            port: GAME,
        }];
        let me = address(seat);
        let mut e = Engine::new(pipe, link, key.clone(), me, peers.collect(), open).unwrap();
        let numbers = e.numbers();
        let (orders, mut rest) = channel(8);
        tokio::spawn(async move { e.run(&mut rest).await });
        Machine {
            orders,
            write,
            read,
            numbers,
        }
    }
}
fn udp(from: u8, to: u8, source: u16, target: u16, text: &[u8]) -> Vec<u8> {
    let mut v = vec![];
    PacketBuilder::ipv4(address(from).octets(), address(to).octets(), 64)
        .udp(source, target)
        .write(&mut v, text)
        .unwrap();
    v
}
#[tokio::test]
async fn a_round_is_played_and_stays_among_friends() {
    let table = Table::new();
    let k = [key(), key(), key()];
    let mut host = table.sit(1, HOST, &k[0], &[(1, &k[1]), (2, &k[2])]).await;
    let mut a = table.sit(1, 1, &k[1], &[(HOST, &k[0])]).await;
    let mut b = table.sit(1, 2, &k[2], &[(HOST, &k[0])]).await;

    let hello = udp(1, 0, 5000, GAME, b"hello");
    a.put(hello.clone()).await;
    assert_eq!(host.gets().await, Some(hello));
    let answer = udp(0, 1, GAME, 5000, b"welcome");
    host.put(answer.clone()).await;
    assert_eq!(a.gets().await, Some(answer));
    // The largest packet goes through whole.
    let large = udp(1, 0, 5000, GAME, &[7; 1264 - 28]);
    a.put(large.clone()).await;
    assert_eq!(host.gets().await, Some(large));

    // The host does not write to somebody who never asked.
    host.put(udp(0, 2, GAME, 5000, b"psst")).await;
    assert_eq!(b.gets().await, None);
    assert_eq!(host.refused(Side::Here, Refusal::Unasked), 1);
    // Another port, and another guest.
    a.put(udp(1, 0, 5000, 22, b"in")).await;
    a.put(udp(1, 2, 5000, GAME, b"hey")).await;
    assert_eq!(host.gets().await, None);
    assert_eq!(b.gets().await, None);
    assert_eq!(a.refused(Side::Here, Refusal::Port), 1);
    assert_eq!(a.refused(Side::Here, Refusal::Address), 1);
}
/// A guest with a changed app: its own filter lets everything through.
#[tokio::test]
async fn the_host_checks_for_itself() {
    let table = Table::new();
    let (hk, gk) = (key(), key());
    let mut host = table.sit(1, HOST, &hk, &[(1, &gk)]).await;
    let link = table.link(&ticket(1, 1)).await.unwrap();
    let mut tunnel = Tunn::new(gk, PublicKey::from(&hk), Some([7; 32]), None, 1, None);
    let mut out = vec![0; 4096];
    let send = |r: TunnResult| match r {
        TunnResult::WriteToNetwork(m) => assert!(link.send(HOST, m).unwrap()),
        _ => panic!("nothing to send"),
    };
    let first = udp(1, 0, 5000, GAME, b"first");
    send(tunnel.encapsulate(&first, &mut out));
    let m = link.connection.read_datagram().await.unwrap();
    send(tunnel.decapsulate(None, &m[1..], &mut out));
    send(tunnel.decapsulate(None, &[], &mut out));
    assert_eq!(host.gets().await, Some(first));
    let mut fragment = udp(1, 0, 5000, GAME, b"part");
    fragment[6] = 0x20;
    let mut home = udp(1, 0, 5000, GAME, b"printer");
    home[16..20].copy_from_slice(&[192, 168, 1, 5]);
    let port = udp(1, 0, 5000, 22, b"in");
    let sender = udp(2, 0, 5000, GAME, b"not me");
    for p in [port, sender, home, fragment] {
        send(tunnel.encapsulate(&p, &mut out));
    }
    assert_eq!(host.gets().await, None);
    assert_eq!(host.refused(Side::There, Refusal::Port), 1);
    assert_eq!(host.refused(Side::There, Refusal::Address), 2);
    assert_eq!(host.refused(Side::There, Refusal::Fragment), 1);
    // Addressed straight to another guest, the relay keeps it.
    let other = table.link(&ticket(1, 2)).await.unwrap();
    link.send(2, &[0; 64]).unwrap();
    let wait = Duration::from_millis(400);
    assert!(
        timeout(wait, other.connection.read_datagram())
            .await
            .is_err()
    );
}
#[tokio::test]
async fn wrong_keys_tickets_and_rooms_lead_nowhere() {
    let table = Table::new();
    let (hk, gk, stranger) = (key(), key(), key());
    let mut host = table.sit(1, HOST, &hk, &[(1, &gk)]).await;
    let me = udp(1, 0, 5000, GAME, b"me");
    // The right seat, but a key the host does not know.
    let wrong = table.sit(1, 1, &stranger, &[(HOST, &hk)]).await;
    wrong.put(me.clone()).await;
    assert_eq!(host.gets().await, None);
    assert!(host.numbers.lock().unwrap().undecipherable > 0);
    // The right key in another round.
    let elsewhere = table.sit(2, 1, &gk, &[(HOST, &hk)]).await;
    elsewhere.put(me).await;
    assert_eq!(host.gets().await, None);
    assert!(table.link(&Secret([0xee; 32])).await.is_err());
    // A relay with another certificate is not trusted.
    let other = roots(Table::new().pem.as_bytes()).unwrap();
    let r = Link::connect(table.relay.address, "relay.test", other, &ticket(1, 2)).await;
    assert!(r.is_err());
}
/// The server could exchange keys. Without the link it still hears nothing.
#[tokio::test]
async fn without_the_invitation_keys_are_not_enough() {
    let table = Table::new();
    let (hk, gk) = (key(), key());
    let mut host = table.sit(1, HOST, &hk, &[(1, &gk)]).await;
    let link = table.link(&ticket(1, 1)).await.unwrap();
    let mut out = vec![0; 4096];
    for shared in [None, Some([8; 32])] {
        let mut t = Tunn::new(gk.clone(), PublicKey::from(&hk), shared, None, 1, None);
        let hello = udp(1, 0, 5000, GAME, b"hello");
        let TunnResult::WriteToNetwork(m) = t.encapsulate(&hello, &mut out) else {
            panic!()
        };
        link.send(HOST, m).unwrap();
        let m = link.connection.read_datagram().await.unwrap();
        let answer = t.decapsulate(None, &m[1..], &mut out);
        assert!(matches!(answer, TunnResult::Err(_)));
    }
    assert_eq!(host.gets().await, None);
}
#[tokio::test]
async fn somebody_removed_is_gone_at_once() {
    let table = Table::new();
    let (hk, gk) = (key(), key());
    let mut host = table.sit(1, HOST, &hk, &[(1, &gk)]).await;
    let guest = table.sit(1, 1, &gk, &[(HOST, &hk)]).await;
    let hello = udp(1, 0, 5000, GAME, b"hello");
    guest.put(hello.clone()).await;
    assert_eq!(host.gets().await, Some(hello.clone()));
    host.orders.send(Order::Remove(1)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    guest.put(hello.clone()).await;
    assert_eq!(host.gets().await, None);
    // The relay forgets the seat as well, and the old ticket is worth nothing.
    table.relay.revoke(1, 1);
    assert!(table.link(&ticket(1, 1)).await.is_err());
}
#[tokio::test]
async fn the_way_is_measured_without_disturbing_the_game() {
    let table = Table::new();
    let (hk, gk) = (key(), key());
    let mut host = table.sit(1, HOST, &hk, &[(1, &gk)]).await;
    let guest = table.sit(1, 1, &gk, &[(HOST, &hk)]).await;
    let hello = udp(1, 0, 5000, GAME, &[7; 500]);
    guest.put(hello.clone()).await;
    assert_eq!(host.gets().await, Some(hello.clone()));
    tokio::time::sleep(Duration::from_millis(2600)).await;
    // The probes themselves never reach the adapter and are no traffic.
    assert_eq!(host.gets().await, None);
    let bytes = hello.len() as u64;
    let h = host.numbers.lock().unwrap().clone();
    let g = guest.numbers.lock().unwrap().clone();
    assert_eq!(
        (h.received_bytes, h.seats[&1].received_bytes),
        (bytes, bytes)
    );
    assert_eq!((g.sent_bytes, g.seats[&HOST].sent_bytes), (bytes, bytes));
    for m in [h.seats[&1], g.seats[&HOST]] {
        assert!(
            m.quality
                .rtt
                .is_some_and(|r| r < Duration::from_millis(200)),
            "{m:?}"
        );
        assert!(m.quality.loss == 0. && m.handshake.is_some());
    }
    assert!(h.refused.is_empty() && h.connected == [1] && g.connected == [HOST]);
}
