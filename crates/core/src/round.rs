use crate::{Opening, SEATS, Secret};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;
use std::time::Duration;

/// Longest message between app and server.
pub const LARGEST: usize = 16 << 10;
/// Both sides say something at least this often.
pub const ALIVE: Duration = Duration::from_secs(8);
/// After this long without the server, a device ends the round for itself, and
/// the server gives up a device it does not hear any more.
pub const LEASE: Duration = Duration::from_secs(30);
pub const HOURS: std::ops::RangeInclusive<u8> = 1..=12;
pub const OPENINGS: usize = 8;
/// The name in the certificate of the relay. Devices get the certificate
/// itself from the server, so nobody has to sign it.
pub const RELAY: &str = "relay.wyrmlink";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Info {
    /// As the host calls itself. Nobody has checked that.
    pub host: String,
    pub game: String,
    pub open: Vec<Opening>,
    /// Until the round ends.
    pub seconds: u64,
}
/// Everything a device needs to take its place.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub seat: u8,
    /// Address of the seat 0, the others follow.
    pub first: Ipv4Addr,
    pub host_key: Secret,
    /// Empty: the same name as the server itself.
    pub relay_name: String,
    pub relay_port: u16,
    /// Certificate of the relay, in hexadecimal digits.
    pub certificate: String,
    pub ticket: Secret,
    /// To come back after the connection was lost.
    pub pass: Secret,
}
impl Place {
    pub fn address(&self, seat: u8) -> Ipv4Addr {
        (u32::from(self.first).wrapping_add(seat as u32)).into()
    }
    /// The server could send anything.
    pub fn sound(&self) -> bool {
        let last = self.first.octets()[3];
        self.seat < SEATS && self.first.is_private() && (1..=254 - SEATS).contains(&last)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seated {
    pub seat: u8,
    pub name: String,
    /// Public.
    pub key: Secret,
    /// Of the invitation that was used.
    pub number: u32,
    pub approved: bool,
    pub here: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
// Braces, because serde lets extra fields pass for variants without.
pub enum ToServer {
    /// Negotiated on upgrade so older servers still accept the original Invite.
    Manage {
        action: LinkAction,
    },
    Open {
        /// The word that lets somebody host on this server.
        access: String,
        name: String,
        game: String,
        open: Vec<Opening>,
        hours: u8,
        key: Secret,
    },
    /// Reads what an invitation is about, without using it up.
    Look {
        claim: Secret,
    },
    Claim {
        claim: Secret,
        name: String,
        key: Secret,
    },
    Resume {
        pass: Secret,
    },
    /// From here on only from devices that have a seat. The first three only
    /// from the host.
    Invite {
        claim: Secret,
        number: u32,
    },
    Approve {
        seat: u8,
        key: Secret,
    },
    Remove {
        seat: u8,
    },
    Alive {},
    Leave {},
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ToDevice {
    /// Host only. Outstanding numbers and milliseconds left, never the secret.
    Links {
        open: Vec<(u32, u64)>,
    },
    /// For whoever has just looked, and for a guest who waits.
    About {
        info: Info,
    },
    Seat {
        place: Place,
        info: Info,
    },
    /// For the host, whole with every change.
    Table {
        guests: Vec<Seated>,
    },
    Alive {},
    Closed {
        reason: String,
    },
}
/// Shown to other people, so it has to be short and plain.
pub fn plain(s: &str) -> Option<String> {
    let s = s.trim();
    let odd = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
    };
    ((1..=32).contains(&s.chars().count()) && !s.chars().any(odd)).then(|| s.to_owned())
}
pub fn sound_openings(open: &[Opening]) -> bool {
    (1..=OPENINGS).contains(&open.len())
        && open.iter().all(|o| o.port != 0)
        && open.iter().enumerate().all(|(n, o)| !open[..n].contains(o))
}
#[test]
fn only_exact_messages_count() {
    let ok = |s: &str| serde_json::from_str::<ToServer>(s).is_ok();
    assert!(ok(r#"{"type":"alive"}"#));
    for s in [
        r#"{"type":"alive","seat":1}"#,
        r#"{"type":"remove","seat":300}"#,
        r#"{"type":"remove"}"#,
        r#"{"type":"look","claim":"ab"}"#,
        "[]",
        "",
    ] {
        assert!(!ok(s), "{s}");
    }
}
#[test]
fn names_are_plain() {
    assert_eq!(plain("  Jörg "), Some("Jörg".into()));
    let long = "x".repeat(33);
    for bad in ["", "  ", "a\nb", "a\u{202e}b", &long] {
        assert_eq!(plain(bad), None, "{bad:?}");
    }
}
#[test]
fn ports_are_few_and_different() {
    use crate::Protocol::*;
    let o = |protocol, port| Opening { protocol, port };
    assert!(sound_openings(&[o(Tcp, 1), o(Udp, 1)]));
    assert!(!sound_openings(&[]) && !sound_openings(&[o(Tcp, 0)]));
    assert!(!sound_openings(&[o(Tcp, 1), o(Tcp, 1)]));
    assert!(!sound_openings(
        &(1..=9).map(|n| o(Tcp, n)).collect::<Vec<_>>()
    ));
}

pub const MAX_LINKS: usize = 16;
pub const LINK_HEADER: &str = "x-wyrmlink-invitations";
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum LinkAction {
    Create { claim: Secret, number: u32 },
    RevokeAll {},
    List {},
}
