//! How long the other side of a connection may be silent.
use std::time::{Duration, Instant};

/// The interval and the count of ClientAlive and ServerAlive: when to ask a silent peer for an
/// answer, and when to give it up.
pub struct Pulse {
    interval: Duration,
    most: u32,
    since: Instant,
    asked: u32,
}
#[derive(Debug, PartialEq)]
pub enum Beat {
    Quiet,
    Ask,
    Gone,
}
impl Pulse {
    pub fn new(interval: u32, most: u32, now: Instant) -> Self {
        Self {
            interval: Duration::from_secs(interval.into()),
            most,
            since: now,
            asked: 0,
        }
    }
    pub fn heard(&mut self, now: Instant) {
        self.since = now;
        self.asked = 0;
    }
    /// How long nothing is due.
    pub fn left(&self, now: Instant) -> Option<Duration> {
        let due = self.since + self.interval;
        (!self.interval.is_zero()).then(|| due.saturating_duration_since(now))
    }
    /// How long a wait for the other side may be where it cannot be asked for an answer.
    pub fn patience(&self) -> Option<Duration> {
        let given = !self.interval.is_zero() && self.most > 0;
        given.then(|| self.interval * self.most.saturating_add(1))
    }
    pub fn beat(&mut self, now: Instant) -> Beat {
        if self.interval.is_zero() || now.duration_since(self.since) < self.interval {
            return Beat::Quiet;
        }
        if self.most > 0 && self.asked >= self.most {
            return Beat::Gone;
        }
        self.since = now;
        self.asked = self.asked.saturating_add(1);
        Beat::Ask
    }
}

// The original gives up a client that says nothing after 4 seconds with an
// interval of 2 and a count of 1, after 8 with 3, and never with 0.
#[test]
fn a_silent_client_is_asked_and_then_given_up() {
    let start = Instant::now();
    let gone = |most| {
        let mut pulse = Pulse::new(2, most, start);
        (1..60).find(|n| pulse.beat(start + Duration::from_secs(*n)) == Beat::Gone)
    };
    assert_eq!((gone(1), gone(3), gone(0)), (Some(4), Some(8), None));
    let mut pulse = Pulse::new(2, 1, start);
    let at = |seconds| start + Duration::from_secs(seconds);
    assert_eq!(pulse.beat(at(1)), Beat::Quiet);
    assert_eq!(pulse.beat(at(2)), Beat::Ask);
    pulse.heard(at(3));
    assert_eq!(pulse.beat(at(4)), Beat::Quiet);
    assert_eq!(pulse.beat(at(5)), Beat::Ask);
    assert_eq!(Pulse::new(0, 1, start).beat(at(900)), Beat::Quiet);
}
