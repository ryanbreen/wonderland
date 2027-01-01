//! The estimate of the round trip and the control of congestion (RFC 9002,
//! with CUBIC of RFC 9438).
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
        (self.latest.max(self.smooth) * 9 / 8).max(TICK)
    }
    /// Whether packets wait on their way: the trips take clearly longer than the shortest one.
    fn queues(&self) -> bool {
        self.smooth > self.least * 5 / 4 + TICK
    }
}

/// RFC 9438 sections 4.1 and 4.6.
const SCALE: f64 = 0.4;
const SHRINK: f64 = 0.7;
/// Of how many packets the share of the lost ones is the average, and how large it can be before
/// it says that too much goes out. Radio loses one in ten now and then, and the average of that
/// stays below this.
const RECENT: f64 = 128.0;
const NOISE: f64 = 1.0 / 6.0;

/// How much may be on its way. Sizes are in bytes.
#[derive(Clone)]
pub(crate) struct Congestion {
    pub(crate) window: f64,
    threshold: f64,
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
    /// What Reno's window would be (section 4.3).
    reno: f64,
    /// The bytes that arrive in a second, as an average over the last round trips, and those of
    /// the present one with its start.
    rate: f64,
    round: (f64, Option<Instant>),
    /// The part of the last packets that got lost, between 0 and 1.
    share: f64,
    /// When and how fast the next packets can go out (RFC 9002 section 7.7).
    tokens: f64,
    filled: Option<Instant>,
}
impl Congestion {
    pub(crate) fn new(packet: usize) -> Self {
        let packet = packet as f64;
        Self {
            // RFC 9002 section 7.2.
            window: (10.0 * packet).min((2.0 * packet).max(14720.0)),
            threshold: f64::INFINITY,
            packet,
            since: None,
            before: 0.0,
            way: 0.0,
            grown: Duration::ZERO,
            last: None,
            reno: 0.0,
            rate: 0.0,
            round: (0.0, None),
            share: 0.0,
            tokens: 0.0,
            filled: None,
        }
    }
    fn slow_start(&self) -> bool {
        self.window < self.threshold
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
        self.measure(bytes, now, trip);
        self.share -= self.share / RECENT;
        if !limited || self.since.is_some_and(|since| sent <= since) {
            self.last = Some(now);
            return;
        }
        if self.slow_start() {
            self.window += bytes;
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
        let slope = if self.reno < self.before {
            3.0 * (1.0 - SHRINK) / (1.0 + SHRINK)
        } else {
            1.0
        };
        self.reno += slope * bytes * self.packet / self.window;
        self.window += (goal - self.window) * bytes / self.window;
        self.window = self.window.max(self.reno);
    }
    /// Find out how much arrives in a second.
    fn measure(&mut self, bytes: f64, now: Instant, trip: &Trip) {
        let start = *self.round.1.get_or_insert(now);
        let time = now - start;
        if time >= trip.smooth.max(TICK) {
            let rate = self.round.0 / time.as_secs_f64();
            // While the window grows, an average is behind it.
            self.rate = rate.max((7.0 * self.rate + rate) / 8.0);
            self.round = (0.0, Some(now));
        }
        self.round.0 += bytes;
    }
    /// A packet that was sent at this time is lost. A network whose queues are full takes much
    /// longer than its shortest time, and then the window shrinks as CUBIC has it. Where the
    /// trips stay short and few packets get lost, they got lost on their way, and to send less
    /// would lose the same share of them. So the window stays (the draft of BBR has the same
    /// thought). Where many get lost, a network without queues is full, and the window goes back
    /// to what the path did carry, which is the rule of TCP Westwood+.
    pub(crate) fn lost(&mut self, sent: Instant, now: Instant, trip: &Trip) {
        self.share += (1.0 - self.share) / RECENT;
        if self.since.is_some_and(|since| sent <= since) {
            return;
        }
        if self.share < NOISE && !trip.queues() {
            return;
        }
        self.since = Some(now);
        // Section 4.7: leave room for others when the network got fuller.
        self.before = if self.window < self.before {
            self.window * (1.0 + SHRINK) / 2.0
        } else {
            self.window
        };
        let carried = self.rate * trip.least.as_secs_f64();
        let least = (self.window * SHRINK).max(2.0 * self.packet);
        self.window = carried.min(self.window).max(least);
        self.threshold = self.window;
        self.reno = self.window;
        if self.window > least {
            // The place to grow back to is this one, and from here Reno's steps count.
            self.before = self.window;
        }
        let segments = (self.before - self.window).max(0.0) / self.packet;
        self.way = (segments / SCALE).cbrt();
        self.grown = Duration::ZERO;
        self.last = Some(now);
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
        // that a sleep takes at least. The other side may answer a whole burst
        // with one packet. Where packets get lost, a window has several bursts,
        // so that the loss of one answer does not stop everything.
        const SLEEP: f64 = 0.002;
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
        // A line whose queues are full.
        trip.sample(1000 * MS, Duration::ZERO, now);
        own.lost(start, now, &trip);
        assert_eq!(own.window, before * SHRINK);
        trip = Trip::default();
        trip.sample(100 * MS, Duration::ZERO, start);
        // A second loss of the same time changes nothing.
        own.lost(start, now + MS, &trip);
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

    /// A few losses on a path without queues change nothing, many take the window back to what
    /// arrived, and one where full queues make the trips long shrinks it as CUBIC does.
    #[test]
    fn a_loss_on_the_way() {
        for (trips, losses, part) in [(100, 20, 1.0), (100, 30, 0.9), (300, 1, SHRINK)] {
            let start = Instant::now();
            let mut trip = Trip::default();
            trip.sample(100 * MS, Duration::ZERO, start);
            for _ in 0..100 {
                trip.sample(trips * MS, Duration::ZERO, start);
            }
            let mut own = Congestion::new(1000);
            own.window = 100_000.0;
            own.threshold = 0.0;
            let mut now = start;
            for _ in 0..=10 {
                // Of each ten packets, nine arrive.
                own.arrived(90_000, now, false, now, &trip);
                now += trips * MS;
            }
            for _ in 0..losses {
                own.lost(now, now, &trip);
            }
            let found = own.window / 100_000.0;
            assert!((found - part).abs() < 0.01, "{found} {part}");
        }
    }

    /// With one packet in ten lost, and trips that stay short, the window grows as without
    /// losses. With one in three, it stops where the line is full.
    #[test]
    fn a_window_with_losses() {
        for (every, least, most) in [(10, 1_000_000.0, f64::INFINITY), (3, 2000.0, 100_000.0)] {
            let mut now = Instant::now();
            let mut trip = Trip::default();
            trip.sample(20 * MS, Duration::ZERO, now);
            let mut own = Congestion::new(1000);
            for _ in 0..20 {
                let sent = now;
                now += 20 * MS;
                for at in 0..(own.window.min(2_000_000.0) / 1000.0) as u32 {
                    if at % every == every - 1 {
                        own.lost(sent, now, &trip);
                    } else {
                        own.arrived(1000, sent, true, now, &trip);
                    }
                }
            }
            assert!(
                own.window >= least && own.window <= most,
                "{} {every}",
                own.window
            );
        }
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
