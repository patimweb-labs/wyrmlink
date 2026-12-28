//! Measures the whole way to a partner, inside the encryption. Small packets
//! that only the two engines see: they never reach the adapter or a program.
use std::collections::VecDeque;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

/// Reserved for experiments, so nothing on the computers uses it.
const PROTOCOL: u8 = 253;
const LENGTH: usize = 28;
const EVERY: Duration = Duration::from_secs(1);
/// Without an answer after this long a probe counts as lost.
const LATE: Duration = Duration::from_secs(2);
const WINDOW: usize = 60;
/// A partner asks once a second. More is ignored.
const ANSWERS: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Ask = 1,
    Answer = 2,
}
fn packet(from: Ipv4Addr, to: Ipv4Addr, kind: Kind, number: u32) -> [u8; LENGTH] {
    let mut p = [0; LENGTH];
    p[0] = 0x45;
    p[3] = LENGTH as u8;
    p[8] = 1;
    p[9] = PROTOCOL;
    p[12..16].copy_from_slice(&from.octets());
    p[16..20].copy_from_slice(&to.octets());
    let sum: u32 = p[..20]
        .chunks(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]) as u32)
        .sum();
    let sum = !((sum & 0xffff) + (sum >> 16)) as u16;
    p[10..12].copy_from_slice(&sum.to_be_bytes());
    p[20] = kind as u8;
    p[24..].copy_from_slice(&number.to_be_bytes());
    p
}
/// None for everything that is not exactly such a packet between these two.
pub fn read(p: &[u8], from: Ipv4Addr, to: Ipv4Addr) -> Option<(Kind, u32)> {
    let p: &[u8; LENGTH] = p.try_into().ok()?;
    let kind = match p[20] {
        1 => Kind::Ask,
        2 => Kind::Answer,
        _ => return None,
    };
    let number = u32::from_be_bytes([p[24], p[25], p[26], p[27]]);
    (*p == packet(from, to, kind, number)).then_some((kind, number))
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Quality {
    pub rtt: Option<Duration>,
    /// How much the time varies, smoothed as in RFC 3550.
    pub jitter: Duration,
    /// Part of the last minute's probes that got no answer, 0 to 1.
    pub loss: f32,
}
struct Sent {
    number: u32,
    at: Instant,
    answered: bool,
}
#[derive(Default)]
pub struct Probe {
    sent: VecDeque<Sent>,
    next: u32,
    last: Option<Duration>,
    jitter: f64,
    answers: Option<(Instant, u32)>,
}
impl Probe {
    /// The next question, if it is time for one.
    pub fn ask(&mut self, from: Ipv4Addr, to: Ipv4Addr, now: Instant) -> Option<[u8; LENGTH]> {
        let due = |s: &Sent| now.saturating_duration_since(s.at) >= EVERY;
        if !self.sent.back().is_none_or(due) {
            return None;
        }
        let number = self.next;
        self.next = self.next.wrapping_add(1);
        self.sent.push_back(Sent {
            number,
            at: now,
            answered: false,
        });
        if self.sent.len() > WINDOW {
            self.sent.pop_front();
        }
        Some(packet(from, to, Kind::Ask, number))
    }
    pub fn answer(
        &mut self,
        from: Ipv4Addr,
        to: Ipv4Addr,
        number: u32,
        now: Instant,
    ) -> Option<[u8; LENGTH]> {
        let (since, count) = self.answers.get_or_insert((now, 0));
        if now.saturating_duration_since(*since) >= EVERY {
            (*since, *count) = (now, 0)
        }
        *count += 1;
        (*count <= ANSWERS).then(|| packet(from, to, Kind::Answer, number))
    }
    pub fn answered(&mut self, number: u32, now: Instant) {
        let mut open = self.sent.iter_mut();
        let Some(s) = open.find(|s| s.number == number && !s.answered) else {
            return;
        };
        s.answered = true;
        let took = now.saturating_duration_since(s.at);
        if let Some(last) = self.last.replace(took) {
            let d = (took.as_secs_f64() - last.as_secs_f64()).abs();
            self.jitter += (d - self.jitter) / 16.
        }
    }
    pub fn quality(&self, now: Instant) -> Quality {
        let done = |s: &&Sent| s.answered || now.saturating_duration_since(s.at) >= LATE;
        let done: Vec<_> = self.sent.iter().filter(done).collect();
        let lost = done.iter().filter(|s| !s.answered).count();
        // An old value would look like a good connection.
        let fresh = done.iter().rev().take(5).any(|s| s.answered);
        Quality {
            rtt: self.last.filter(|_| fresh),
            jitter: Duration::from_secs_f64(self.jitter),
            loss: lost as f32 / done.len().max(1) as f32,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    const A: Ipv4Addr = Ipv4Addr::new(10, 77, 0, 1);
    const B: Ipv4Addr = Ipv4Addr::new(10, 77, 0, 2);
    #[test]
    fn only_exact_probes_count() {
        let p = packet(A, B, Kind::Ask, 70000);
        assert_eq!(read(&p, A, B), Some((Kind::Ask, 70000)));
        assert_eq!(read(&p, B, A), None);
        assert_eq!(read(&p[..27], A, B), None);
        for i in 0..24 {
            let mut p = p;
            p[i] ^= 0x40;
            assert_eq!(read(&p, A, B), None, "{i}");
        }
        assert!(etherparse::Ipv4HeaderSlice::from_slice(&p).is_ok());
    }
    #[test]
    fn time_and_loss_are_right() {
        let (mut p, begin) = (Probe::default(), Instant::now());
        let ms = Duration::from_millis;
        for i in 0..10u32 {
            let now = begin + ms(1000 * i as u64);
            assert!(p.ask(A, B, now).is_some() && p.ask(A, B, now + ms(900)).is_none());
            if i % 5 != 4 {
                p.answered(i, now + ms(20 + 2 * (i % 2) as u64));
                // Twice or never asked changes nothing.
                p.answered(i, now + ms(500));
                p.answered(99, now);
            }
        }
        let q = p.quality(begin + ms(12_000));
        assert!(
            (q.loss - 0.2).abs() < 1e-6 && q.rtt == Some(ms(20)),
            "{q:?}"
        );
        assert!(q.jitter > ms(0) && q.jitter < ms(2));
        for i in 0..6 {
            p.ask(A, B, begin + ms(20_000 + 1000 * i));
        }
        assert_eq!(p.quality(begin + ms(30_000)).rtt, None);
    }
    #[test]
    fn answers_are_limited() {
        let (mut p, now) = (Probe::default(), Instant::now());
        let n = (0..100).filter(|n| p.answer(A, B, *n, now).is_some());
        assert_eq!(n.count(), ANSWERS as usize);
        assert!(p.answer(A, B, 1, now + EVERY).is_some());
    }
}
