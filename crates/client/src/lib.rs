//! Runs one round on this device: talks to the server, asks for the network
//! adapter and keeps the tunnel going. The window only shows the `View` and
//! says what the person does.
mod stats;
mod wire;
use anyhow::{Context, Result, bail, ensure};
use boringtun::x25519::{PublicKey, StaticSecret};
pub use stats::{Flow, Rate, Sample, Stats};
use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};
use tokio::time::sleep;
use wire::{News, Socket, Wire};
use wyrmlink_core::round::{Info, LEASE, Place, RELAY, Seated, ToDevice, ToServer};
use wyrmlink_core::round::{LinkAction, MAX_LINKS, plain, sound_openings};
use wyrmlink_core::{HOST, Invitation, Opening, SEATS, Secret, Taken};
use wyrmlink_tunnel::engine::{Device, End, Engine, Numbers, Order, Peer};
use wyrmlink_tunnel::link::{Link, only};

/// Makes the network adapter, usually with the help of a program that may.
pub trait Cards: Send + Sync + 'static {
    type Card: Device + Send + Sync + 'static;
    /// An error of the kind `Taken` means that other addresses may work.
    fn open(
        &self,
        me: Ipv4Addr,
        peers: &[Ipv4Addr],
    ) -> impl Future<Output = Result<Self::Card>> + Send;
}
#[derive(Clone)]
pub struct Plan {
    pub server: String,
    pub access: String,
    pub name: String,
    pub game: String,
    pub open: Vec<Opening>,
    pub hours: u8,
}
/// What the person at this device does. Nobody else lets a guest in.
pub enum Do {
    Invite,
    RevokeLinks,
    Approve(u8),
    /// Refuses or removes a guest.
    Remove(u8),
    End,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Connecting,
    /// The guest waits for the host.
    Asking,
    Playing,
    Ended,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Guest {
    pub seat: u8,
    pub name: String,
    pub approved: bool,
    /// The same number stands on the screen of the guest, if it is the right one.
    pub check: String,
    /// The tunnel to this guest stands.
    pub connected: bool,
    pub flow: Flow,
}
#[derive(Clone)]
pub struct View {
    pub phase: Phase,
    pub info: Option<Info>,
    pub until: Option<Instant>,
    /// Where the game is reached.
    pub address: Option<Ipv4Addr>,
    /// For the host: the newest link, for exactly one guest.
    pub link: Option<String>,
    pub link_until: Option<Instant>,
    pub open_links: usize,
    pub manages_links: bool,
    pub pending: bool,
    pub guests: Vec<Guest>,
    /// For the guest, to compare with the host before it is let in.
    pub check: String,
    /// For the guest: the tunnel to the host stands.
    pub connected: bool,
    /// The server is reachable. Otherwise the round ends soon.
    pub online: bool,
    /// To the relay only.
    pub ping: Option<Duration>,
    pub numbers: Numbers,
    pub stats: Stats,
    /// Why it ended, for people.
    pub end: String,
}
pub struct Session {
    pub view: watch::Receiver<View>,
    pub act: mpsc::Sender<Do>,
}
/// Reads what an invitation is about. Does not use it up.
pub async fn look(i: &Invitation) -> Result<Info> {
    let claim = i.claim();
    match Socket::dial(&i.server)
        .await?
        .ask(&ToServer::Look { claim })
        .await?
    {
        ToDevice::About { info } => checked(info),
        _ => bail!("Unerwartete Antwort des Servers"),
    }
}
/// It comes from the server and through it from a stranger.
fn checked(i: Info) -> Result<Info> {
    let fine = plain(&i.host).is_some() && plain(&i.game).is_some() && sound_openings(&i.open);
    ensure!(fine, "Unerwartete Antwort des Servers");
    Ok(i)
}
pub fn host(plan: Plan, cards: impl Cards) -> Session {
    start(cards, Part::Host(plan))
}
pub fn guest(i: Invitation, name: String, cards: impl Cards) -> Session {
    start(cards, Part::Guest(i, name))
}
enum Part {
    Host(Plan),
    Guest(Invitation, String),
}
fn start(cards: impl Cards, part: Part) -> Session {
    let (show, view) = watch::channel(View {
        phase: Phase::Connecting,
        info: None,
        until: None,
        address: None,
        link: None,
        link_until: None,
        open_links: 0,
        manages_links: false,
        pending: false,
        guests: vec![],
        check: String::new(),
        connected: false,
        online: true,
        ping: None,
        numbers: Numbers::default(),
        stats: Stats::default(),
        end: String::new(),
    });
    let (act, mut acts) = mpsc::channel(32);
    tokio::spawn(async move {
        let mut left = 3;
        let end = loop {
            left -= 1;
            match run(&cards, &part, &show, &mut acts).await {
                Ok(why) => break why,
                // The server draws new addresses.
                Err(e) if left > 0 && e.is::<Taken>() && matches!(part, Part::Host(_)) => (),
                Err(e) if e.is::<Taken>() => break TAKEN.into(),
                Err(e) => break e.to_string(),
            }
        };
        show.send_modify(|v| {
            (v.phase, v.link, v.address) = (Phase::Ended, None, None);
            v.guests.clear();
            v.connected = false;
            v.end = end;
        });
    });
    Session { view, act }
}
fn random() -> Result<[u8; 32]> {
    let mut b = [0; 32];
    getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(b)
}
const LEFT: &str = "Beendet";
const TAKEN: &str =
    "Die Adressen der Runde sind auf diesem Rechner schon belegt, zum Beispiel durch ein VPN";
/// Returns when the person ends it or the window is gone.
async fn ended(acts: &mut mpsc::Receiver<Do>) {
    while let Some(a) = acts.recv().await {
        if matches!(a, Do::End) {
            return;
        }
    }
}
async fn run<C: Cards>(
    cards: &C,
    part: &Part,
    show: &watch::Sender<View>,
    acts: &mut mpsc::Receiver<Do>,
) -> Result<String> {
    // New for every round, and only in memory.
    let secret = StaticSecret::from(random()?);
    let key = Secret(PublicKey::from(&secret).to_bytes());
    let (server, first) = match part {
        Part::Host(p) => (
            &p.server,
            ToServer::Open {
                access: p.access.clone(),
                name: p.name.clone(),
                game: p.game.clone(),
                open: p.open.clone(),
                hours: p.hours,
                key: key.clone(),
            },
        ),
        Part::Guest(i, name) => (
            &i.server,
            ToServer::Claim {
                claim: i.claim(),
                name: name.clone(),
                key: key.clone(),
            },
        ),
    };
    let begin = async {
        let mut s = Socket::dial(server).await?;
        s.say(&first).await?;
        anyhow::Ok(s)
    };
    let socket = tokio::select! {
        s = begin => s?,
        _ = ended(acts) => return Ok(LEFT.into()),
    };
    let managed = socket.1;
    let mut wire = Wire::start(server.clone(), socket);
    let (place, info) = loop {
        let news = tokio::select! {
            n = wire.news.recv() => n.context("Server nicht erreichbar")?,
            _ = ended(acts) => return Ok(LEFT.into()),
        };
        match news {
            News::Message(ToDevice::Seat { place, info }) => break (place, checked(info)?),
            News::Message(ToDevice::About { info }) => {
                let info = checked(info)?;
                let check = match part {
                    Part::Guest(i, _) => i.check(&key),
                    Part::Host(_) => String::new(),
                };
                show.send_modify(|v| {
                    (v.phase, v.info, v.check) = (Phase::Asking, Some(info), check)
                })
            }
            News::Message(_) | News::Line(..) => (),
            News::Over(why) => return Ok(why),
        }
    };
    let host = matches!(part, Part::Host(_));
    ensure!(
        place.sound() && host == (place.seat == HOST),
        "Unerwartete Antwort des Servers"
    );
    if let Part::Host(p) = part {
        ensure!(info.open == p.open, "Unerwartete Antwort des Servers");
    }
    let begin = Instant::now();
    let me = place.address(place.seat);
    let others: Vec<_> = match host {
        true => (1..SEATS).map(|s| place.address(s)).collect(),
        false => vec![place.address(HOST)],
    };
    let peers = match part {
        Part::Host(_) => vec![],
        Part::Guest(i, _) => vec![Peer {
            seat: HOST,
            key: PublicKey::from(place.host_key.0),
            address: place.address(HOST),
            shared: Some(i.shared().0),
        }],
    };
    let seconds = info.seconds.min(12 * 3600);
    let until = begin + Duration::from_secs(seconds);
    let (new_place, places) = watch::channel(place.clone());
    let ready = async {
        // First the way, then the adapter: without a relay nothing is changed here.
        let link = way(server, &place).await?;
        let card = cards.open(me, &others).await?;
        Engine::new(card, link, secret, me, peers, info.open.clone())
    };
    let engine = tokio::select! {
        e = ready => e?,
        _ = ended(acts) => return Ok(LEFT.into()),
        why = over(&mut wire.news) => return Ok(why),
    };
    let numbers = engine.numbers();
    let ping = Arc::new(Mutex::new(None));
    let (orders, rest) = mpsc::channel(32);
    let mut tunnel = Tunnel(tokio::spawn(go_on(
        engine,
        rest,
        places,
        server.clone(),
        ping.clone(),
    )));
    show.send_modify(|v| {
        v.manages_links = managed;
        v.phase = Phase::Playing;
        v.info = Some(info);
        v.until = Some(until);
        v.address = Some(place.address(HOST));
    });
    let mut table = Table {
        server: server.clone(),
        place,
        orders,
        invited: HashMap::new(),
        next: 1,
        open: BTreeMap::new(),
        pending: None,
        managed,
        seen: vec![],
        inside: BTreeMap::new(),
        removed: vec![],
    };
    let mut stats = Stats::default();
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    loop {
        tokio::select! {
            // The person first, whatever arrives.
            biased;
            a = acts.recv() => match a {
                Some(Do::End) | None => return Ok(LEFT.into()),
                Some(a) if host => table.act(a, &wire.say, show).await?,
                Some(_) => (),
            },
            r = &mut tunnel.0 => return Err(r.unwrap_or_else(|e| e.into())),
            n = wire.news.recv() => match n.context("Server nicht erreichbar")? {
                News::Over(why) => return Ok(why),
                News::Line(on,supported) => {
                    if on && host {
                        table.managed = supported;
                        table.pending = None;
                        if supported {
                            table.manage(LinkAction::List {}, &wire.say).await?;
                        }
                    }
                    show.send_modify(|v| {
                        v.online = on;
                        v.pending = table.pending.is_some();
                        v.link = None;
                    });
                }
                News::Message(ToDevice::Links { open }) if host && table.managed => {
                    table.confirm_links(open, until)?;
                }
                News::Message(ToDevice::Seat { place, .. }) => {
                    let same = |a: &Place, b: &Place| {
                        (a.seat, a.first, &a.host_key) == (b.seat, b.first, &b.host_key)
                    };
                    ensure!(same(&place, &table.place), "Unerwartete Antwort des Servers");
                    new_place.send_replace(place);
                }
                News::Message(ToDevice::Table { guests }) if host => {
                    table.renew(guests, &wire.say).await?
                }
                News::Message(_) => (),
            },
            _ = tick.tick() => {
                if Instant::now() >= until {
                    return Ok("Die Zeit der Runde ist um".into())
                }
            }
        }
        if host {
            table.open.retain(|_, end| *end > Instant::now());
            if table
                .pending
                .is_some_and(|at| at.elapsed() >= Duration::from_secs(5))
                && show.borrow().online
            {
                table.manage(LinkAction::List {}, &wire.say).await?;
            }
            show.send_modify(|v| {
                v.pending = table.pending.is_some();
                v.manages_links = table.managed;
                v.open_links = table.open.len();
                let last = table.next - 1;
                v.link_until = table.open.get(&last).copied();
                v.link = if v.pending || !v.online || v.link_until.is_none() {
                    None
                } else {
                    table.invited.get(&last).map(Invitation::show)
                };
            });
        }
        let n = numbers.lock().unwrap().clone();
        stats.follow(&n, Instant::now());
        let guests = table.guests(&n, &stats);
        let ping = *ping.lock().unwrap();
        show.send_modify(|v| {
            v.connected = n.connected.contains(&HOST);
            (v.guests, v.ping, v.numbers) = (guests, ping, n);
            v.stats.clone_from(&stats);
        });
    }
}
/// Only waits for the end, while something else is being prepared.
async fn over(news: &mut mpsc::Receiver<News>) -> String {
    loop {
        match news.recv().await {
            Some(News::Over(why)) => return why,
            Some(_) => (),
            None => return "Server nicht erreichbar".into(),
        }
    }
}
/// With the task the adapter goes as well.
struct Tunnel(tokio::task::JoinHandle<anyhow::Error>);
impl Drop for Tunnel {
    fn drop(&mut self) {
        self.0.abort()
    }
}
async fn way(server: &str, p: &Place) -> Result<Link> {
    let name = if p.relay_name.is_empty() {
        let s = server.split_once("://").map_or(server, |s| s.1);
        // Without a port, but an IPv6 address in brackets stays whole.
        match s.rsplit_once(':') {
            Some((n, port)) if port.bytes().all(|b| b.is_ascii_digit()) => n,
            _ => s,
        }
    } else {
        &p.relay_name
    };
    let name = name.trim_matches(['[', ']']);
    let found = tokio::net::lookup_host((name, p.relay_port)).await;
    let found: Vec<_> = found.context("Relay nicht erreichbar")?.collect();
    let der = hex::decode(&p.certificate).context("Unerwartete Antwort des Servers")?;
    let mut last = anyhow::anyhow!("Relay nicht erreichbar");
    for a in found {
        let go = Link::connect(a, RELAY, only(der.clone())?, &p.ticket);
        match tokio::time::timeout(Duration::from_secs(6), go).await {
            Ok(Ok(l)) => {
                ensure!(l.seat == p.seat, "Das Relay nennt einen anderen Platz");
                return Ok(l);
            }
            Ok(Err(e)) => last = e,
            Err(_) => (),
        }
    }
    Err(last)
}
/// Runs the tunnel and finds the relay again after an interruption.
async fn go_on<D: Device>(
    mut engine: Engine<D>,
    mut orders: mpsc::Receiver<Order>,
    places: watch::Receiver<Place>,
    server: String,
    ping: Arc<Mutex<Option<Duration>>>,
) -> anyhow::Error {
    loop {
        let end = {
            let way = engine.way_there();
            let work = engine.run(&mut orders);
            tokio::pin!(work);
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            loop {
                tokio::select! {
                    e = &mut work => break e,
                    _ = tick.tick() => *ping.lock().unwrap() = Some(way.rtt()),
                }
            }
        };
        *ping.lock().unwrap() = None;
        match end {
            Ok(()) => return anyhow::anyhow!(LEFT),
            Err(End::Device(_)) => return anyhow::anyhow!("Der Netzwerkadapter ist weg"),
            Err(End::Way(_)) => (),
        }
        let since = Instant::now();
        loop {
            let place = places.borrow().clone();
            if let Ok(l) = way(&server, &place).await
                && engine.relink(l).is_ok()
            {
                break;
            }
            if since.elapsed() >= LEASE {
                return anyhow::anyhow!("Verbindung zum Relay verloren");
            }
            sleep(Duration::from_millis(500)).await
        }
    }
}
/// What the host knows about its guests. The decisions are made here, not at
/// the server: it only learns about them.
struct Table {
    server: String,
    place: Place,
    orders: mpsc::Sender<Order>,
    /// The invitations of this round by number.
    invited: HashMap<u32, Invitation>,
    next: u32,
    managed: bool,
    open: BTreeMap<u32, Instant>,
    pending: Option<Instant>,
    seen: Vec<Seated>,
    /// Let in by the person here.
    inside: BTreeMap<u8, Secret>,
    /// Sent away. The server may not have heard it yet.
    removed: Vec<Secret>,
}
impl Table {
    fn confirm_links(&mut self, open: Vec<(u32, u64)>, until: Instant) -> Result<()> {
        ensure!(open.len() <= MAX_LINKS, "Unerwartete Antwort des Servers");
        let sent = self.pending.take().unwrap_or_else(Instant::now);
        self.open = open
            .into_iter()
            .filter(|(n, _)| self.invited.contains_key(n))
            .map(|(n, ms)| (n, until.min(sent + Duration::from_millis(ms.min(3600000)))))
            .collect();
        // An already seated guest still needs its invitation for approval.
        self.invited.retain(|number, _| {
            self.open.contains_key(number) || self.seen.iter().any(|g| g.number == *number)
        });
        Ok(())
    }

    async fn manage(&mut self, action: LinkAction, say: &mpsc::Sender<ToServer>) -> Result<()> {
        self.pending = Some(Instant::now());
        say.send(ToServer::Manage { action }).await?;
        Ok(())
    }
    async fn act(
        &mut self,
        a: Do,
        say: &mpsc::Sender<ToServer>,
        show: &watch::Sender<View>,
    ) -> Result<()> {
        if matches!(a, Do::Invite | Do::RevokeLinks)
            && (self.pending.is_some() || !show.borrow().online)
        {
            return Ok(());
        }
        match a {
            Do::RevokeLinks => {
                if self.managed {
                    self.manage(LinkAction::RevokeAll {}, say).await?;
                }
            }
            Do::Invite => {
                if self.open.len() >= MAX_LINKS {
                    return Ok(());
                }
                let i = Invitation {
                    server: self.server.clone(),
                    secret: Secret(random()?),
                };
                let (claim, number) = (i.claim(), self.next);
                self.next += 1;

                self.invited.insert(number, i);
                if self.managed {
                    self.manage(LinkAction::Create { claim, number }, say)
                        .await?;
                } else {
                    let end = Instant::now() + Duration::from_secs(3600);
                    self.open
                        .insert(number, show.borrow().until.unwrap_or(end).min(end));
                    say.send(ToServer::Invite { claim, number }).await?;
                }
            }
            Do::Approve(seat) => {
                let g = self.seen.iter().find(|g| g.seat == seat && !g.approved);
                let Some(g) = g.filter(|g| !self.inside.contains_key(&g.seat)) else {
                    return Ok(());
                };
                let Some(i) = self.invited.get(&g.number) else {
                    return Ok(());
                };
                let peer = Peer {
                    seat,
                    key: PublicKey::from(g.key.0),
                    address: self.place.address(seat),
                    shared: Some(i.shared().0),
                };
                let key = g.key.clone();
                self.orders.send(Order::Add(peer)).await?;
                self.inside.insert(seat, key.clone());
                say.send(ToServer::Approve { seat, key }).await?;
            }
            Do::Remove(seat) => {
                // First here, then at the server.
                self.orders.send(Order::Remove(seat)).await?;
                self.inside.remove(&seat);
                if let Some(at) = self.seen.iter().position(|g| g.seat == seat) {
                    self.removed.push(self.seen.remove(at).key);
                    say.send(ToServer::Remove { seat }).await?;
                }
            }
            Do::End => (),
        }
        Ok(())
    }
    async fn renew(&mut self, guests: Vec<Seated>, say: &mpsc::Sender<ToServer>) -> Result<()> {
        let mut seen: Vec<Seated> = vec![];
        for g in guests {
            self.open.remove(&g.number);
            let seat = g.seat;
            let sound = (1..SEATS).contains(&seat)
                && plain(&g.name).is_some()
                && seen.iter().all(|o| o.seat != seat)
                && self.invited.contains_key(&g.number);
            if !sound || self.removed.contains(&g.key) {
                say.send(ToServer::Remove { seat }).await?;
                continue;
            }
            match self.inside.get(&seat) {
                // The server missed it while the line was down.
                Some(k) if *k == g.key && !g.approved => {
                    let key = g.key.clone();
                    say.send(ToServer::Approve { seat, key }).await?
                }
                _ => (),
            }
            seen.push(g)
        }
        // Whoever left, or came with another key, has to be let in anew.
        let gone: Vec<u8> = self
            .inside
            .iter()
            .filter(|(s, k)| !seen.iter().any(|g| g.seat == **s && g.key == **k))
            .map(|(s, _)| *s)
            .collect();
        for seat in gone {
            self.inside.remove(&seat);
            self.orders.send(Order::Remove(seat)).await?
        }
        self.seen = seen;
        Ok(())
    }
    fn guests(&self, n: &Numbers, stats: &Stats) -> Vec<Guest> {
        let guest = |g: &Seated| Guest {
            seat: g.seat,
            name: g.name.clone(),
            approved: self.inside.contains_key(&g.seat),
            check: (self.invited.get(&g.number)).map_or_else(String::new, |i| i.check(&g.key)),
            connected: g.here && n.connected.contains(&g.seat),
            flow: stats.flow(g.seat),
        };
        self.seen.iter().map(guest).collect()
    }
}
