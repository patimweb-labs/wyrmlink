//! The network adapter. Everything here disappears together with the process,
//! also if it is killed: the system owns nothing that would have to be undone.
pub mod remote;
mod start;
use anyhow::{Context, Result, bail};
use route_manager::{AsyncRouteManager, Route};
use std::net::{IpAddr, Ipv4Addr};
use tun_rs::{AsyncDevice, DeviceBuilder};

pub struct Adapter {
    device: AsyncDevice,
}
/// A route that already leads somewhere else, such as another VPN.
fn conflict(routes: &[Route], wanted: &[Ipv4Addr]) -> Option<(Ipv4Addr, String)> {
    for r in routes {
        let IpAddr::V4(net) = r.destination() else {
            continue;
        };
        // The default route leads everywhere and is no conflict.
        let bits = r.prefix() as u32;
        if bits == 0 {
            continue;
        }
        let mask = u32::MAX << (32 - bits.min(32));
        for w in wanted {
            if u32::from(*w) & mask == u32::from(net) & mask {
                return Some((*w, format!("{net}/{bits}")));
            }
        }
    }
    None
}
impl Adapter {
    /// Needs the rights to change the network. Fails before anything was changed
    /// if one of the addresses is already in use.
    pub async fn open(name: &str, me: Ipv4Addr, peers: &[Ipv4Addr], mtu: u16) -> Result<Self> {
        for a in peers.iter().chain([&me]) {
            if !a.is_private() {
                bail!("{a} ist keine private Adresse")
            }
        }
        let mut routes = AsyncRouteManager::new()?;
        let wanted: Vec<_> = peers.iter().copied().chain([me]).collect();
        if let Some((a, net)) = conflict(&routes.list().await?, &wanted) {
            let why = format!("{a} gehört auf diesem Rechner schon zum Netz {net}");
            return Err(wyrmlink_core::Taken(why).into());
        }
        let builder = DeviceBuilder::new().ipv4(me, 32, None);
        // Only for IPv4: Windows refuses anything below 1280 for IPv6, which the
        // tunnel does not carry anyway.
        #[cfg(windows)]
        let builder = builder.mtu_v4(mtu);
        // With these rights the library may only come from our own folder.
        #[cfg(windows)]
        let builder = match std::env::current_exe()?.with_file_name("wintun.dll") {
            p if p.is_file() => builder.wintun_file(p.to_string_lossy().into_owned()),
            _ if cfg!(test) => builder,
            _ => bail!("Neben dem Programm fehlt wintun.dll"),
        };
        #[cfg(not(windows))]
        let builder = builder.mtu(mtu);
        // macOS numbers its adapters by itself.
        let builder = if cfg!(target_os = "macos") {
            builder
        } else {
            builder.name(name)
        };
        let device = builder
            .build_async()
            .context("Netzwerkadapter nicht angelegt")?;
        let index = device.if_index()?;
        for p in peers {
            let r = Route::new(IpAddr::V4(*p), 32).with_if_index(index);
            // On an error the adapter goes, and with it all routes to it.
            routes.add(&r).await.context("Route nicht angelegt")?;
        }
        Ok(Self { device })
    }
    pub fn name(&self) -> String {
        self.device.name().unwrap_or_default()
    }
    pub async fn receive(&self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.device.recv(buf).await
    }
    pub async fn send(&self, packet: &[u8]) -> std::io::Result<()> {
        self.device.send(packet).await.map(|_| ())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn other_networks_are_noticed() {
        let route = |a: [u8; 4], n| Route::new(IpAddr::V4(a.into()), n);
        let mine = [Ipv4Addr::new(10, 77, 0, 1)];
        assert!(conflict(&[route([0; 4], 0), route([192, 168, 0, 0], 16)], &mine).is_none());
        assert!(conflict(&[route([10, 77, 1, 0], 24)], &mine).is_none());
        for r in [route([10, 0, 0, 0], 8), route([10, 77, 0, 1], 32)] {
            assert!(conflict(&[r], &mine).is_some())
        }
    }
    /// Run only in a virtual machine or a network of its own.
    #[tokio::test]
    #[ignore = "Changes the network of this machine"]
    async fn an_adapter_comes_and_goes() {
        let list = async || {
            let all = AsyncRouteManager::new().unwrap().list().await.unwrap();
            let mut all: Vec<_> = all.iter().map(|r| format!("{r:?}")).collect();
            all.sort();
            all
        };
        let before = list().await;
        let me = Ipv4Addr::new(10, 213, 77, 1);
        let peers = [2, 3].map(|n| Ipv4Addr::new(10, 213, 77, n));
        let a = Adapter::open("wyrmtest", me, &peers, 1264).await.unwrap();
        let during = list().await;
        assert!(
            peers
                .iter()
                .all(|p| during.iter().any(|r| r.contains(&p.to_string())))
        );
        // A second one with the same addresses must not get in the way.
        assert!(Adapter::open("wyrmtest2", me, &peers, 1264).await.is_err());
        drop(a);
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        assert_eq!(list().await, before);
    }
    /// The whole way with the real program: started, asked, used, gone.
    /// Needs its path in WYRMLINK_DIENST.
    #[tokio::test]
    #[ignore = "Changes the network of this machine"]
    async fn the_helper_brings_an_adapter() {
        let program = std::env::var_os("WYRMLINK_DIENST").expect("WYRMLINK_DIENST");
        let me = Ipv4Addr::new(10, 113, 77, 1);
        let peers = [2, 3].map(|n| Ipv4Addr::new(10, 113, 77, n));
        let there = async || {
            let all = AsyncRouteManager::new().unwrap().list().await.unwrap();
            all.iter().any(|r| r.destination() == IpAddr::V4(peers[0]))
        };
        let a = remote::Remote::open(program.as_ref(), me, &peers).await;
        let a = a.unwrap();
        assert!(there().await);
        // A packet from the system arrives here.
        let s = tokio::net::UdpSocket::bind((me, 0)).await.unwrap();
        let mut b = vec![0; 2000];
        let got = async {
            loop {
                s.send_to(b"hello", (peers[0], 7777)).await.unwrap();
                let wait = std::time::Duration::from_millis(300);
                if let Ok(n) = tokio::time::timeout(wait, a.receive(&mut b)).await
                    && b[..n.unwrap()].ends_with(b"hello")
                {
                    break;
                }
            }
        };
        let most = std::time::Duration::from_secs(10);
        tokio::time::timeout(most, got).await.unwrap();
        drop(a);
        for _ in 0..50 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            if !there().await {
                return;
            }
        }
        panic!("the adapter stays");
    }
}
