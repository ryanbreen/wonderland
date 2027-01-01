//! The estimate of the round trip and the control of congestion (RFC 9002,
//! with CUBIC of RFC 9438, and the end of slow start of RFC 9406).
use std::time::{Duration, Instant};

/// The finest time that a timer here can have (RFC 9002 section 6.1.2).
pub(crate) const TICK: Duration = Duration::from_millis(1);

/// RFC 9002 section 5.
#[derive(Clone)]
pub(crate) struct Trip {
    pub(crate) latest: Duration,
    least: Duration,
    pub(crate) smooth: Duration,
    spread: Duration,
    pub(crate) first: Option<Instant>,
    /// By how many eighths of a trip a packet can come behind later ones, and when one last came
    /// behind them for longer than this side waited.
    slack: u32,
    overtaken: Option<Instant>,
}
impl Default for Trip {
    fn default() -> Self {
        // Section 6.2.2: before the first sample.
        const INITIAL: Duration = Duration::from_millis(333);
        Self {
            latest: Duration::ZERO,
            least: Duration::ZERO,
            smooth: INITIAL,
            spread: INITIAL / 2,
            first: None,
            slack: 1,
            overtaken: None,
        }
    }
}
impl Trip {
    /// Take a sample, and how long the other side says that it waited.
    pub(crate) fn sample(&mut self, latest: Duration, delay: Duration, now: Instant) {
        self.latest = latest;
        if self.first.is_none() {
            self.first = Some(now);
            (self.least, self.smooth, self.spread) = (latest, latest, latest / 2);
            return;
        }
        self.least = self.least.min(latest);
        let own = latest.checked_sub(delay).filter(|own| *own >= self.least);
        let own = own.unwrap_or(latest);
        self.spread = (3 * self.spread + self.smooth.abs_diff(own)) / 4;
        self.smooth = (7 * self.smooth + own) / 8;
    }
    /// How long a packet can stay without an answer (section 6.2.1).
    pub(crate) fn patience(&self) -> Duration {
        self.smooth + (4 * self.spread).max(TICK)
    }
    /// How long a packet can be late before it counts as lost (section 6.1.2).
    pub(crate) fn lateness(&self) -> Duration {
        (self.latest.max(self.smooth) * (8 + self.slack) / 8).max(TICK)
    }
    /// How many later packets have to arrive before one counts as lost (section 6.1.1). Once that
    /// was wrong, only the time counts, as with RFC 8985 for TCP.
    pub(crate) fn threshold(&self) -> u64 {
        match self.overtaken {
            None => 3,
            Some(_) => u64::MAX,
        }
    }
    /// A packet that counted as lost arrived. What takes another way, or waits for its turn on a
    /// radio link, needs more time.
    pub(crate) fn wait_longer(&mut self, sent: Instant, now: Instant) {
        // The first one may have been fast enough for the time alone.
        const MOST: u32 = 8;
        match self.overtaken {
            None => self.overtaken = Some(now),
            Some(then) if sent > then => {
                (self.overtaken, self.slack) = (Some(now), (2 * self.slack).min(MOST));
            }
            Some(_) => (),
        }
    }
}

/// RFC 9438 sections 4.1 and 4.6.
const SCALE: f64 = 0.4;
const SHRINK: f64 = 0.7;

/// What slow start knows of the trips: RFC 9406, whose section 4.3 has the numbers. Trips that get
/// longer say that a queue fills up, before it loses what would be more than a whole window.
#[derive(Clone)]
struct Start {
    /// When the present round began, which ends once something arrives that was sent since.
    since: Option<Instant>,
    /// The shortest trips of the round before and of this one, and how many this one had.
    last: Duration,
    least: Duration,
    count: u32,
    /// The trip that was long enough for more care, and how many rounds ago that was.
    long: Option<Duration>,
    rounds: u32,
}
impl Default for Start {
    fn default() -> Self {
        Self {
            since: None,
            last: Duration::MAX,
            least: Duration::MAX,
            count: 0,
            long: None,
            rounds: 0,
        }
    }
}
impl Start {
    /// How many trips of a round count, by how much less the window grows with care, and for how
    /// many rounds.
    const COUNT: u32 = 8;
    const CARE: f64 = 4.0;
    const ROUNDS: u32 = 5;
    /// Take the trip of a packet that was sent at this time. True means that slow start is over.
    fn look(&mut self, trip: Duration, sent: Instant, now: Instant) -> bool {
        if self.since.is_none_or(|since| sent >= since) {
            self.rounds += 1;
            if self.long.is_some() && self.rounds >= Self::ROUNDS {
                return true;
            }
            (self.since, self.last) = (Some(now), self.least);
            (self.least, self.count) = (Duration::MAX, 0);
        }
        self.least = self.least.min(trip);
        self.count += 1;
        if self.count < Self::COUNT {
            return false;
        }
        match self.long {
            Some(long) if self.least < long => self.long = None,
            None if self.last < Duration::MAX => {
                let more = (self.last / 8).clamp(4 * TICK, 16 * TICK);
                if self.least >= self.last + more {
                    (self.long, self.rounds) = (Some(self.least), 0);
                }
            }
            _ => (),
        }
        false
    }
}

/// How much may be on its way. Sizes are in bytes.
#[derive(Clone)]
pub(crate) struct Congestion {
    pub(crate) window: f64,
    threshold: f64,
    start: Start,
    /// The size of a full packet.
    pub(crate) packet: f64,
    /// When the window last shrank. Packets from before do not count again.
    since: Option<Instant>,
    /// The window before it shrank, and the seconds until CUBIC is there
    /// again.
    before: f64,
    way: f64,
    /// The time in which the window could grow since then, and when it last
    /// did.
    grown: Duration,
    last: Option<Instant>,
    /// What Reno's window would be (section 4.3), and the one that shrank.
    reno: f64,
    prior: f64,
    /// When and how fast the next packets can go out (RFC 9002 section 7.7).
    tokens: f64,
    filled: Option<Instant>,
    /// How often the window shrank, how many packets are lost since the last time, and what was
    /// true before it.
    pub(crate) cuts: u32,
    missing: usize,
    old: Option<Box<Congestion>>,
}
impl Congestion {
    pub(crate) fn new(packet: usize) -> Self {
        let packet = packet as f64;
        Self {
            // RFC 9002 section 7.2.
            window: (10.0 * packet).min((2.0 * packet).max(14720.0)),
            threshold: f64::INFINITY,
            start: Start::default(),
            packet,
            since: None,
            before: 0.0,
            way: 0.0,
            grown: Duration::ZERO,
            last: None,
            reno: 0.0,
            prior: 0.0,
            tokens: 0.0,
            filled: None,
            cuts: 0,
            missing: 0,
            old: None,
        }
    }
    fn slow_start(&self) -> bool {
        self.window < self.threshold
    }
    /// Take the trip of the last packet that arrived. Only the first slow start needs it, as each
    /// later one knows where to stop.
    pub(crate) fn look(&mut self, trip: Duration, sent: Instant, now: Instant) {
        if self.threshold.is_infinite() && self.start.look(trip, sent, now) {
            // RFC 9438 section 4.8.
            (self.threshold, self.before, self.reno) = (self.window, self.window, self.window);
            (self.way, self.grown, self.last) = (0.0, Duration::ZERO, Some(now));
            self.prior = self.window;
        }
    }
    /// Packets that were sent at this time and before arrived. `limited` tells
    /// that the window held this side back.
    pub(crate) fn arrived(
        &mut self,
        bytes: usize,
        sent: Instant,
        limited: bool,
        now: Instant,
        trip: &Trip,
    ) {
        let bytes = bytes as f64;
        if !limited || self.since.is_some_and(|since| sent <= since) {
            self.last = Some(now);
            return;
        }
        if self.slow_start() {
            self.window += match self.start.long {
                Some(_) if self.threshold.is_infinite() => bytes / Start::CARE,
                _ => bytes,
            };
            return;
        }
        let step = self.last.map_or(Duration::ZERO, |last| now - last);
        self.last = Some(now);
        self.grown += step.min(trip.smooth);
        let cubic = |at: f64| {
            let past = at - self.way;
            SCALE * past * past * past * self.packet + self.before
        };
        let time = self.grown.as_secs_f64();
        let goal = cubic(time + trip.smooth.as_secs_f64());
        let goal = goal.clamp(self.window, 1.5 * self.window);
        // Section 4.3: this slope gives Reno's average with CUBIC's shrinking.
        let slope = if self.reno < self.prior {
            3.0 * (1.0 - SHRINK) / (1.0 + SHRINK)
        } else {
            1.0
        };
        self.reno += slope * bytes * self.packet / self.window;
        self.window += (goal - self.window) * bytes / self.window;
        self.window = self.window.max(self.reno);
    }
    /// A packet that was sent at this time is lost. The first one of each round trip shrinks the
    /// window, and ends slow start. Nothing here can tell a packet that got lost on a bad line from
    /// one for which a full line had no room: one that many share has losses that come as
    /// evenly, its trips need not get longer, and whoever sends more gets more of it. So all losses
    /// count, as others on the line would have to make room otherwise.
    pub(crate) fn lost(&mut self, sent: Instant, now: Instant) {
        if self.since.is_some_and(|since| sent <= since) {
            self.missing += 1;
            return;
        }
        self.old = None;
        self.old = Some(Box::new(self.clone()));
        (self.cuts, self.missing) = (self.cuts + 1, 1);
        self.since = Some(now);
        // Section 4.7: leave room for others when the network got fuller.
        self.before = if self.window < self.before {
            self.window * (1.0 + SHRINK) / 2.0
        } else {
            self.window
        };
        self.prior = self.window;
        self.window = (self.window * SHRINK).max(2.0 * self.packet);
        self.threshold = self.window;
        self.reno = self.window;
        let segments = (self.before - self.window).max(0.0) / self.packet;
        self.way = (segments / SCALE).cbrt();
        self.grown = Duration::ZERO;
        self.last = Some(now);
    }
    /// A packet arrived that counted as lost, when the window had shrunk so many times. Once all
    /// of those for which it last shrank are there, nothing was lost, and the window is as it was
    /// (RFC 9438 section 4.9.2).
    pub(crate) fn found(&mut self, cut: u32) {
        if cut != self.cuts {
            return;
        }
        self.missing = self.missing.saturating_sub(1);
        if self.missing > 0 {
            return;
        }
        if let Some(old) = self.old.take() {
            *self = Self {
                window: self.window.max(old.window),
                packet: self.packet,
                tokens: self.tokens,
                filled: self.filled,
                cuts: self.cuts,
                ..*old
            };
        }
    }
    /// Nothing arrived for so long that the network must have changed (RFC
    /// 9002 section 7.6).
    pub(crate) fn collapsed(&mut self) {
        self.window = 2.0 * self.packet;
        self.reno = self.window;
        self.since = None;
    }
    /// The bytes that may go out in each second. That is more than the window
    /// for each round trip, so that pauses do not lower the rate.
    fn rate(&self, trip: &Trip) -> f64 {
        let factor = if self.slow_start() { 2.0 } else { 1.25 };
        factor * self.window / trip.smooth.as_secs_f64().max(1e-6)
    }
    /// Count what went out.
    pub(crate) fn spend(&mut self, bytes: usize) {
        self.tokens -= bytes as f64;
    }
    /// When the next packet can go out, or None for now.
    pub(crate) fn pause(&mut self, now: Instant, trip: &Trip) -> Option<Instant> {
        // The least number of packets in a burst, and the bytes of the time
        // that a sleep takes at least. More at once can be too much for the
        // socket of the other side. That one may answer a whole burst
        // with one packet. Where packets get lost, a window has several bursts,
        // so that the loss of one answer does not stop everything.
        const SLEEP: f64 = 0.001;
        let rate = self.rate(trip);
        let burst = match self.since {
            Some(_) => (self.window / 4.0).clamp(2.0 * self.packet, 10.0 * self.packet),
            None => 10.0 * self.packet,
        };
        let most = burst.max(rate * SLEEP);
        match self.filled {
            None => self.tokens = most,
            Some(then) => {
                let time = now.saturating_duration_since(then).as_secs_f64();
                self.tokens = (self.tokens + rate * time).min(most);
            }
        }
        self.filled = Some(now);
        if self.tokens > 0.0 {
            return None;
        }
        // Wait for some more than one packet, as each wait costs time too.
        let wait = ((most / 4.0).max(self.packet) - self.tokens) / rate;
        Some(now + Duration::from_secs_f64(wait.clamp(0.0001, 1.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn the_round_trip() {
        let (now, mut trip) = (Instant::now(), Trip::default());
        assert_eq!(trip.patience(), 999 * MS);
        trip.sample(100 * MS, 50 * MS, now);
        assert_eq!((trip.smooth, trip.spread), (100 * MS, 50 * MS));
        // A delay counts unless it goes below the least trip.
        trip.sample(140 * MS, 20 * MS, now);
        assert_eq!(trip.smooth, 700 * MS / 8 + 120 * MS / 8);
        assert_eq!(trip.spread, (150 * MS + 20 * MS) / 4);
        trip.sample(100 * MS, 20 * MS, now);
        assert_eq!(trip.lateness(), trip.smooth * 9 / 8);
    }

    /// The window grows back to where it was in the time of section 4.2.
    #[test]
    fn a_cubic_window() {
        let start = Instant::now();
        let mut trip = Trip::default();
        trip.sample(100 * MS, Duration::ZERO, start);
        let mut own = Congestion::new(1000);
        for _ in 0..1000 {
            own.arrived(1000, start, true, start, &trip);
        }
        let before = own.window;
        assert!(before > 1_000_000.0);
        let mut now = start + MS;
        own.lost(start, now);
        assert_eq!(own.window, before * SHRINK);
        // A second loss of the same time changes nothing.
        own.lost(start, now + MS);
        assert_eq!(own.window, before * SHRINK);
        let way = own.way;
        let mut time = 0.0;
        while own.window < before * 0.999 {
            now += 100 * MS;
            time += 0.1;
            for _ in 0..(own.window / 1000.0) as usize {
                own.arrived(1000, now, true, now, &trip);
            }
            assert!(time < 60.0);
        }
        assert!((time - way).abs() < way / 5.0, "{time} {way}");
        own.collapsed();
        assert_eq!(own.window, 2000.0);
    }

    /// The windows of many round trips on a line that carries so much in each, with its queue: what
    /// finds no room there is lost, and so is one packet in `every`.
    fn windows(room: f64, every: u32) -> Vec<f64> {
        let (mut now, mut own) = (Instant::now(), Congestion::new(1000));
        let mut trip = Trip::default();
        trip.sample(20 * MS, Duration::ZERO, now);
        let mut count = 0;
        let mut turn = || {
            let window = own.window;
            let sent = now + MS;
            now += 20 * MS;
            for at in 1..=(window / 1000.0) as u32 {
                count += 1;
                if f64::from(at) * 1000.0 > room || count % every == 0 {
                    own.lost(sent, now);
                } else {
                    own.arrived(1000, sent, true, now, &trip);
                }
            }
            window
        };
        (0..3000).map(|_| turn()).collect()
    }
    fn mean(windows: &[f64]) -> f64 {
        windows.iter().sum::<f64>() / windows.len() as f64
    }

    /// The first loss ends slow start, and on a full line whose queue is short the window stays
    /// near what has room there, although no trip gets longer.
    #[test]
    fn a_full_line_with_a_short_queue() {
        let room = 110_000.0;
        let windows = windows(room, u32::MAX);
        let full = windows.iter().position(|window| *window > room).unwrap();
        let later = &windows[full + 1..];
        // What goes out doubles until then, and shrinks at once.
        assert!(windows[full] <= 2.0 * room && later[0] <= 3.0 * SHRINK * room);
        let most = later[10..]
            .iter()
            .fold(0.0, |most: f64, own| most.max(*own));
        assert!(most < 1.05 * room, "{most}");
        let mean = mean(later);
        assert!((0.75 * room..0.95 * room).contains(&mean), "{mean}");
    }

    /// On a line whose queue has room for anything, slow start ends because the trips get longer.
    #[test]
    fn a_long_queue() {
        let (mut now, mut own) = (Instant::now(), Congestion::new(1000));
        let room = 100_000.0;
        for _ in 0..20 {
            let time = (50 * MS).mul_f64((own.window / room).max(1.0));
            let mut trip = Trip::default();
            trip.sample(time, Duration::ZERO, now);
            let sent = now + MS;
            now = sent + time;
            for _ in 0..(own.window / 1000.0) as u32 {
                own.look(time, sent, now);
                own.arrived(1000, sent, true, now, &trip);
            }
            if !own.slow_start() {
                break;
            }
        }
        assert!(
            !own.slow_start() && own.window < 6.0 * room,
            "{}",
            own.window
        );
    }

    /// Where losses have nothing to do with how much goes out, the window is that of every sender
    /// which follows RFC 9438 (section 5.2 has about 1.2 / sqrt(share) packets for short trips).
    #[test]
    fn a_window_with_losses() {
        for (every, least, most) in [(100, 9000.0, 18_000.0), (10, 2000.0, 6000.0)] {
            let found = mean(&windows(f64::INFINITY, every)[1000..]);
            assert!((least..most).contains(&found), "{found} {every}");
        }
    }

    /// A window that shrank for nothing is as before, but only once everything arrived.
    #[test]
    fn nothing_was_lost() {
        let start = Instant::now();
        let at = |ms: u32| start + ms * MS;
        let mut own = Congestion::new(1000);
        own.window = 100_000.0;
        own.lost(at(10), at(50));
        own.lost(at(20), at(51));
        let small = own.window;
        assert!(small < 100_000.0);
        own.found(own.cuts);
        assert_eq!(own.window, small);
        own.found(own.cuts - 1);
        assert_eq!(own.window, small, "that was for another time");
        own.found(own.cuts);
        assert_eq!(own.window, 100_000.0);
        assert!(own.slow_start());
    }
    #[test]
    fn packets_are_spread_out() {
        let start = Instant::now();
        let mut trip = Trip::default();
        trip.sample(100 * MS, Duration::ZERO, start);
        let mut own = Congestion::new(1200);
        own.window = 120_000.0;
        own.threshold = 0.0;
        let (mut now, mut sent) = (start, 0);
        while now < start + 1000 * MS {
            match own.pause(now, &trip) {
                Some(then) => {
                    assert!(then > now);
                    now = then;
                }
                None => {
                    own.spend(1200);
                    sent += 1200;
                }
            }
        }
        // 1.25 windows for each round trip, and the burst at the start.
        assert!((1_500_000..1_530_000).contains(&sent), "{sent}");
    }
}
