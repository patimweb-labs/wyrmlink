//! Test client without a window. `wyrmlink-node schluessel` makes a key,
//! `wyrmlink-node start DATEI` joins the round described in the file. Secrets
//! are only in that file, never in the arguments.
//! `gastgeber` and `gast` play a whole round with a server: the plan or the
//! link comes from the standard input. This host lets everybody in, so it is
//! for tests only.
use anyhow::{Context, Result, bail, ensure};
use boringtun::x25519::{PublicKey, StaticSecret};
use serde::Deserialize;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;
use wyrmlink_client::{Cards, Do, Phase, Plan, Session};
use wyrmlink_core::{Invitation, Opening, Secret, TUNNEL_MTU};
use wyrmlink_platform::{Adapter, remote};
use wyrmlink_tunnel::engine::{Device, Engine, Peer};
use wyrmlink_tunnel::link::{Link, roots};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Round {
    relay: SocketAddr,
    name: String,
    certificate: String,
    ticket: Secret,
    key: Secret,
    adapter: String,
    seat: u8,
    address: Ipv4Addr,
    open: Vec<Opening>,
    peers: Vec<Partner>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Partner {
    seat: u8,
    /// Public, but written like a secret.
    key: Secret,
    address: Ipv4Addr,
}
struct Card(Adapter);
impl Device for Card {
    async fn receive(&self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.receive(buf).await
    }
    async fn send(&self, packet: &[u8]) -> std::io::Result<()> {
        self.0.send(packet).await
    }
}
struct Far(remote::Remote);
impl Device for Far {
    async fn receive(&self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.receive(buf).await
    }
    async fn send(&self, packet: &[u8]) -> std::io::Result<()> {
        self.0.send(packet).await
    }
}
struct Helped;
impl Cards for Helped {
    type Card = Far;
    async fn open(&self, me: Ipv4Addr, peers: &[Ipv4Addr]) -> Result<Far> {
        let program = std::env::current_exe()?.with_file_name(remote::PROGRAM);
        Ok(Far(remote::Remote::open(&program, me, peers).await?))
    }
}
/// Says what changes and lets everybody in.
async fn sit(mut s: Session, host: bool) -> Result<()> {
    let mut before = (None, None, String::new());
    let end = stopped();
    tokio::pin!(end);
    loop {
        tokio::select! {
            c = s.view.changed() => c?,
            r = &mut end => {
                r?;
                s.act.send(Do::End).await?;
                s.view.wait_for(|v| v.phase == Phase::Ended).await?;
                return Ok(());
            }
        }
        let v = s.view.borrow_and_update().clone();
        for g in v.guests.iter().filter(|g| !g.approved) {
            s.act.send(Do::Approve(g.seat)).await?
        }
        if v.address != before.0 {
            println!("bereit {:?}", v.address);
            // Only a round that stands can have guests.
            if host && v.address.is_some() {
                s.act.send(Do::Invite).await?
            }
        }
        if let Some(l) = v.link.as_ref().filter(|l| Some(*l) != before.1.as_ref()) {
            println!("link {l}");
        }
        let refused = format!("{:?}", v.numbers.refused);
        if refused != before.2 {
            println!("refused {refused}");
        }
        before = (v.address, v.link, refused);
        if v.phase == Phase::Ended {
            println!("ende {}", v.end);
            return Ok(());
        }
    }
}
#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["schluessel"] => {
            let mut b = [0; 32];
            getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("{e}"))?;
            let public = PublicKey::from(&StaticSecret::from(b));
            println!("{} {}", hex::encode(b), hex::encode(public.as_bytes()));
            Ok(())
        }
        ["start", file] => play(file).await,
        ["gastgeber", server] => {
            let access = input()?;
            let open = |protocol, port| Opening { protocol, port };
            let plan = Plan {
                server: wyrmlink_core::server(server).context("Server")?,
                access,
                name: "Gastgeber".into(),
                game: "Testspiel".into(),
                open: vec![
                    open(wyrmlink_core::Protocol::Tcp, 25565),
                    open(wyrmlink_core::Protocol::Udp, 7777),
                ],
                hours: 1,
            };
            sit(wyrmlink_client::host(plan, Helped), true).await
        }
        ["gast"] => {
            let i = Invitation::read(&input()?).context("Einladung")?;
            sit(wyrmlink_client::guest(i, "Gast".into(), Helped), false).await
        }
        _ => bail!("Aufruf: wyrmlink-node schluessel | start DATEI | gastgeber SERVER | gast"),
    }
}
fn input() -> Result<String> {
    let mut s = String::new();
    std::io::stdin().read_line(&mut s)?;
    Ok(s.trim().into())
}
async fn play(file: &str) -> Result<()> {
    let r: Round = serde_json::from_slice(&std::fs::read(file).context("Rundendatei")?)?;
    let roots = roots(&std::fs::read(&r.certificate).context("Zertifikat")?)?;
    // First the way, then the adapter: without a relay nothing is changed here.
    let link = Link::connect(r.relay, &r.name, roots, &r.ticket).await?;
    ensure!(link.seat == r.seat, "Das Relay nennt einen anderen Platz");
    let way = link.connection.clone();
    let addresses: Vec<_> = r.peers.iter().map(|p| p.address).collect();
    let adapter = Adapter::open(&r.adapter, r.address, &addresses, TUNNEL_MTU).await?;
    println!("bereit {} {}", adapter.name(), r.address);
    let peers = r.peers.iter().map(|p| Peer {
        seat: p.seat,
        key: PublicKey::from(p.key.0),
        address: p.address,
        shared: None,
    });
    let secret = StaticSecret::from(r.key.0);
    let mut engine = Engine::new(
        Card(adapter),
        link,
        secret,
        r.address,
        peers.collect(),
        r.open,
    )?;
    let numbers = engine.numbers();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let (_orders, mut rest) = tokio::sync::mpsc::channel(1);
    let work = engine.run(&mut rest);
    tokio::pin!(work);
    let end = stopped();
    tokio::pin!(end);
    let mut before = String::new();
    loop {
        tokio::select! {
            e = &mut work => return e.map_err(|e| anyhow::anyhow!("{e:?}")),
            e = &mut end => return e,
            _ = tick.tick() => {
                let n = numbers.lock().unwrap().clone();
                let line = format!("{n:?} relay {:.1} ms", way.rtt().as_secs_f64() * 1000.);
                if line != before {
                    println!("{line}");
                    before = line
                }
            }
        }
    }
}
async fn stopped() -> Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut end = signal(SignalKind::terminate())?;
        tokio::select! {
            _ = end.recv() => (),
            r = tokio::signal::ctrl_c() => r?,
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    Ok(())
}
