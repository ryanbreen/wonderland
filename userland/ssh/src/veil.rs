//! ObscureKeystrokeTiming: what is typed goes out at a steady beat, with messages between the keys
//! and after them that look the same, so that whoever sees the packets does not learn the rhythm.
use bu_cipher::random;
use std::time::{Duration, Instant};

/// The usual time between two messages, in milliseconds.
pub const USUAL: u32 = 20;
/// The most bytes that one key brings, or a few in a row. More come from a paste, and the size of
/// its message tells that anyway.
const KEYS: usize = 64;

pub struct Veil {
    interval: Option<Duration>,
    /// When the next message is due, while there are any.
    next: Option<Instant>,
    /// How long they go on.
    until: Instant,
    /// Whether a key went out in this beat.
    pub spoke: bool,
}
/// At most this many milliseconds.
fn some(most: u32) -> Duration {
    // Without a random number, the beat goes on all the same.
    let number = random().map_or(0, u32::from_ne_bytes);
    Duration::from_millis((number % (most + 1)).into())
}
impl Veil {
    /// Take the value of the keyword.
    pub fn new(word: &[u8]) -> Self {
        let number = match word {
            b"no" => None,
            word => Some(bu_ssh::config::shown(word).parse().unwrap_or(USUAL)),
        };
        Self {
            interval: number.map(|number| Duration::from_millis(number.into())),
            next: None,
            until: Instant::now(),
            spoke: false,
        }
    }
    /// When to read again what is typed, or nothing if that is at once.
    pub fn next(&self) -> Option<Instant> {
        self.next
    }
    /// The user typed this many bytes, and what they are for the far side is sent.
    pub fn typed(&mut self, now: Instant, size: usize) {
        if self.interval.is_none() || size > KEYS {
            return;
        }
        self.until = now + Duration::from_secs(1) + some(1500);
        if self.next.is_none() {
            self.beat(now);
        }
    }
    fn beat(&mut self, now: Instant) {
        self.next = self.interval.map(|interval| now + interval + some(10));
        self.spoke = false;
    }
    /// The time of `next` has come, and what was typed is read. The answer is whether a message
    /// has to stand for a key now.
    pub fn over(&mut self, now: Instant) -> bool {
        let silent = !self.spoke;
        if now >= self.until {
            self.next = None;
            return false;
        }
        self.beat(now);
        silent
    }
}

#[test]
fn a_beat_goes_on_for_a_while() {
    let start = Instant::now();
    let mut veil = Veil::new(b"yes");
    veil.typed(start, KEYS + 1);
    assert!(veil.next().is_none());
    veil.typed(start, 1);
    let (mut now, mut fakes) = (start, 0);
    while let Some(next) = veil.next() {
        let gap = next - now;
        assert!(gap >= Duration::from_millis(20) && gap <= Duration::from_millis(30));
        now = next;
        // A key takes the place of one of them, and does not move the next.
        veil.spoke = fakes == 5;
        let key = veil.spoke;
        assert!(!veil.over(now) || !key);
        fakes += 1;
    }
    assert!(now - start >= Duration::from_secs(1) && now - start <= Duration::from_millis(2530));
    assert!((34..=127).contains(&fakes));
    let mut veil = Veil::new(b"no");
    veil.typed(start, 1);
    assert!(veil.next().is_none());
}
