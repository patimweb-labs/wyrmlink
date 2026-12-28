//! What the app and the server agree on: slots, ports, tickets, limits.
mod invite;
pub mod round;
pub use invite::{Invitation, server};
use serde::{Deserialize, Serialize};
use std::fmt;

/// The host of a round always has this place. Guests follow from 1.
pub const HOST: u8 = 0;
/// Devices in one round, the host included.
pub const SEATS: u8 = 8;
/// Largest IP packet inside the tunnel. See docs/STATUS.md for the sum.
pub const TUNNEL_MTU: u16 = 1264;
/// WireGuard adds a header and a tag, the relay one byte for the place.
pub const LARGEST_DATAGRAM: usize = TUNNEL_MTU as usize + 32 + 1;
/// First size of a QUIC packet, so that the above fits from the beginning.
pub const QUIC_MTU: u16 = 1350;
pub const RELAY_PROTOCOL: &[u8] = b"wyrmlink-relay/0";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Tcp,
    Udp,
}
/// A port of the host that guests may reach.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Opening {
    pub protocol: Protocol,
    pub port: u16,
}
/// Guests only ever talk to the host.
pub fn may_talk(from: u8, to: u8) -> bool {
    from != to && from < SEATS && to < SEATS && (from == HOST || to == HOST)
}
/// These addresses already lead somewhere else on this computer. Others may work.
#[derive(Debug)]
pub struct Taken(pub String);
impl fmt::Display for Taken {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Taken {}
/// 32 secret bytes. They never show up in logs.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Secret(pub [u8; 32]);
impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Secret(…)")
    }
}
impl TryFrom<String> for Secret {
    type Error = anyhow::Error;
    fn try_from(s: String) -> anyhow::Result<Self> {
        let mut b = [0; 32];
        // The text itself must not end up in the message.
        hex::decode_to_slice(s.trim(), &mut b)
            .map_err(|_| anyhow::anyhow!("64 Hexziffern erwartet"))?;
        Ok(Self(b))
    }
}
impl From<Secret> for String {
    fn from(s: Secret) -> String {
        hex::encode(s.0)
    }
}
#[test]
fn guests_cannot_reach_each_other() {
    assert!(may_talk(HOST, 1) && may_talk(7, HOST));
    assert!(!may_talk(1, 2) && !may_talk(0, 0) && !may_talk(0, SEATS) && !may_talk(255, 0));
}
#[test]
fn secrets_stay_out_of_messages() {
    let s = Secret([0xab; 32]);
    assert!(!format!("{s:?}").contains("ab"));
    let text = "zz".repeat(32);
    let e = Secret::try_from(text).unwrap_err().to_string();
    assert!(!e.contains("zz"));
    assert_eq!(Secret::try_from(String::from(s.clone())).unwrap(), s);
}
