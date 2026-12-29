//! Whole rounds with server, host and guests on this computer. Only the
//! network adapter is a stand-in.
use etherparse::PacketBuilder;
use futures_util::{SinkExt, StreamExt};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{Receiver, Sender, channel};
use tokio::sync::watch;
use tokio::time::{sleep, timeout};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;
use wyrmlink_client::{Cards, Do, Phase, Plan, Session, View, guest, host, look};
use wyrmlink_core::round::ToDevice;
use wyrmlink_core::{Invitation, Opening, Protocol, Taken};
use wyrmlink_server::{Settings, router};
use wyrmlink_tunnel::engine::Device;

const WORD: &str = "nur-fuer-freunde";
const GAME: u16 = 7777;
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
type Ends = (Sender<Vec<u8>>, Receiver<Vec<u8>>);
/// The computer: whoever opens an adapter leaves the other end here.
#[derive(Clone, Default)]
struct Desk {
    ends: Arc<Mutex<Option<Ends>>>,
    opened: Arc<Mutex<Vec<(Ipv4Addr, usize)>>>,
    /// So many times the addresses are taken.
    taken: Arc<AtomicU32>,
}
impl Cards for Desk {
    type Card = Pipe;
    async fn open(&self, me: Ipv4Addr, peers: &[Ipv4Addr]) -> anyhow::Result<Pipe> {
        self.opened.lock().unwrap().push((me, peers.len()));
        let less = |n: u32| n.checked_sub(1);
        let o = Ordering::SeqCst;
        if self.taken.try_update(o, o, less).is_ok() {
            return Err(Taken("Adresse belegt".into()).into());
        }
        let (write, out) = channel(64);
        let (arrived, read) = channel(64);
        *self.ends.lock().unwrap() = Some((write, read));
        let out = out.into();
        Ok(Pipe { out, arrived })
    }
}
impl Desk {
    fn ends(&self) -> Ends {
        self.ends.lock().unwrap().take().expect("no adapter")
    }
}
async fn server(settings: Settings) -> (String, SocketAddr) {
    let settings = Settings {
        access: WORD.into(),
        relay_port: 0,
        ..settings
    };
    let door = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = door.local_addr().unwrap();
    let (router, _) = router(settings, "127.0.0.1:0".parse().unwrap()).unwrap();
    let service = router.into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(door, service).await });
    (format!("http://{at}"), at)
}
fn plan(server: &str) -> Plan {
    Plan {
        server: server.into(),
        access: WORD.into(),
        name: "Jörg".into(),
        game: "Drachenhort".into(),
        open: vec![Opening {
            protocol: Protocol::Udp,
            port: GAME,
        }],
        hours: 4,
    }
}
async fn until(s: &mut Session, what: impl FnMut(&View) -> bool) -> View {
    let v = timeout(Duration::from_secs(12), s.view.wait_for(what)).await;
    v.expect("kommt nicht").unwrap().clone()
}
async fn opened(server: &str) -> (Session, Desk) {
    let desk = Desk::default();
    let mut h = host(plan(server), desk.clone());
    let v = until(&mut h, |v| matches!(v.phase, Phase::Playing | Phase::Ended)).await;
    assert_eq!(v.phase, Phase::Playing, "{}", v.end);
    (h, desk)
}
async fn invite(h: &mut Session) -> Invitation {
    let old = h.view.borrow().link.clone();
    h.act.send(Do::Invite).await.unwrap();
    let v = until(h, |v| v.link.is_some() && v.link != old).await;
    assert!(v.manages_links);
    Invitation::read(&v.link.unwrap()).unwrap()
}
async fn joined(h: &mut Session, name: &str) -> (Session, Desk) {
    let (i, desk) = (invite(h).await, Desk::default());
    let mut g = guest(i, name.into(), desk.clone());
    let seat = until(h, |v| v.guests.iter().any(|g| g.name == name)).await;
    let seat = seat.guests.iter().find(|g| g.name == name).unwrap().seat;
    h.act.send(Do::Approve(seat)).await.unwrap();
    until(&mut g, |v| v.phase == Phase::Playing).await;
    (g, desk)
}
fn udp(from: Ipv4Addr, to: Ipv4Addr, ports: (u16, u16), text: &[u8]) -> Vec<u8> {
    let mut v = vec![];
    PacketBuilder::ipv4(from.octets(), to.octets(), 64)
        .udp(ports.0, ports.1)
        .write(&mut v, text)
        .unwrap();
    v
}
async fn gets(e: &mut Ends) -> Option<Vec<u8>> {
    let wait = Duration::from_millis(800);
    timeout(wait, e.1.recv()).await.ok().flatten()
}
/// Sends until it arrives. The first packets wait for the handshake.
async fn arrives(from: &Ends, to: &mut Ends, p: &[u8]) -> bool {
    for _ in 0..12 {
        let _ = from.0.send(p.to_vec()).await;
        if gets(to).await.is_some_and(|a| a == p) {
            return true;
        }
    }
    false
}
#[tokio::test(flavor = "multi_thread")]
async fn friends_play_a_round() {
    let (server, _) = server(Settings::default()).await;
    let (mut h, hd) = opened(&server).await;
    let mut hp = hd.ends();
    let i = invite(&mut h).await;
    // Reading it changes nothing, as often as somebody likes.
    for _ in 0..3 {
        let info = look(&i).await.unwrap();
        assert_eq!((&*info.host, &*info.game), ("Jörg", "Drachenhort"));
    }
    let gd = Desk::default();
    let mut g = guest(i.clone(), "Mira".into(), gd.clone());
    until(&mut g, |v| v.phase == Phase::Asking).await;
    let v = until(&mut h, |v| !v.guests.is_empty()).await;
    assert!(!v.guests[0].approved && v.guests[0].name == "Mira");
    // Both can compare that nobody else used the link.
    let check = g.view.borrow().check.clone();
    assert!(check.len() == 19 && check == v.guests[0].check);
    // Nothing has been changed at the guest's computer yet.
    sleep(Duration::from_millis(400)).await;
    assert!(gd.opened.lock().unwrap().is_empty());
    let seat = v.guests[0].seat;
    h.act.send(Do::Approve(seat)).await.unwrap();
    let v = until(&mut g, |v| v.phase == Phase::Playing).await;
    let there = v.address.unwrap();
    assert_eq!(h.view.borrow().address, Some(there));
    assert_eq!(gd.opened.lock().unwrap()[0].1, 1, "only the host");
    let me = gd.opened.lock().unwrap()[0].0;
    let mut gp = gd.ends();
    let hello = udp(me, there, (5000, GAME), b"hello");
    assert!(arrives(&gp, &mut hp, &hello).await);
    let answer = udp(there, me, (GAME, 5000), b"welcome");
    assert!(arrives(&hp, &mut gp, &answer).await);
    until(&mut h, |v| v.guests[0].connected).await;
    until(&mut g, |v| v.connected && v.ping.is_some()).await;
    // Both sides measure the whole way and count the same game.
    let v = until(&mut g, |v| v.stats.flow(0).quality.rtt.is_some()).await;
    assert!(v.stats.total.received >= answer.len() as u64);
    until(&mut h, |v| {
        let f = v.guests[0].flow;
        f.quality.rtt.is_some() && f.received >= hello.len() as u64 && v.stats.history.len() > 1
    })
    .await;
    // The link is used up.
    let e = look(&i).await.unwrap_err().to_string();
    assert_eq!(e, "Einladung ungültig oder abgelaufen");
    // Somebody else comes and goes, the first one plays on.
    let (mut other, od) = joined(&mut h, "Bragi").await;
    let oe = od.ends();
    other.act.send(Do::End).await.unwrap();
    until(&mut other, |v| v.phase == Phase::Ended).await;
    until(&mut h, |v| v.guests.len() == 1).await;
    // The adapter is gone with the round.
    sleep(Duration::from_millis(100)).await;
    assert!(oe.0.is_closed());
    assert!(arrives(&gp, &mut hp, &hello).await);
    let at = Instant::now();
    h.act.send(Do::Remove(seat)).await.unwrap();
    let v = until(&mut g, |v| v.phase == Phase::Ended).await;
    assert!(at.elapsed() < Duration::from_secs(1));
    assert_eq!(v.end, "Der Gastgeber hat dich entfernt");
    h.act.send(Do::End).await.unwrap();
    until(&mut h, |v| v.phase == Phase::Ended).await;
    sleep(Duration::from_millis(100)).await;
    assert!(hp.0.is_closed());
}
#[tokio::test(flavor = "multi_thread")]
async fn invitations_are_single_and_short_lived() {
    let (server, _) = server(Settings {
        invite: Duration::from_secs(2),
        ask: Duration::from_secs(1),
        ..Settings::default()
    })
    .await;
    let (mut h, _) = opened(&server).await;
    let i = invite(&mut h).await;
    let mut both = [(); 2].map(|_| guest(i.clone(), "Zwilling".into(), Desk::default()));
    let done = |v: &View| matches!(v.phase, Phase::Asking | Phase::Ended);
    let [a, b] = &mut both;
    let (a, b) = tokio::join!(until(a, done), until(b, done));
    let won = [a.phase, b.phase]
        .iter()
        .filter(|p| **p == Phase::Asking)
        .count();
    assert_eq!(won, 1);
    // Nobody answers.
    let [a, b] = &mut both;
    let over = |v: &View| v.phase == Phase::Ended;
    let (a, b) = tokio::join!(until(a, over), until(b, over));
    let ends = [a.end, b.end];
    assert!(
        ends.contains(&"Der Gastgeber hat nicht geantwortet".into()),
        "{ends:?}"
    );
    assert!(
        ends.contains(&"Einladung ungültig oder abgelaufen".into()),
        "{ends:?}"
    );
    let late = invite(&mut h).await;
    sleep(Duration::from_millis(2100)).await;
    assert!(look(&late).await.is_err());
    until(&mut h, |v| v.link.is_none() && v.open_links == 0).await;
    // Refused.
    let i = invite(&mut h).await;
    let mut g = guest(i, "Loki".into(), Desk::default());
    let v = until(&mut h, |v| !v.guests.is_empty()).await;
    h.act.send(Do::Remove(v.guests[0].seat)).await.unwrap();
    assert_eq!(until(&mut g, over).await.end, "Der Gastgeber hat abgelehnt");
}
#[tokio::test(flavor = "multi_thread")]
async fn hosting_needs_the_word_and_guessing_is_slow() {
    let (server, _) = server(Settings::default()).await;
    let tries = async |word: &str| {
        let mut p = plan(&server);
        p.access = word.into();
        let mut h = host(p, Desk::default());
        let done = |v: &View| matches!(v.phase, Phase::Playing | Phase::Ended);
        until(&mut h, done).await.end
    };
    for word in ["", "nur-fuer", "NUR-FUER-FREUNDE", "x", "y"] {
        assert_eq!(tries(word).await, "Das Kennwort des Servers stimmt nicht");
    }
    assert!(tries(WORD).await.starts_with("Zu viele Versuche"));
}
#[tokio::test(flavor = "multi_thread")]
async fn taken_addresses_are_drawn_again() {
    let (server, _) = server(Settings::default()).await;
    let desk = Desk::default();
    desk.taken.store(2, Ordering::SeqCst);
    let mut h = host(plan(&server), desk.clone());
    until(&mut h, |v| v.phase == Phase::Playing).await;
    let all = desk.opened.lock().unwrap().clone();
    assert!(all.len() == 3 && all[0].0 != all[2].0, "{all:?}");
    desk.taken.store(9, Ordering::SeqCst);
    let mut h = host(plan(&server), desk.clone());
    let v = until(&mut h, |v| v.phase == Phase::Ended).await;
    assert!(v.end.contains("schon belegt"), "{}", v.end);
}
/// Stands between a device and the server and can cut the line.
async fn cable(to: SocketAddr) -> (String, watch::Sender<bool>) {
    let door = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = door.local_addr().unwrap();
    let (on, state) = watch::channel(true);
    tokio::spawn(async move {
        while let Ok((mut a, _)) = door.accept().await {
            let mut state = state.clone();
            if !*state.borrow() {
                continue;
            }
            tokio::spawn(async move {
                let mut b = TcpStream::connect(to).await.unwrap();
                tokio::select! {
                    _ = tokio::io::copy_bidirectional(&mut a, &mut b) => (),
                    _ = state.wait_for(|on| !on) => (),
                }
            });
        }
    });
    (format!("http://{at}"), on)
}
#[tokio::test(flavor = "multi_thread")]
async fn a_short_interruption_does_not_end_the_round() {
    let (server, at) = server(Settings::default()).await;
    let (cut, line) = cable(at).await;
    let (mut h, hd) = opened(&cut).await;
    let mut hp = hd.ends();
    let mut i = invite(&mut h).await;
    i.server = server;
    let gd = Desk::default();
    let mut g = guest(i, "Mira".into(), gd.clone());
    let seat = until(&mut h, |v| !v.guests.is_empty()).await.guests[0].seat;
    h.act.send(Do::Approve(seat)).await.unwrap();
    let there = until(&mut g, |v| v.phase == Phase::Playing)
        .await
        .address
        .unwrap();
    let me = gd.opened.lock().unwrap()[0].0;
    let gp = gd.ends();
    let hello = udp(me, there, (5000, GAME), b"hello");
    assert!(arrives(&gp, &mut hp, &hello).await);
    let saved = invite(&mut h).await;
    line.send_replace(false);
    let offline = until(&mut h, |v| !v.online).await;
    assert!(offline.link.is_none());
    // The game itself goes over the relay and does not notice.
    assert!(arrives(&gp, &mut hp, &hello).await);
    // Sent away while the server cannot hear it.
    h.act.send(Do::Remove(seat)).await.unwrap();
    sleep(Duration::from_millis(100)).await;
    while gets(&mut hp).await.is_some() {}
    gp.0.send(hello.clone()).await.unwrap();
    assert_eq!(gets(&mut hp).await, None);
    line.send_replace(true);
    let back = until(&mut h, |v| v.online && !v.pending && v.link.is_some()).await;
    assert_eq!(back.link, Some(saved.show()));
    until(&mut g, |v| v.phase == Phase::Ended).await;
    assert!(h.view.borrow().guests.is_empty());
    // The host can go on after its own way to the relay was made anew.
    let mut i = invite(&mut h).await;
    i.server = i.server.replace(&cut, &format!("http://{at}"));
    assert!(look(&i).await.is_ok());
    assert_eq!(h.view.borrow().phase, Phase::Playing);
}
#[tokio::test(flavor = "multi_thread")]
async fn without_the_server_it_ends_after_half_a_minute() {
    let (server, at) = server(Settings {
        lease: Duration::from_secs(3),
        ..Settings::default()
    })
    .await;
    let (cut, line) = cable(at).await;
    let (mut h, hd) = opened(&cut).await;
    let mut i = invite(&mut h).await;
    i.server = server;
    let gd = Desk::default();
    let mut g = guest(i, "Mira".into(), gd.clone());
    let seat = until(&mut h, |v| !v.guests.is_empty()).await.guests[0].seat;
    h.act.send(Do::Approve(seat)).await.unwrap();
    until(&mut g, |v| v.phase == Phase::Playing).await;
    line.send_replace(false);
    let since = Instant::now();
    let v = until(&mut g, |v| v.phase == Phase::Ended).await;
    assert_eq!(v.end, "Der Gastgeber ist nicht mehr da");
    let wait = h.view.wait_for(|v| v.phase == Phase::Ended);
    timeout(Duration::from_secs(33), wait)
        .await
        .unwrap()
        .unwrap();
    assert!(since.elapsed() < Duration::from_secs(32));
    sleep(Duration::from_millis(100)).await;
    assert!(hd.ends().0.is_closed());
}
/// Speaks to the server by hand, like a changed app would.
#[tokio::test(flavor = "multi_thread")]
async fn a_guest_cannot_play_the_host() {
    let (server, at) = server(Settings::default()).await;
    let (mut h, _) = opened(&server).await;
    let url = format!("ws://{at}/v1/round");
    let key = "07".repeat(32);
    let tricks = [
        r#"{"type":"approve","seat":1,"key":"KEY"}"#.to_owned(),
        r#"{"type":"remove","seat":0}"#.into(),
        r#"{"type":"remove","seat":1}"#.into(),
        r#"{"type":"invite","claim":"KEY","number":9}"#.into(),
        r#"{"type":"alive","more":1}"#.into(),
        "x".repeat(20_000),
    ];
    for t in tricks {
        let i = invite(&mut h).await;
        let claim = String::from(i.claim());
        let (mut s, _) = connect_async(&url).await.unwrap();
        let first = format!(r#"{{"type":"claim","claim":"{claim}","name":"Loki","key":"{key}"}}"#);
        s.send(Message::text(first)).await.unwrap();
        s.send(Message::text(t.replace("KEY", &key))).await.unwrap();
        let mut told = String::new();
        while let Ok(Some(Ok(m))) = timeout(Duration::from_secs(3), s.next()).await {
            if let Message::Text(t) = m {
                told.push_str(&t)
            }
        }
        // Too large is cut off without another word.
        let cut = t.len() > 16_384 && told.is_empty();
        assert!(
            (cut || told.contains("about")) && !told.contains("ticket"),
            "{told}"
        );
        until(&mut h, |v| v.guests.is_empty()).await;
        assert_eq!(h.view.borrow().phase, Phase::Playing);
    }
    // Without a seat nothing works at all.
    for t in [r#"{"type":"remove","seat":1}"#, r#"{"type":"leave"}"#, "{"] {
        let (mut s, _) = connect_async(&url).await.unwrap();
        s.send(Message::text(t)).await.unwrap();
        let Some(Ok(Message::Text(a))) = s.next().await else {
            panic!()
        };
        let a: ToDevice = serde_json::from_str(&a).unwrap();
        assert!(matches!(a, ToDevice::Closed { .. }));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn revoke_outstanding_links_without_kicking_players() {
    let (server, _) = server(Settings::default()).await;
    let (mut h, _) = opened(&server).await;
    let (mut guest, _) = joined(&mut h, "Mira").await;
    until(&mut h, |v| v.link.is_none()).await;
    let first = invite(&mut h).await;
    assert!(look(&first).await.is_ok());
    for _ in 1..wyrmlink_core::round::MAX_LINKS {
        invite(&mut h).await;
    }
    h.act.send(Do::Invite).await.unwrap();
    h.act.send(Do::RevokeLinks).await.unwrap();
    until(&mut h, |v| {
        v.link.is_none() && v.open_links == 0 && !v.pending && v.phase == Phase::Playing
    })
    .await;
    assert!(look(&first).await.is_err());
    let fresh = invite(&mut h).await;
    assert!(look(&fresh).await.is_ok());
    assert_eq!(guest.view.borrow_and_update().phase, Phase::Playing);
}
