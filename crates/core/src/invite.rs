use crate::Secret;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use sha2::Sha256;

/// A link for one guest. The host sends it over a way of its own, such as a
/// chat. The server never learns the secret in it, only what `claim` gives.
#[derive(Clone, PartialEq, Eq)]
pub struct Invitation {
    /// `https://…`, or `http://127.0.0.1:…` for tests on one computer.
    pub server: String,
    pub secret: Secret,
}
/// Cleans up an address as people type it. None if it would be unencrypted.
pub fn server(typed: &str) -> Option<String> {
    let s = typed.trim().trim_end_matches('/');
    let s = if s.contains("://") {
        s.to_owned()
    } else {
        format!("https://{s}")
    };
    let name = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://").filter(|n| here(n)))?;
    let fine = |c: char| c.is_ascii_alphanumeric() || ".-:[]".contains(c);
    (!name.is_empty() && name.len() < 254 && name.chars().all(fine)).then_some(s)
}
fn here(name: &str) -> bool {
    name.strip_prefix("127.0.0.1:")
        .is_some_and(|p| p.parse::<u16>().is_ok())
}
impl Invitation {
    pub fn show(&self) -> String {
        let secret = URL_SAFE_NO_PAD.encode(self.secret.0);
        format!("{}/runde#{secret}", self.server)
    }
    pub fn read(link: &str) -> Option<Self> {
        // Chats like to break lines.
        let link: String = link.chars().filter(|c| !c.is_whitespace()).collect();
        let (page, secret) = link.split_once('#')?;
        let server = server(page.strip_suffix("/runde")?)?;
        let secret = URL_SAFE_NO_PAD.decode(secret).ok()?.try_into().ok()?;
        Some(Self {
            server,
            secret: Secret(secret),
        })
    }
    fn derive(&self, what: &str) -> Secret {
        let mut m = Hmac::<Sha256>::new_from_slice(&self.secret.0).expect("any length");
        m.update(what.as_bytes());
        Secret(m.finalize().into_bytes().into())
    }
    /// What the server gets to see. It leads back to nothing.
    pub fn claim(&self) -> Secret {
        self.derive("wyrmlink/0 claim")
    }
    /// The preshared key of WireGuard. Without the link nobody has it, so a
    /// server that exchanged the public keys would still hear nothing.
    pub fn shared(&self) -> Secret {
        self.derive("wyrmlink/0 preshared")
    }
    /// Shown to the guest and beside its request at the host. Whoever took the
    /// link on its way has another key and therefore another number. Long
    /// enough that nobody finds a fitting key while the host is waiting.
    pub fn check(&self, guest: &Secret) -> String {
        let mut m = Hmac::<Sha256>::new_from_slice(&self.secret.0).expect("any length");
        m.update(b"wyrmlink/0 check");
        m.update(&guest.0);
        let b = m.finalize().into_bytes();
        let n = u128::from_be_bytes(b[..16].try_into().expect("16 of 32"));
        let s = format!("{:016}", n % 10u128.pow(16));
        format!("{} {} {} {}", &s[..4], &s[4..8], &s[8..12], &s[12..])
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn links_survive_a_chat() {
        let i = Invitation {
            server: "https://link.example".into(),
            secret: Secret([0xfb; 32]),
        };
        let s = i.show();
        assert!(s.starts_with("https://link.example/runde#") && s.len() < 80);
        let broken = format!(" {}\n {} ", &s[..40], &s[40..]);
        assert!(Invitation::read(&broken).unwrap() == i);
        for bad in [
            "",
            "https://link.example/runde",
            "https://link.example/runde#abc",
            &s[..s.len() - 1],
            &s.replace("https", "http"),
            &s.replace("https://", "https://a@"),
            &s.replace("/runde", "/other"),
        ] {
            assert!(Invitation::read(bad).is_none(), "{bad}");
        }
    }
    #[test]
    fn the_server_learns_nothing_useful() {
        let i = |n| Invitation {
            server: "https://a".into(),
            secret: Secret([n; 32]),
        };
        let all = [i(1).claim(), i(1).shared(), i(1).secret, i(2).claim()];
        for (n, a) in all.iter().enumerate() {
            assert!(all[n + 1..].iter().all(|b| a != b));
        }
    }
    #[test]
    fn the_number_belongs_to_link_and_guest() {
        let i = |n| Invitation {
            server: "https://a".into(),
            secret: Secret([n; 32]),
        };
        let s = i(1).check(&Secret([7; 32]));
        assert_eq!(s.len(), 19);
        assert!(s.bytes().all(|b| b.is_ascii_digit() || b == b' '));
        assert_eq!(s, i(1).check(&Secret([7; 32])));
        assert_ne!(s, i(1).check(&Secret([8; 32])));
        assert_ne!(s, i(2).check(&Secret([7; 32])));
    }
    #[test]
    fn servers_are_typed_in_many_ways() {
        for s in ["link.example", " https://link.example/ "] {
            assert_eq!(server(s).as_deref(), Some("https://link.example"));
        }
        assert!(server("http://127.0.0.1:8080").is_some());
        for s in [
            "",
            "http://link.example",
            "http://127.0.0.1.evil:1",
            "a b",
            "x/y",
        ] {
            assert!(server(s).is_none(), "{s}");
        }
    }
}
