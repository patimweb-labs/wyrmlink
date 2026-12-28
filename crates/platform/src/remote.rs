//! The adapter in the hands of a small program with more rights. The app itself
//! runs without them. Both talk over a pipe that nobody else can reach: when
//! the app ends, however that happens, the pipe closes and the adapter goes.
use crate::Adapter;
use crate::start::{REFUSED, answer, start};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, mpsc};
use wyrmlink_core::{SEATS, TUNNEL_MTU, Taken};

pub const PROGRAM: &str = "wyrmlink-dienst";
const ADAPTER: &str = "wyrmlink0";
/// Packets that may wait. Old game data is worth nothing.
const QUEUE: usize = 256;

/// The only thing that can be asked for.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wish {
    me: Ipv4Addr,
    peers: Vec<Ipv4Addr>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Answer {
    Ready,
    Taken(String),
    Failed(String),
}
impl Wish {
    /// Only what a round can look like: a few neighbours in our own range. The
    /// program must be no tool to turn other traffic around.
    fn sound(&self) -> bool {
        let ours = |a: &Ipv4Addr| a.octets()[0] == 10 && (64..192).contains(&a.octets()[1]);
        let near = |a: &Ipv4Addr| u32::from(*a).abs_diff(u32::from(self.me)) < SEATS as u32;
        ours(&self.me)
            && (1..SEATS as usize).contains(&self.peers.len())
            && self
                .peers
                .iter()
                .all(|p| ours(p) && near(p) && *p != self.me)
    }
}
async fn put(to: &mut (impl AsyncWrite + Unpin), packet: &[u8]) -> std::io::Result<()> {
    let mut m = Vec::with_capacity(packet.len() + 2);
    m.extend((packet.len() as u16).to_be_bytes());
    m.extend(packet);
    to.write_all(&m).await?;
    to.flush().await
}
async fn take(from: &mut (impl AsyncRead + Unpin), buf: &mut [u8]) -> std::io::Result<usize> {
    let n = from.read_u16().await? as usize;
    let place = buf.get_mut(..n).ok_or(std::io::ErrorKind::InvalidData)?;
    from.read_exact(place).await?;
    Ok(n)
}
async fn line(from: &mut (impl AsyncBufReadExt + Unpin)) -> std::io::Result<String> {
    let mut s = String::new();
    from.take(4096).read_line(&mut s).await?;
    Ok(s)
}
/// The side with the rights. Returns when the app is gone.
pub async fn serve(from: impl AsyncRead + Unpin, mut to: impl AsyncWrite + Unpin) -> Result<()> {
    let mut from = BufReader::new(from);
    let wish: Wish = serde_json::from_str(&line(&mut from).await?)?;
    ensure!(wish.sound(), "Diese Adressen gehören zu keiner Runde");
    let opened = Adapter::open(ADAPTER, wish.me, &wish.peers, TUNNEL_MTU).await;
    let (answer, adapter) = match opened {
        Ok(a) => (Answer::Ready, Some(a)),
        Err(e) if e.is::<Taken>() => (Answer::Taken(e.to_string()), None),
        Err(e) => (Answer::Failed(format!("{e:#}")), None),
    };
    let mut text = serde_json::to_string(&answer)?;
    text.push('\n');
    to.write_all(text.as_bytes()).await?;
    to.flush().await?;
    let Some(a) = adapter else { return Ok(()) };
    #[cfg(unix)]
    give_up_rights()?;
    let out = async {
        let mut b = vec![0; 65536];
        loop {
            let n = a.receive(&mut b).await?;
            if n <= TUNNEL_MTU as usize {
                put(&mut to, &b[..n]).await?
            }
        }
    };
    let back = async {
        let mut b = vec![0; TUNNEL_MTU as usize];
        loop {
            let n = take(&mut from, &mut b).await?;
            // One packet the system does not like is no reason to stop.
            let _ = a.send(&b[..n]).await;
        }
    };
    // Cancelled in the middle of a packet only when everything ends anyway.
    let _: std::io::Result<()> = tokio::select! { r = out => r, r = back => r };
    Ok(())
}
/// What the program does, from start to end.
pub async fn helper(argument: Option<&str>) -> Result<()> {
    let (from, to) = answer(argument).await?;
    serve(from, to).await
}
/// Adapter and routes exist and go with the open file. From here on foreign
/// packets are handled, and nothing of that needs rights.
#[cfg(unix)]
fn give_up_rights() -> Result<()> {
    // Inside a test network there may be no other user to become.
    if cfg!(target_os = "linux") && std::env::var_os("PKEXEC_UID").is_none() {
        return Ok(());
    }
    // On macOS -2, here as well as there "nobody".
    const NOBODY: u32 = if cfg!(target_os = "linux") {
        65534
    } else {
        u32::MAX - 1
    };
    // Changes all threads and all three kinds of identity, as we are root.
    let done = unsafe {
        libc::setgroups(0, std::ptr::null()) == 0
            && libc::setgid(NOBODY) == 0
            && libc::setuid(NOBODY) == 0
            && libc::setuid(0) != 0
    };
    ensure!(done, "Rechte nicht abgegeben");
    #[cfg(target_os = "linux")]
    unsafe {
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)
    };
    Ok(())
}
/// The side without rights.
pub struct Remote {
    packets: Mutex<mpsc::Receiver<Vec<u8>>>,
    send: mpsc::Sender<Vec<u8>>,
}
impl Remote {
    /// Asks the person for the rights, in a window of the system.
    pub async fn open(program: &Path, me: Ipv4Addr, peers: &[Ipv4Addr]) -> Result<Self> {
        ensure!(program.is_file(), "Das Hilfsprogramm fehlt neben WyrmLink");
        let (from, to) = start(program).await?;
        Self::begin(from, to, me, peers).await
    }
    async fn begin(
        from: impl AsyncRead + Unpin + Send + 'static,
        mut to: impl AsyncWrite + Unpin + Send + 'static,
        me: Ipv4Addr,
        peers: &[Ipv4Addr],
    ) -> Result<Self> {
        let peers = peers.to_vec();
        let mut wish = serde_json::to_string(&Wish { me, peers })?;
        wish.push('\n');
        // Fails when the person has refused, and then so does the answer.
        let _ = to.write_all(wish.as_bytes()).await;
        let _ = to.flush().await;
        let mut from = BufReader::new(from);
        let said = line(&mut from).await?;
        ensure!(!said.is_empty(), REFUSED);
        match serde_json::from_str(&said)? {
            Answer::Ready => (),
            Answer::Taken(why) => return Err(Taken(why).into()),
            Answer::Failed(why) => bail!(why),
        }
        let (got, packets) = mpsc::channel(QUEUE);
        let (send, mut rest) = mpsc::channel::<Vec<u8>>(QUEUE);
        let gone = Arc::new(tokio::sync::Notify::new());
        let over = gone.clone();
        tokio::spawn(async move {
            let mut b = vec![0; TUNNEL_MTU as usize];
            while let Ok(n) = take(&mut from, &mut b).await {
                if let Err(mpsc::error::TrySendError::Closed(_)) = got.try_send(b[..n].to_vec()) {
                    break;
                }
            }
            over.notify_one();
        });
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    p = rest.recv() => match p {
                        Some(p) if put(&mut to, &p).await.is_ok() => (),
                        // Closing the pipe is what ends the other side.
                        _ => break,
                    },
                    _ = gone.notified() => break,
                }
            }
        });
        Ok(Self {
            packets: Mutex::new(packets),
            send,
        })
    }
    pub async fn receive(&self, buf: &mut [u8]) -> std::io::Result<usize> {
        let p = self.packets.lock().await.recv().await;
        let p = p.ok_or(std::io::ErrorKind::BrokenPipe)?;
        buf[..p.len()].copy_from_slice(&p);
        Ok(p.len())
    }
    pub async fn send(&self, packet: &[u8]) -> std::io::Result<()> {
        match self.send.try_send(packet.to_vec()) {
            Err(mpsc::error::TrySendError::Closed(_)) => Err(std::io::ErrorKind::BrokenPipe.into()),
            _ => Ok(()),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn wish(me: [u8; 4], peers: &[[u8; 4]]) -> bool {
        let peers = peers.iter().map(|p| (*p).into()).collect();
        Wish {
            me: me.into(),
            peers,
        }
        .sound()
    }
    #[test]
    fn only_rounds_can_be_wished_for() {
        assert!(wish([10, 77, 0, 9], &[[10, 77, 0, 10]]));
        assert!(!wish([10, 77, 0, 9], &[]));
        assert!(!wish([10, 77, 0, 9], &[[10, 77, 0, 9]]));
        assert!(!wish([10, 77, 0, 9], &[[10, 77, 9, 9]]));
        assert!(!wish([10, 0, 0, 1], &[[10, 0, 0, 2]]));
        assert!(!wish([192, 168, 1, 1], &[[192, 168, 1, 2]]));
        assert!(!wish([8, 8, 8, 8], &[[8, 8, 8, 9]]));
        assert!(!wish([10, 77, 0, 1], &[[10, 77, 0, 2]; 8]));
    }
    #[tokio::test]
    async fn odd_wishes_change_nothing() {
        for s in [
            "",
            "{}\n",
            "{\"me\":\"8.8.8.8\",\"peers\":[\"8.8.8.9\"]}\n",
            "{\"me\":\"10.77.0.1\",\"peers\":[\"10.77.0.2\"],\"run\":\"sh\"}\n",
        ] {
            let mut out = vec![];
            assert!(serve(s.as_bytes(), &mut out).await.is_err(), "{s}");
            assert!(out.is_empty());
        }
    }
    #[tokio::test]
    async fn packets_stay_whole_on_the_pipe() {
        let (here, there) = tokio::io::duplex(1 << 16);
        let (from, to) = tokio::io::split(here);
        tokio::spawn(async move {
            let (from, mut to) = tokio::io::split(there);
            let mut from = BufReader::new(from);
            line(&mut from).await.unwrap();
            to.write_all(b"\"ready\"\n").await.unwrap();
            let mut b = [0; 2000];
            while let Ok(n) = take(&mut from, &mut b).await {
                put(&mut to, &b[..n]).await.unwrap()
            }
        });
        let me = [10, 77, 0, 1].into();
        let peers = [[10, 77, 0, 2].into()];
        let r = Remote::begin(from, to, me, &peers).await.unwrap();
        let mut b = [0; 2000];
        for n in [1, 20, 1264, 3] {
            r.send(&vec![n as u8; n]).await.unwrap();
            assert_eq!(r.receive(&mut b).await.unwrap(), n);
            assert!(b[..n].iter().all(|v| *v == n as u8));
        }
    }
    #[tokio::test]
    async fn a_refusal_is_explained() {
        let me = [10, 77, 0, 1].into();
        let r = Remote::begin(&b""[..], tokio::io::sink(), me, &[]).await;
        assert_eq!(r.err().unwrap().to_string(), REFUSED);
        let r = Remote::begin(&b"{\"taken\":\"x\"}\n"[..], tokio::io::sink(), me, &[]).await;
        assert!(r.err().unwrap().is::<Taken>());
    }
}
