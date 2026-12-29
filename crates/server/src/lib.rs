//! Brings the devices of a round together, and passes their encrypted packets
//! on. Keeps everything in memory only and never writes names, addresses or
//! invitations anywhere.
mod rooms;
use anyhow::Result;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::{Router, routing::get};
pub use rooms::Settings;
use rooms::{Rooms, Sitting};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{Receiver, Sender, channel};
use tokio::time::timeout;
use wyrmlink_core::round::{ALIVE, LARGEST, RELAY, ToDevice, ToServer};

const CONNECTIONS: usize = 600;
const PER_SOURCE: usize = 20;
/// Messages in one minute. More is no app of ours.
const MESSAGES: u32 = 120;

struct Shared {
    rooms: Mutex<Rooms>,
    open: Mutex<HashMap<IpAddr, usize>>,
    proxy: bool,
    silence: Duration,
}
/// Starts the relay as well. It gets a new certificate each time.
pub fn router(settings: Settings, relay: SocketAddr) -> Result<(Router, SocketAddr)> {
    let made = rcgen::generate_simple_self_signed([RELAY.into()])?;
    let key = PrivatePkcs8KeyDer::from(made.key_pair.serialize_der());
    let chain = vec![made.cert.der().clone()];
    let running = wyrmlink_relay::start(relay, chain, PrivateKeyDer::Pkcs8(key), vec![])?;
    let address = running.address;
    let mut settings = settings;
    if settings.relay_port == 0 {
        settings.relay_port = address.port()
    }
    let certificate = hex::encode(made.cert.der());
    let (proxy, silence) = (settings.proxy, settings.lease);
    let shared = Arc::new(Shared {
        rooms: Mutex::new(Rooms::new(settings, running, certificate)),
        open: Default::default(),
        proxy,
        silence,
    });
    let weak = Arc::downgrade(&shared);
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(500));
        loop {
            tick.tick().await;
            let Some(s) = weak.upgrade() else { return };
            s.rooms.lock().unwrap().tidy(Instant::now());
        }
    });
    let router = Router::new()
        .route("/v1/round", get(connect))
        .route("/runde", get(page))
        .route("/gesund", get(|| async { "ok" }))
        .with_state(shared);
    Ok((router, address))
}
/// For whoever opens the link in a browser. The secret stays there: browsers do
/// not send what comes after the #.
async fn page() -> Response {
    let safe = [
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; form-action 'none'; base-uri 'none'",
        ),
    ];
    (safe, Html(include_str!("runde.html"))).into_response()
}
/// Neighbours in one IPv6 network usually are one and the same home.
fn source(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(a) => {
            let s = a.segments();
            IpAddr::V6([s[0], s[1], s[2], s[3], 0, 0, 0, 0].into())
        }
        v4 => v4,
    }
}
async fn connect(
    State(s): State<Arc<Shared>>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    up: WebSocketUpgrade,
) -> Response {
    let mut ip = from.ip();
    if s.proxy {
        // The last entry is the one our own proxy has added.
        let said = headers
            .get_all("x-forwarded-for")
            .iter()
            .next_back()
            .and_then(|v| v.to_str().ok()?.rsplit(',').next()?.trim().parse().ok());
        let Some(said) = said else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        ip = said
    }
    // Browsers are no clients of ours, and foreign pages should not use us.
    if headers.contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let ip = source(ip);
    let Some(counted) = Counted::take(&s, ip) else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let mut response = up
        .max_message_size(LARGEST)
        .max_frame_size(LARGEST)
        .on_upgrade(move |socket| async move {
            let _counted = counted;
            serve(&s, ip, socket).await
        });
    response.headers_mut().insert(
        wyrmlink_core::round::LINK_HEADER,
        header::HeaderValue::from_static("1"),
    );
    response
}
/// Counts open connections, whatever way they end.
struct Counted(Arc<Shared>, IpAddr);
impl Counted {
    fn take(s: &Arc<Shared>, ip: IpAddr) -> Option<Self> {
        let mut open = s.open.lock().unwrap();
        if open.values().sum::<usize>() >= CONNECTIONS {
            return None;
        }
        let n = open.entry(ip).or_default();
        if *n >= PER_SOURCE {
            return None;
        }
        *n += 1;
        Some(Self(s.clone(), ip))
    }
}
impl Drop for Counted {
    fn drop(&mut self) {
        let mut open = self.0.open.lock().unwrap();
        if let Some(n) = open.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                open.remove(&self.1);
            }
        }
    }
}
async fn say(socket: &mut WebSocket, m: &ToDevice) -> bool {
    let Ok(text) = serde_json::to_string(m) else {
        return false;
    };
    let send = socket.send(Message::Text(text.into()));
    matches!(timeout(Duration::from_secs(5), send).await, Ok(Ok(())))
}
async fn close(socket: &mut WebSocket, reason: &str) {
    let reason = reason.into();
    say(socket, &ToDevice::Closed { reason }).await;
    let _ = timeout(Duration::from_secs(2), socket.send(Message::Close(None))).await;
    // Windows throws the last message away if we hang up while something of the
    // other side is still unread. So it hangs up first, but gets no long wait.
    let read = async { while let Some(Ok(_)) = socket.recv().await {} };
    let _ = timeout(Duration::from_secs(2), read).await;
}
enum Heard {
    Message(ToServer),
    Nonsense,
    Gone,
}
async fn hear(socket: &mut WebSocket) -> Heard {
    loop {
        return match socket.recv().await {
            Some(Ok(Message::Text(t))) => match serde_json::from_str(&t) {
                Ok(m) => Heard::Message(m),
                Err(_) => Heard::Nonsense,
            },
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            Some(Ok(Message::Binary(_))) => Heard::Nonsense,
            _ => Heard::Gone,
        };
    }
}
async fn serve(s: &Shared, ip: IpAddr, mut socket: WebSocket) {
    let (send, mut rest) = channel(32);
    let first = match timeout(Duration::from_secs(10), hear(&mut socket)).await {
        Ok(Heard::Message(m)) => m,
        Ok(Heard::Gone) => return,
        _ => return close(&mut socket, "Unerwartete Nachricht").await,
    };
    match s.enter(ip, first, send) {
        Ok(Some(at)) => sit(s, at, &mut socket, &mut rest).await,
        // Only wanted to look.
        Ok(None) => {
            if let Some(m) = rest.recv().await {
                say(&mut socket, &m).await;
            }
            let _ = timeout(Duration::from_secs(2), hear(&mut socket)).await;
        }
        Err(why) => close(&mut socket, why).await,
    }
}
async fn sit(s: &Shared, at: Sitting, socket: &mut WebSocket, rest: &mut Receiver<ToDevice>) {
    let mut alive = tokio::time::interval(ALIVE);
    let mut heard = Instant::now();
    let (mut minute, mut count) = (Instant::now(), 0);
    loop {
        tokio::select! {
            // First what was promised, then what comes next.
            biased;
            m = rest.recv() => match m {
                Some(ToDevice::Closed { reason }) => return close(socket, &reason).await,
                Some(m) => if !say(socket, &m).await { break },
                // The device has come back over another connection.
                None => return close(socket, "").await,
            },
            _ = alive.tick() => {
                if heard.elapsed() >= s.silence || !say(socket, &ToDevice::Alive {}).await {
                    break
                }
            }
            m = hear(socket) => {
                heard = Instant::now();
                if minute.elapsed() >= Duration::from_secs(60) {
                    (minute, count) = (heard, 0)
                }
                count += 1;
                let done = match m {
                    Heard::Gone => break,
                    Heard::Message(m) if count <= MESSAGES => s.handle(at, m),
                    _ => Err("Unerwartete Nachricht"),
                };
                if let Err(why) = done {
                    // The seat is free at once, however long saying so takes.
                    s.rooms.lock().unwrap().lost(at, Instant::now());
                    return close(socket, why).await
                }
            }
        }
    }
    s.rooms.lock().unwrap().lost(at, Instant::now());
}
impl Shared {
    fn enter(
        &self,
        ip: IpAddr,
        first: ToServer,
        send: Sender<ToDevice>,
    ) -> Result<Option<Sitting>, &'static str> {
        let (mut r, now) = (self.rooms.lock().unwrap(), Instant::now());
        match first {
            ToServer::Open {
                access,
                name,
                game,
                open,
                hours,
                key,
            } => r
                .open(ip, &access, &name, &game, open, hours, key, send, now)
                .map(Some),
            ToServer::Look { claim } => {
                let info = r.look(ip, &claim, now)?;
                let _ = send.try_send(ToDevice::About { info });
                Ok(None)
            }
            ToServer::Claim { claim, name, key } => {
                r.claim(ip, &claim, &name, key, send, now).map(Some)
            }
            ToServer::Resume { pass } => r.resume(ip, &pass, send, now).map(Some),
            _ => Err("Unerwartete Nachricht"),
        }
    }
    fn handle(&self, at: Sitting, m: ToServer) -> Result<(), &'static str> {
        let (mut r, now) = (self.rooms.lock().unwrap(), Instant::now());
        match m {
            ToServer::Alive {} => Ok(()),
            ToServer::Manage { action } => r.manage(at, action, now),
            ToServer::Invite { claim, number } => r.invite(at, &claim, number, now),
            ToServer::Approve { seat, key } => r.approve(at, seat, &key, now),
            ToServer::Remove { seat } => r.remove(at, seat),
            ToServer::Leave {} => {
                r.leave(at);
                Ok(())
            }
            _ => Err("Unerwartete Nachricht"),
        }
    }
}
impl Drop for Shared {
    fn drop(&mut self) {
        if let Ok(r) = self.rooms.lock() {
            r.close()
        }
    }
}
#[test]
fn sources_are_grouped() {
    let a = |s: &str| source(s.parse().unwrap());
    assert_eq!(a("2001:db8:1:2::1"), a("2001:db8:1:2:3:4:5:6"));
    assert_ne!(a("2001:db8:1:2::1"), a("2001:db8:1:3::1"));
    assert_eq!(a("::ffff:192.0.2.1"), a("192.0.2.1"));
}
