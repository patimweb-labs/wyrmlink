//! Games with the ports their servers use, and ports as people type them.
use super::Opening;
use wyrmlink_core::round::sound_openings;
use wyrmlink_core::Protocol;

/// The usual ports. They can be changed before the round starts.
pub const ALL: &[(&str, &str)] = &[
    ("Factorio", "UDP 34197"),
    ("Minecraft Java", "TCP 25565"),
    ("Palworld", "UDP 8211"),
    ("Terraria", "TCP 7777"),
    ("Valheim", "UDP 2456, UDP 2457"),
];
pub fn read(s: &str) -> Option<Vec<Opening>> {
    let one = |p: &str| {
        let p = p.trim().to_lowercase();
        let (protocol, port) = match (p.strip_prefix("tcp"), p.strip_prefix("udp")) {
            (Some(n), _) => (Protocol::Tcp, n),
            (_, Some(n)) => (Protocol::Udp, n),
            _ => return None,
        };
        let port = port.trim().parse().ok()?;
        Some(Opening { protocol, port })
    };
    let all: Option<Vec<_>> = s.split([',', ';']).map(one).collect();
    all.filter(|o| sound_openings(o))
}
pub fn show(open: &[Opening]) -> String {
    let one = |o: &Opening| match o.protocol {
        Protocol::Tcp => format!("TCP {}", o.port),
        Protocol::Udp => format!("UDP {}", o.port),
    };
    open.iter().map(one).collect::<Vec<_>>().join(", ")
}
#[test]
fn ports_are_typed_in_many_ways() {
    for (_, ports) in ALL {
        assert_eq!(show(&read(ports).unwrap()), *ports);
    }
    assert_eq!(show(&read("tcp25565;UDP  1 ").unwrap()), "TCP 25565, UDP 1");
    for bad in [
        "",
        "25565",
        "TCP",
        "TCP 0",
        "TCP 70000",
        "TCP 1,",
        "TCP 1, tcp 1",
        "TCP 1-9",
    ] {
        assert!(read(bad).is_none(), "{bad}");
    }
}
