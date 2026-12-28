//! What the round moves, second by second.
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};
use wyrmlink_tunnel::engine::Numbers;
use wyrmlink_tunnel::probe::Quality;

/// Five minutes.
const HISTORY: usize = 300;
const EVERY: Duration = Duration::from_secs(1);

/// Bytes in a second.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rate {
    pub down: f32,
    pub up: f32,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Flow {
    pub rate: Rate,
    pub received: u64,
    pub sent: u64,
    pub quality: Quality,
    pub handshake: Option<Duration>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sample {
    pub rate: Rate,
    /// Of the slowest partner: that is the one who notices.
    pub rtt: Option<Duration>,
}
#[derive(Clone, Debug, Default)]
pub struct Stats {
    /// One a second, the newest at the end.
    pub history: VecDeque<Sample>,
    /// `quality` stays empty here.
    pub total: Flow,
    pub peak: Rate,
    /// How long it has been measured.
    pub lasted: Duration,
    flows: BTreeMap<u8, Flow>,
    last: Option<Instant>,
}
fn rate(before: &Flow, received: u64, sent: u64, seconds: f32) -> Rate {
    Rate {
        down: received.saturating_sub(before.received) as f32 / seconds,
        up: sent.saturating_sub(before.sent) as f32 / seconds,
    }
}
impl Stats {
    pub fn flow(&self, seat: u8) -> Flow {
        self.flows.get(&seat).copied().unwrap_or_default()
    }
    pub(crate) fn follow(&mut self, n: &Numbers, now: Instant) {
        let Some(last) = self.last else {
            self.last = Some(now);
            return;
        };
        let took = now.saturating_duration_since(last);
        if took < EVERY {
            return;
        }
        self.last = Some(now);
        self.lasted += took;
        let seconds = took.as_secs_f32();
        self.flows = n
            .seats
            .iter()
            .map(|(seat, m)| {
                let before = self.flow(*seat);
                let flow = Flow {
                    rate: rate(&before, m.received_bytes, m.sent_bytes, seconds),
                    received: m.received_bytes,
                    sent: m.sent_bytes,
                    quality: m.quality,
                    handshake: m.handshake,
                };
                (*seat, flow)
            })
            .collect();
        let rate = rate(&self.total, n.received_bytes, n.sent_bytes, seconds);
        self.total.rate = rate;
        (self.total.received, self.total.sent) = (n.received_bytes, n.sent_bytes);
        self.peak.down = self.peak.down.max(rate.down);
        self.peak.up = self.peak.up.max(rate.up);
        let rtt = self.flows.values().filter_map(|f| f.quality.rtt).max();
        self.history.push_back(Sample { rate, rtt });
        if self.history.len() > HISTORY {
            self.history.pop_front();
        }
    }
}
#[test]
fn rates_follow_the_time_that_really_passed() {
    let (mut s, begin) = (Stats::default(), Instant::now());
    let mut n = Numbers::default();
    s.follow(&n, begin);
    n.received_bytes = 3000;
    n.sent_bytes = 500;
    s.follow(&n, begin + Duration::from_millis(500));
    assert!(s.history.is_empty());
    s.follow(&n, begin + Duration::from_secs(2));
    let rate = Rate {
        down: 1500.,
        up: 250.,
    };
    assert_eq!((s.total.rate, s.peak), (rate, rate));
    for i in 3..400 {
        s.follow(&n, begin + Duration::from_secs(i));
    }
    assert_eq!((s.total.rate, s.peak), (Rate::default(), rate));
    assert_eq!((s.history.len(), s.total.received), (HISTORY, 3000));
}
