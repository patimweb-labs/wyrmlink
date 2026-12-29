//! The line to the server. Comes back by itself after an interruption, but only
//! for as long as the lease lasts.
use anyhow::{Context, Result, bail, ensure};
use futures_util::{SinkExt, StreamExt};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::sync::mpsc::{Receiver, Sender, channel};
use tokio::time::{sleep, timeout};
use tokio_tungstenite::tungstenite::{Message, protocol::WebSocketConfig};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};
use wyrmlink_core::Secret;
use wyrmlink_core::round::{ALIVE, LARGEST, LEASE, ToDevice, ToServer};

// Only a handful exist at the same time.
#[allow(clippy::large_enum_variant)]
pub(crate) enum News {
    Message(ToDevice),
    /// The line is there or not.
    Line(bool, bool),
    /// For good.
    Over(String),
}
pub(crate) struct Socket(WebSocketStream<MaybeTlsStream<TcpStream>>, pub bool);
/// The text comes from outside and is shown to people.
fn short(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(120).collect()
}
impl Socket {
    pub async fn dial(server: &str) -> Result<Self> {
        let url = match server.strip_prefix("https://") {
            Some(name) => format!("wss://{name}/v1/round"),
            // `wyrmlink_core::server` lets this through for one's own computer only.
            None => format!("{}/v1/round", server.replacen("http://", "ws://", 1)),
        };
        // Two choices are compiled in, so one has to be named.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let mut c = WebSocketConfig::default();
        c.max_message_size = Some(LARGEST);
        c.max_frame_size = Some(LARGEST);
        let go = connect_async_with_config(url, Some(c), true);
        let (socket, response) = timeout(Duration::from_secs(10), go)
            .await
            .ok()
            .and_then(Result::ok)
            .context("Server nicht erreichbar")?;
        Ok(Self(
            socket,
            response
                .headers()
                .get(wyrmlink_core::round::LINK_HEADER)
                .is_some_and(|v| v == "1"),
        ))
    }
    pub async fn say(&mut self, m: &ToServer) -> Result<()> {
        let text = serde_json::to_string(m)?;
        timeout(Duration::from_secs(5), self.0.send(Message::text(text)))
            .await
            .ok()
            .and_then(Result::ok)
            .context("Server nicht erreichbar")
    }
    /// None when the line is gone.
    pub async fn hear(&mut self) -> Option<Result<ToDevice>> {
        loop {
            return match self.0.next().await {
                Some(Ok(Message::Text(t))) => {
                    Some(serde_json::from_str(&t).context("Unerwartete Antwort des Servers"))
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                _ => None,
            };
        }
    }
    /// One question, one answer.
    pub async fn ask(&mut self, m: &ToServer) -> Result<ToDevice> {
        self.say(m).await?;
        let a = timeout(Duration::from_secs(10), self.hear()).await;
        match a.ok().flatten().context("Server nicht erreichbar")?? {
            ToDevice::Closed { reason } => bail!(short(&reason)),
            m => Ok(m),
        }
    }
}
pub(crate) struct Wire {
    pub say: Sender<ToServer>,
    pub news: Receiver<News>,
}
impl Wire {
    pub fn start(server: String, socket: Socket) -> Self {
        let (say, rest) = channel(32);
        let (tell, news) = channel(32);
        tokio::spawn(async move {
            let why = match keep(&server, socket, rest, &tell).await {
                Ok(why) => why,
                Err(e) => e.to_string(),
            };
            let _ = tell.send(News::Over(why)).await;
        });
        Self { say, news }
    }
}
async fn keep(
    server: &str,
    mut socket: Socket,
    mut rest: Receiver<ToServer>,
    tell: &Sender<News>,
) -> Result<String> {
    let mut pass: Option<Secret> = None;
    let mut alive = tokio::time::interval(ALIVE);
    let mut heard = Instant::now();
    loop {
        let up = tokio::select! {
            m = rest.recv() => match m {
                Some(m) => socket.say(&m).await.is_ok(),
                None => {
                    let _ = socket.say(&ToServer::Leave {}).await;
                    return Ok(String::new());
                }
            },
            _ = alive.tick() => {
                heard.elapsed() < ALIVE * 2 && socket.say(&ToServer::Alive {}).await.is_ok()
            }
            m = socket.hear() => match m {
                Some(m) => {
                    heard = Instant::now();
                    match m? {
                        ToDevice::Closed { reason } => return Ok(short(&reason)),
                        ToDevice::Alive {} => (),
                        m => {
                            if let ToDevice::Seat { place, .. } = &m {
                                pass = Some(place.pass.clone())
                            }
                            tell.send(News::Message(m)).await?
                        }
                    }
                    true
                }
                None => false,
            },
        };
        if up {
            continue;
        }
        let pass = pass.as_ref().context("Verbindung zum Server verloren")?;
        tell.send(News::Line(false, false)).await?;
        // Orders meant for the old line are repeated with the next table.
        socket = loop {
            let left = LEASE.saturating_sub(heard.elapsed());
            ensure!(!left.is_zero(), "Verbindung zum Server verloren");
            let again = async {
                let mut s = Socket::dial(server).await?;
                let pass = pass.clone();
                s.say(&ToServer::Resume { pass }).await?;
                anyhow::Ok(s)
            };
            tokio::select! {
                s = timeout(left, again) => match s {
                    Ok(Ok(s)) => break s,
                    _ => sleep(Duration::from_millis(700)).await,
                },
                m = rest.recv() => if m.is_none() { return Ok(String::new()) },
            }
        };
        alive.reset();
        tell.send(News::Line(true, socket.1)).await?;
    }
}
