//! Who sits in which round. Only in memory: with the server the rounds end.
use anyhow::Result;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tokio::sync::mpsc::Sender;
use wyrmlink_core::round::{HOURS, Info, LEASE, Place, Seated, ToDevice, plain, sound_openings};
use wyrmlink_core::{HOST, Opening, SEATS, Secret};
use wyrmlink_relay::{Running, Ticket};

const MINUTE: Duration = Duration::from_secs(60);
const WRONG_PER_SOURCE: usize = 5;
const WRONG_IN_ALL: usize = 100;
const SOURCES: usize = 10_000;
const WORD: &str = "Das Kennwort des Servers stimmt nicht";
const ROOMS: usize = 50;
const ROOMS_PER_SOURCE: usize = 3;
use wyrmlink_core::round::{LinkAction, MAX_LINKS as INVITES};
pub const UNKNOWN: &str = "Einladung ungültig oder abgelaufen";
const TOO_MANY: &str = "Zu viele Versuche, bitte eine Minute warten";
const NOT_NOW: &str = "Gerade nicht möglich";
const ODD: &str = "Unerwartete Nachricht";

#[derive(Clone)]
pub struct Settings {
    /// The word a host needs.
    pub access: String,
    /// The proxy in front says where a connection comes from.
    pub proxy: bool,
    /// Where devices find the relay. An empty name is the one of the server.
    pub relay_name: String,
    pub relay_port: u16,
    pub invite: Duration,
    /// How long a guest waits for the host.
    pub ask: Duration,
    pub lease: Duration,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            access: String::new(),
            proxy: false,
            relay_name: String::new(),
            relay_port: 8443,
            invite: Duration::from_secs(3600),
            ask: Duration::from_secs(90),
            lease: LEASE,
        }
    }
}
type Hash = [u8; 32];
fn hash(b: &[u8]) -> Hash {
    Sha256::digest(b).into()
}
/// Where a connection sits. `line` tells an old connection from a new one.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Sitting {
    pub room: u64,
    pub seat: u8,
    line: u64,
}
struct Member {
    name: String,
    key: Secret,
    number: u32,
    approved: bool,
    since: Instant,
    pass: Hash,
    line: u64,
    send: Option<Sender<ToDevice>>,
    /// Lost the connection then.
    gone: Option<Instant>,
}
struct Room {
    source: IpAddr,
    game: String,
    open: Vec<Opening>,
    until: Instant,
    first: Ipv4Addr,
    members: BTreeMap<u8, Member>,
    invites: HashMap<Hash, (u32, Instant)>,
}
pub struct Rooms {
    settings: Settings,
    relay: Running,
    certificate: String,
    rooms: HashMap<u64, Room>,
    wrong: HashMap<IpAddr, VecDeque<Instant>>,
    wrong_in_all: VecDeque<Instant>,
    lines: u64,
}
fn recent(times: &mut VecDeque<Instant>, now: Instant) -> usize {
    while times
        .front()
        .is_some_and(|t| now.saturating_duration_since(*t) >= MINUTE)
    {
        times.pop_front();
    }
    times.len()
}
fn random<const N: usize>() -> Result<[u8; N], &'static str> {
    let mut b = [0; N];
    getrandom::fill(&mut b).map_err(|_| NOT_NOW)?;
    Ok(b)
}
fn closed(reason: &str) -> ToDevice {
    ToDevice::Closed {
        reason: reason.into(),
    }
}
impl Room {
    fn info(&self, now: Instant) -> Info {
        Info {
            host: self
                .members
                .get(&HOST)
                .map(|h| h.name.clone())
                .unwrap_or_default(),
            game: self.game.clone(),
            open: self.open.clone(),
            seconds: self.until.saturating_duration_since(now).as_secs(),
        }
    }
    fn say(&self, seat: u8, m: ToDevice) {
        if let Some(s) = self.members.get(&seat).and_then(|m| m.send.as_ref()) {
            let _ = s.try_send(m);
        }
    }
    /// The whole table, so the host cannot miss a change.
    fn show_host(&self) {
        let guests = self.members.iter().filter(|(s, _)| **s != HOST);
        let guests = guests
            .map(|(seat, m)| Seated {
                seat: *seat,
                name: m.name.clone(),
                key: m.key.clone(),
                number: m.number,
                approved: m.approved,
                here: m.gone.is_none(),
            })
            .collect();
        self.say(HOST, ToDevice::Table { guests })
    }
}
impl Rooms {
    pub fn new(settings: Settings, relay: Running, certificate: String) -> Self {
        Self {
            settings,
            relay,
            certificate,
            rooms: HashMap::new(),
            wrong: HashMap::new(),
            wrong_in_all: VecDeque::new(),
            lines: 0,
        }
    }
    fn line(&mut self) -> u64 {
        self.lines += 1;
        self.lines
    }
    /// Counts what did not fit, for everything that can be guessed.
    fn tried<T>(
        &mut self,
        ip: IpAddr,
        now: Instant,
        what: &'static str,
        check: impl FnOnce(&mut Self) -> Option<T>,
    ) -> Result<T, &'static str> {
        self.wrong.retain(|_, t| recent(t, now) > 0);
        let mine = self.wrong.get(&ip).map_or(0, VecDeque::len);
        if mine >= WRONG_PER_SOURCE {
            return Err(TOO_MANY);
        }
        check(self).ok_or_else(|| {
            // Bounded, whoever comes with however many addresses.
            if self.wrong.len() < SOURCES {
                self.wrong.entry(ip).or_default().push_back(now);
            }
            what
        })
    }
    /// Gives a seat a new ticket. The pass stays the same: whoever loses the
    /// connection again right now must still be able to come back.
    fn seat(
        &mut self,
        room: u64,
        seat: u8,
        pass: Option<Secret>,
        now: Instant,
    ) -> Result<(), &'static str> {
        let ticket = Secret(random()?);
        let pass = match pass {
            Some(p) => p,
            None => Secret(random()?),
        };
        let r = self.rooms.get_mut(&room).ok_or(NOT_NOW)?;
        let host_key = r.members.get(&HOST).ok_or(NOT_NOW)?.key.clone();
        let m = r.members.get_mut(&seat).ok_or(NOT_NOW)?;
        // Coming back, the old ticket ends.
        self.relay.revoke(room, seat);
        let granted = self.relay.grant(Ticket {
            ticket: ticket.clone(),
            room,
            seat,
        });
        granted.map_err(|_| NOT_NOW)?;
        m.pass = hash(&pass.0);
        let place = Place {
            seat,
            first: r.first,
            host_key,
            relay_name: self.settings.relay_name.clone(),
            relay_port: self.settings.relay_port,
            certificate: self.certificate.clone(),
            ticket,
            pass,
        };
        let info = r.info(now);
        r.say(seat, ToDevice::Seat { place, info });
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        &mut self,
        ip: IpAddr,
        access: &str,
        name: &str,
        game: &str,
        open: Vec<Opening>,
        hours: u8,
        key: Secret,
        send: Sender<ToDevice>,
        now: Instant,
    ) -> Result<Sitting, &'static str> {
        // Only this word can be guessed at all, so only here all sources count
        // together. Invitations are too long for that, and a limit for everybody
        // would let a stranger keep all guests out.
        if recent(&mut self.wrong_in_all, now) >= WRONG_IN_ALL {
            return Err(TOO_MANY);
        }
        let word = self.tried(ip, now, WORD, |s| {
            let right = hash(s.settings.access.as_bytes());
            let some = !s.settings.access.is_empty();
            (some && bool::from(hash(access.as_bytes()).ct_eq(&right))).then_some(())
        });
        if word == Err(WORD) {
            self.wrong_in_all.push_back(now)
        }
        word?;
        let (name, game) = (plain(name).ok_or(ODD)?, plain(game).ok_or(ODD)?);
        if !HOURS.contains(&hours) || !sound_openings(&open) {
            return Err(ODD);
        }
        let mine = self.rooms.values().filter(|r| r.source == ip).count();
        if self.rooms.len() >= ROOMS || mine >= ROOMS_PER_SOURCE {
            return Err("Auf diesem Server laufen schon zu viele Runden");
        }
        let (room, first) = loop {
            let b = random::<11>()?;
            let room = u64::from_le_bytes(b[..8].try_into().unwrap());
            // Away from the ends, where routers and home networks like to be.
            let first = Ipv4Addr::new(10, 64 + b[8] % 128, b[9], 8 * (1 + b[10] % 30) + 1);
            let taken = self.rooms.values().any(|r| r.first == first);
            if !taken && !self.rooms.contains_key(&room) {
                break (room, first);
            }
        };
        let line = self.line();
        let host = Member {
            name,
            key,
            number: 0,
            approved: true,
            since: now,
            pass: [0; 32],
            line,
            send: Some(send),
            gone: None,
        };
        self.rooms.insert(
            room,
            Room {
                source: ip,
                game,
                open,
                until: now + Duration::from_secs(hours as u64 * 3600),
                first,
                members: [(HOST, host)].into(),
                invites: HashMap::new(),
            },
        );
        if let Err(e) = self.seat(room, HOST, None, now) {
            self.end(room, e);
            return Err(e);
        }
        Ok(Sitting {
            room,
            seat: HOST,
            line,
        })
    }
    fn invited(&self, claim: &Secret, now: Instant) -> Option<u64> {
        let h = hash(&claim.0);
        let fits = |r: &Room| r.invites.get(&h).is_some_and(|(_, until)| now < *until);
        self.rooms.iter().find(|(_, r)| fits(r)).map(|(id, _)| *id)
    }
    pub fn look(&mut self, ip: IpAddr, claim: &Secret, now: Instant) -> Result<Info, &'static str> {
        self.tried(ip, now, UNKNOWN, |s| {
            let room = s.invited(claim, now)?;
            Some(s.rooms[&room].info(now))
        })
    }
    /// Finds and uses up in one step: a second one comes too late.
    pub fn claim(
        &mut self,
        ip: IpAddr,
        claim: &Secret,
        name: &str,
        key: Secret,
        send: Sender<ToDevice>,
        now: Instant,
    ) -> Result<Sitting, &'static str> {
        let name = plain(name).ok_or(ODD)?;
        let room = self.tried(ip, now, UNKNOWN, |s| s.invited(claim, now))?;
        let line = self.line();
        let r = self.rooms.get_mut(&room).ok_or(UNKNOWN)?;
        // Not used up when the table is full.
        let seat = (1..SEATS).find(|s| !r.members.contains_key(s));
        let seat = seat.ok_or("In dieser Runde ist kein Platz mehr")?;
        if r.members.values().any(|m| m.key == key) {
            return Err(ODD);
        }
        let (number, _) = r.invites.remove(&hash(&claim.0)).ok_or(UNKNOWN)?;
        let guest = Member {
            name,
            key,
            number,
            approved: false,
            since: now,
            pass: random()?,
            line,
            send: Some(send),
            gone: None,
        };
        r.members.insert(seat, guest);
        let info = r.info(now);
        r.say(seat, ToDevice::About { info });
        r.show_host();
        Ok(Sitting { room, seat, line })
    }
    pub fn resume(
        &mut self,
        ip: IpAddr,
        pass: &Secret,
        send: Sender<ToDevice>,
        now: Instant,
    ) -> Result<Sitting, &'static str> {
        let h = hash(&pass.0);
        let (room, seat) = self.tried(ip, now, "Die Runde ist beendet", |s| {
            s.rooms.iter().find_map(|(id, r)| {
                let mut all = r.members.iter();
                let seat = all.find(|(_, m)| m.approved && m.pass == h)?.0;
                Some((*id, *seat))
            })
        })?;
        let line = self.line();
        let r = self.rooms.get_mut(&room).ok_or(NOT_NOW)?;
        let m = r.members.get_mut(&seat).ok_or(NOT_NOW)?;
        // The old line ends with its sender.
        (m.send, m.line, m.gone) = (Some(send), line, None);
        self.seat(room, seat, Some(pass.clone()), now)?;
        self.rooms[&room].show_host();
        Ok(Sitting { room, seat, line })
    }
    fn current(&mut self, s: Sitting) -> Option<&mut Room> {
        let r = self.rooms.get_mut(&s.room)?;
        (r.members.get(&s.seat)?.line == s.line).then_some(r)
    }
    pub fn manage(
        &mut self,
        s: Sitting,
        action: LinkAction,
        now: Instant,
    ) -> Result<(), &'static str> {
        let life = self.settings.invite;
        let r = self.current(s).filter(|_| s.seat == HOST).ok_or(ODD)?;
        r.invites.retain(|_, (_, end)| now < *end);
        match action {
            LinkAction::List {} => (),
            LinkAction::RevokeAll {} => r.invites.clear(),
            LinkAction::Create { claim, number } => {
                if r.invites.len() < INVITES && !r.invites.values().any(|(n, _)| *n == number) {
                    r.invites
                        .entry(hash(&claim.0))
                        .or_insert((number, (now + life).min(r.until)));
                }
            }
        }
        let open = r
            .invites
            .values()
            .map(|(n, end)| (*n, end.saturating_duration_since(now).as_millis() as u64))
            .collect();
        r.say(HOST, ToDevice::Links { open });
        Ok(())
    }
    pub fn invite(
        &mut self,
        s: Sitting,
        claim: &Secret,
        number: u32,
        now: Instant,
    ) -> Result<(), &'static str> {
        let life = self.settings.invite;
        let r = self.current(s).filter(|_| s.seat == HOST).ok_or(ODD)?;
        r.invites.retain(|_, (_, until)| now < *until);
        let numbers = r.invites.values().any(|(n, _)| *n == number);
        if r.invites.len() >= INVITES || numbers {
            return Err("Zu viele offene Einladungen");
        }
        r.invites.insert(hash(&claim.0), (number, now + life));
        Ok(())
    }
    /// Only this very key. If it has changed meanwhile, nothing happens.
    pub fn approve(
        &mut self,
        s: Sitting,
        seat: u8,
        key: &Secret,
        now: Instant,
    ) -> Result<(), &'static str> {
        let r = self.current(s).filter(|_| s.seat == HOST).ok_or(ODD)?;
        let Some(m) = r.members.get_mut(&seat).filter(|m| m.key == *key) else {
            return Ok(());
        };
        if !std::mem::replace(&mut m.approved, true) {
            self.seat(s.room, seat, None, now)?;
            self.rooms[&s.room].show_host();
        }
        Ok(())
    }
    pub fn remove(&mut self, s: Sitting, seat: u8) -> Result<(), &'static str> {
        let r = self.current(s).filter(|_| s.seat == HOST).ok_or(ODD)?;
        if seat == HOST {
            return Err(ODD);
        }
        let known = r.members.get(&seat).is_some_and(|m| m.approved);
        let why = if known {
            "Der Gastgeber hat dich entfernt"
        } else {
            "Der Gastgeber hat abgelehnt"
        };
        self.stand_up(s.room, seat, why);
        Ok(())
    }
    /// On purpose. The host takes the round along.
    pub fn leave(&mut self, s: Sitting) {
        if self.current(s).is_some() {
            self.stand_up(s.room, s.seat, "Beendet")
        }
    }
    /// The connection is gone. There is a moment to come back.
    pub fn lost(&mut self, s: Sitting, now: Instant) {
        let Some(r) = self.current(s) else { return };
        let m = r.members.get_mut(&s.seat).expect("just seen");
        if !m.approved {
            return self.stand_up(s.room, s.seat, "");
        }
        (m.send, m.gone) = (None, Some(now));
        r.show_host();
    }
    fn stand_up(&mut self, room: u64, seat: u8, why: &str) {
        if seat == HOST {
            return self.end(room, "Der Gastgeber hat die Runde beendet");
        }
        // First the way, then the message.
        self.relay.revoke(room, seat);
        if let Some(r) = self.rooms.get_mut(&room) {
            r.say(seat, closed(why));
            r.members.remove(&seat);
            r.show_host();
        }
    }
    fn end(&mut self, room: u64, why: &str) {
        for seat in 0..SEATS {
            self.relay.revoke(room, seat)
        }
        if let Some(r) = self.rooms.remove(&room) {
            for seat in r.members.keys() {
                r.say(*seat, closed(why))
            }
        }
    }
    /// Once a second.
    pub fn tidy(&mut self, now: Instant) {
        let since = |t: Instant| now.saturating_duration_since(t);
        let (lease, ask) = (self.settings.lease, self.settings.ask);
        let (mut over, mut up) = (vec![], vec![]);
        for (id, r) in &self.rooms {
            if now >= r.until {
                over.push((*id, "Die Zeit der Runde ist um"));
                continue;
            }
            for (seat, m) in &r.members {
                if m.gone.is_some_and(|t| since(t) >= lease) {
                    if *seat == HOST {
                        over.push((*id, "Der Gastgeber ist nicht mehr da"))
                    }
                    up.push((*id, *seat, "Verbindung verloren"))
                } else if !m.approved && since(m.since) >= ask {
                    up.push((*id, *seat, "Der Gastgeber hat nicht geantwortet"))
                }
            }
        }
        for (room, why) in over {
            self.end(room, why)
        }
        for (room, seat, why) in up {
            self.stand_up(room, seat, why)
        }
    }
    pub fn close(&self) {
        self.relay.close()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
    use tokio::sync::mpsc::channel;
    use wyrmlink_core::Protocol;
    fn rooms() -> Rooms {
        let made = rcgen::generate_simple_self_signed(["r".into()]).unwrap();
        let key = PrivatePkcs8KeyDer::from(made.key_pair.serialize_der());
        let chain = vec![made.cert.der().clone()];
        let here = "127.0.0.1:0".parse().unwrap();
        let relay = wyrmlink_relay::start(here, chain, PrivateKeyDer::Pkcs8(key), vec![]);
        let settings = Settings {
            access: "ein-langes-kennwort".into(),
            ..Default::default()
        };
        Rooms::new(settings, relay.unwrap(), String::new())
    }
    fn ip(n: u32) -> IpAddr {
        Ipv4Addr::from(0x0808_0000 + n).into()
    }
    fn open(r: &mut Rooms, from: u32, word: &str, now: Instant) -> Result<Sitting, &'static str> {
        let port = vec![Opening {
            protocol: Protocol::Udp,
            port: 1,
        }];
        let key = Secret([from as u8; 32]);
        r.open(
            ip(from),
            word,
            "Host",
            "Spiel",
            port,
            1,
            key,
            channel(32).0,
            now,
        )
    }
    const RIGHT: &str = "ein-langes-kennwort";
    #[tokio::test]
    async fn many_strangers_cannot_keep_guests_out() {
        let (mut r, now) = (rooms(), Instant::now());
        let host = open(&mut r, 1, RIGHT, now).unwrap();
        let claim = Secret([1; 32]);
        r.invite(host, &claim, 1, now).unwrap();
        for n in 0..1000 {
            assert_eq!(r.look(ip(100 + n), &Secret([2; 32]), now), Err(UNKNOWN));
            let _ = open(&mut r, 5000 + n, "falsch", now);
        }
        // Nobody can guess the word faster, but the guest gets in.
        assert_eq!(open(&mut r, 2, RIGHT, now), Err(TOO_MANY));
        assert!(r.look(ip(3), &claim, now).is_ok());
        assert!(open(&mut r, 2, RIGHT, now + MINUTE).is_ok());
    }
    #[tokio::test]
    async fn a_table_has_eight_seats_and_ends_in_time() {
        let (mut r, now) = (rooms(), Instant::now());
        let host = open(&mut r, 1, RIGHT, now).unwrap();
        let sit = |r: &mut Rooms, n: u8| {
            let claim = Secret([n; 32]);
            r.invite(host, &claim, n as u32, now).unwrap();
            let key = Secret([n + 100; 32]);
            r.claim(ip(n as u32), &claim, "Gast", key, channel(32).0, now)
        };
        for n in 2..9 {
            sit(&mut r, n).unwrap();
        }
        assert!(sit(&mut r, 9).unwrap_err().contains("kein Platz"));
        r.tidy(now + Duration::from_secs(3599));
        assert_eq!(r.rooms.len(), 1);
        r.tidy(now + Duration::from_secs(3600));
        assert!(r.rooms.is_empty());
        // Everything about it is gone, also for the relay.
        assert!(r.look(ip(1), &Secret([9; 32]), now).is_err());
    }
}
