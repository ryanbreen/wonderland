//! When a connection of HTTP/2 or HTTP/3 ends that has had as many requests as it may have.
use std::time::{Duration, Instant};

/// How long no request is open before the connection of a busy client ends, and how long the end
/// waits for that.
const QUIET: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(60);

/// What a connection had so far. A client that asks for many things at once can have more requests
/// for the connection than it sent. A browser loses those once it hears that the connection ends,
/// instead of sending them elsewhere. So with such a client, the end waits for a quiet moment.
#[derive(Default)]
pub struct Parting {
    /// Whether the client ever had several requests open at once.
    has_many: bool,
    /// When the connection ends at the latest, once it had as many as it may have.
    latest: Option<Instant>,
    /// When it ends if no other comes.
    quiet: Option<Instant>,
}

impl Parting {
    /// Another request came, and so many are open now.
    pub fn come(&mut self, open: usize) {
        self.has_many |= open > 1;
        self.quiet = None;
    }
    /// Whether the connection ends now, as it had as many requests as it may have.
    pub fn is_last(&mut self, now: Instant) -> bool {
        let wait = if self.has_many {
            LONGEST
        } else {
            Duration::ZERO
        };
        *self.latest.get_or_insert(now + wait) <= now
    }
    /// A request is over, and so many are still open.
    pub fn go(&mut self, open: usize, now: Instant) {
        if open == 0 && self.latest.is_some() {
            self.quiet = Some(now + QUIET);
        }
    }
    /// When the connection ends, as far as that is known.
    pub fn wake(&self) -> Option<Instant> {
        self.latest.into_iter().chain(self.quiet).min()
    }
}

#[test]
fn the_end_waits_for_a_busy_client() {
    let now = Instant::now();
    let mut parting = Parting::default();
    parting.come(1);
    parting.go(0, now);
    assert_eq!(parting.wake(), None, "there may be more");
    assert!(parting.is_last(now));
    let mut parting = Parting::default();
    parting.come(2);
    parting.come(1);
    assert!(!parting.is_last(now));
    parting.go(1, now);
    assert_eq!(parting.wake(), Some(now + LONGEST));
    parting.go(0, now);
    assert_eq!(parting.wake(), Some(now + QUIET));
    parting.come(1);
    assert_eq!(parting.wake(), Some(now + LONGEST), "another one came");
    assert!(!parting.is_last(now + QUIET) && parting.is_last(now + LONGEST));
}
