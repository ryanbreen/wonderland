//! The clock discipline (RFC 5905 sections 11.3 and 12): a loop that corrects
//! the phase and the frequency of the clock, once a second.
use crate::stamp::exp2;
use std::io;

/// The clock that is kept. Tests put a model in its place.
pub(super) trait Clock {
    /// Set the clock forward or back at once.
    fn step(&mut self, seconds: f64) -> io::Result<()>;
    /// Move the clock gradually, by at most half a millisecond a second. A
    /// new call replaces the rest of the one before, which had `passed`
    /// seconds.
    fn slew(&mut self, seconds: f64, passed: f64) -> io::Result<()>;
    /// Run the clock faster by this many seconds a second.
    fn rate(&mut self, rate: f64) -> io::Result<()>;
    /// Tell the kernel how good the clock is, and of a leap second today.
    fn tell(&mut self, error: f64, jitter: f64, leap: u8, tai: i32) -> io::Result<()>;
}

/// The numbers of the tinker line, and the options that change them.
pub(super) struct Limits {
    pub step_forward: f64,
    pub step_back: f64,
    pub stepout: f64,
    /// How long the first measurement of the frequency takes.
    pub training: f64,
    /// The most that a correction may be, or 0 for any.
    pub panic: f64,
    /// The interval beyond which wander weighs more than noise, as a power
    /// of two.
    pub allan: i8,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            step_forward: 0.128,
            step_back: 0.128,
            stepout: 900.0,
            training: 300.0,
            panic: 1000.0,
            allan: 11,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum State {
    /// Nothing is known, or the frequency alone.
    Unset,
    FrequencySet,
    /// The clock is set, and its frequency is being measured.
    Measuring,
    Synchronized,
    /// The servers suddenly give another time. Is it true?
    Spike,
}

#[derive(Debug, PartialEq)]
pub(super) enum Action {
    /// The update changed nothing yet.
    Wait,
    /// The correction is over the panic threshold.
    Panic,
    Step(f64),
    Slew,
}

pub(super) struct Loop {
    pub limits: Limits,
    pub state: State,
    /// What is left of the last offset, and that offset.
    residual: f64,
    pub offset: f64,
    /// Seconds a second, and how much that changes.
    pub frequency: f64,
    pub wander: f64,
    pub jitter: f64,
    /// The exponent of the time constant, which the poll interval follows,
    /// and the counter that makes it move slowly.
    pub constant: i8,
    count: i32,
    /// When the measurement began, with which offset, and by how much the
    /// clock was moved since.
    base: (f64, f64),
    moved: f64,
    updated: f64,
    /// Until this time the offset is worked off fast: after a start or a step
    /// it is an error of the clock and not of the measurement.
    settling: f64,
    /// How long servers have agreed on an offset over the step threshold.
    agreed: f64,
    /// -g: one correction of any size, before the clock is first set.
    pub gate: bool,
    /// -G: the first correction is a step.
    pub leap: bool,
    set: bool,
}

const PRECISION: f64 = 1e-6;
/// The loop's gain, and the most that a frequency or a slew can be.
const GAIN: f64 = 16.0;
const MOST: f64 = 500e-6;
/// The seconds in which a settling clock works off its offset, and how long
/// it may settle.
const FAST: f64 = 32.0;
const SETTLE: f64 = 300.0;
/// Of a long silence, what counts towards the stepout.
const INTERVAL: f64 = 256.0;

impl Loop {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            state: State::Unset,
            residual: 0.0,
            offset: 0.0,
            frequency: 0.0,
            wander: 0.0,
            jitter: PRECISION,
            constant: 6,
            count: 0,
            base: (0.0, 0.0),
            moved: 0.0,
            updated: 0.0,
            settling: 0.0,
            agreed: 0.0,
            gate: false,
            leap: false,
            set: false,
        }
    }
    /// The frequency is known from the drift file or the tinker line.
    pub fn know(&mut self, frequency: f64) {
        self.frequency = frequency.clamp(-MOST, MOST);
        self.state = State::FrequencySet;
    }
    pub fn learned(&self) -> bool {
        matches!(self.state, State::Synchronized | State::Spike)
    }

    fn enter(&mut self, state: State, now: f64, offset: f64) {
        self.state = state;
        self.base = (now, offset);
        self.moved = 0.0;
        self.settling = now + SETTLE;
        (self.residual, self.offset) = (offset, offset);
    }

    /// The servers say that the clock is `offset` seconds behind. The time
    /// constant stays between the exponents `least` and `most`.
    pub fn update(&mut self, offset: f64, now: f64, least: i8, most: i8) -> Action {
        if self.limits.panic > 0.0 && offset.abs() > self.limits.panic && (!self.gate || self.set) {
            return Action::Panic;
        }
        let passed = now - std::mem::replace(&mut self.updated, now);
        let threshold = if offset < 0.0 { self.limits.step_back } else { self.limits.step_forward };
        let far = threshold > 0.0 && offset.abs() > threshold;
        if far || self.leap && !self.set {
            // Only an offset within the threshold or the end of the wait ends
            // a spike. Each answer adds the time since the one before, so one
            // answer after a long silence does not end it.
            match self.state {
                State::Synchronized => {
                    self.state = State::Spike;
                    self.agreed = 0.0;
                    return Action::Wait;
                }
                State::Spike => {
                    self.agreed += passed.min(INTERVAL);
                    if self.agreed < self.limits.stepout {
                        return Action::Wait;
                    }
                }
                State::Measuring => {
                    if now - self.base.0 < self.limits.stepout {
                        return Action::Wait;
                    }
                    self.measure(offset, now);
                }
                State::Unset | State::FrequencySet => {}
            }
            let next = if self.state == State::Unset { State::Measuring } else { State::Synchronized };
            self.enter(next, now, 0.0);
            (self.count, self.constant) = (0, least);
            self.set = true;
            return Action::Step(offset);
        }
        self.set = true;
        // What is left of the last offset is what this one should be.
        let change = match self.state {
            State::Unset | State::FrequencySet => PRECISION,
            _ => (offset - self.residual).abs().max(PRECISION),
        };
        match self.state {
            State::Unset => self.enter(State::Measuring, now, offset),
            State::FrequencySet => self.enter(State::Synchronized, now, offset),
            State::Measuring => {
                (self.residual, self.offset) = (offset, offset);
                if now - self.base.0 >= self.limits.training {
                    self.measure(offset, now);
                    self.state = State::Synchronized;
                    self.settling = now + SETTLE;
                }
            }
            State::Synchronized | State::Spike => {
                self.state = State::Synchronized;
                self.follow(offset, passed);
                if offset.abs() < 4.0 * self.jitter {
                    self.settling = now;
                }
            }
        }
        self.jitter = average(self.jitter, change);
        self.adapt(least, most);
        Action::Slew
    }

    /// The offset would have grown by the frequency's error, less what the
    /// clock was moved.
    fn measure(&mut self, offset: f64, now: f64) {
        let change = (offset - self.base.1 + self.moved) / (now - self.base.0);
        self.turn(change);
    }
    fn turn(&mut self, change: f64) {
        self.frequency = (self.frequency + change).clamp(-MOST, MOST);
        self.wander = average(self.wander, change);
    }
    /// The frequency from the phase (PLL), and at long intervals from the
    /// change of the phase (FLL).
    fn follow(&mut self, offset: f64, passed: f64) {
        let interval = exp2(self.constant);
        let allan = exp2(self.limits.allan);
        let mut change = 0.0;
        if interval > allan / 2.0 {
            let gain = f64::from(18 - self.constant).max(4.0);
            change += (offset - self.residual) / (passed.max(allan) * gain);
        }
        change += offset * passed.min(interval) / (4.0 * GAIN * interval).powi(2);
        self.turn(change);
        (self.residual, self.offset) = (offset, offset);
    }
    /// Ask less often while the offsets are noise, and more often when they
    /// are not.
    fn adapt(&mut self, least: i8, most: i8) {
        let constant = i32::from(self.constant);
        if self.offset.abs() < 4.0 * self.jitter {
            self.count += constant.max(1);
            if self.count > 30 {
                self.count = 0;
                self.constant += 1;
            }
        } else {
            self.count -= 2 * constant.max(1);
            if self.count < -30 {
                self.count = 0;
                self.constant -= 1;
            }
        }
        self.constant = self.constant.clamp(least, most.max(least));
    }

    /// How far to move the clock in the next `passed` seconds, apart from its
    /// frequency.
    pub fn tick(&mut self, now: f64, passed: f64) -> f64 {
        let scale = match now < self.settling {
            true => FAST,
            false => GAIN * exp2(self.constant.min(self.limits.allan)),
        };
        let most = MOST * passed;
        let part = (self.residual * (passed / scale).min(1.0)).clamp(-most, most);
        self.residual -= part;
        self.moved += part;
        part
    }
}

/// A mean square that forgets a quarter with each value.
fn average(old: f64, new: f64) -> f64 {
    (old * old + (new * new - old * old) / 4.0).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clock that gains `skew` seconds a second, and a server with a little
    /// noise that is asked at the loop's interval.
    struct Model {
        control: Loop,
        error: f64,
        skew: f64,
        now: f64,
        noise: f64,
        seed: u32,
        steps: Vec<f64>,
    }
    impl Model {
        fn new(error: f64, skew: f64, noise: f64) -> Self {
            let control = Loop::new(Limits::default());
            Self { control, error, skew, now: 0.0, noise, seed: 1, steps: Vec::new() }
        }
        fn offset(&mut self) -> f64 {
            self.seed = self.seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let noise = f64::from(self.seed >> 16 & 0xff) / 127.5 - 1.0;
            -self.error + noise * self.noise
        }
        fn run(&mut self, seconds: f64) {
            let end = self.now + seconds;
            let mut next = self.now;
            while self.now < end {
                if self.now >= next {
                    let offset = self.offset();
                    if let Action::Step(by) = self.control.update(offset, self.now, 6, 10) {
                        self.error += by;
                        self.steps.push(by);
                    }
                    next = self.now + exp2(self.control.constant);
                }
                self.error += self.control.tick(self.now, 1.0) + self.control.frequency + self.skew;
                self.now += 1.0;
            }
        }
    }

    #[test]
    fn a_clock_without_a_drift_file_is_right_in_minutes() {
        // 50 ms off, 80 ppm fast, and servers that are right to 0.2 ms.
        let mut model = Model::new(0.05, 80e-6, 2e-4);
        model.run(400.0);
        assert!((model.control.frequency + 80e-6).abs() < 3e-6, "{}", model.control.frequency);
        assert!(model.error.abs() < 0.003, "{}", model.error);
        // Then the servers are asked less and less often, and the clock
        // stays right to a few milliseconds.
        let mut slowest = 0;
        for _ in 0..90 {
            model.run(1000.0);
            assert!(model.error.abs() < 0.003, "{} at {}", model.error, model.now);
            slowest = slowest.max(model.control.constant);
        }
        assert_eq!(slowest, 10);
        assert!((model.control.frequency + 80e-6).abs() < 0.2e-6, "{}", model.control.frequency);
        assert_eq!(model.steps, []);
    }

    #[test]
    fn a_known_frequency_is_kept_and_followed() {
        let mut model = Model::new(-0.02, -30e-6, 1e-4);
        model.control.know(30e-6);
        model.run(1000.0);
        assert!(model.error.abs() < 1e-3, "{}", model.error);
        assert!((model.control.frequency - 30e-6).abs() < 2e-6);
        // The room gets warmer.
        model.skew = -33e-6;
        for _ in 0..40 {
            model.run(1000.0);
            assert!(model.error.abs() < 0.005, "{} at {}", model.error, model.now);
        }
        assert!((model.control.frequency - 33e-6).abs() < 1e-6, "{}", model.control.frequency);
    }

    #[test]
    fn a_new_time_has_to_last() {
        let mut model = Model::new(0.0, 0.0, 0.0);
        model.run(400.0);
        assert_eq!(model.control.state, State::Synchronized);
        // One wrong answer changes nothing.
        assert_eq!(model.control.update(5.0, 400.0, 6, 10), Action::Wait);
        assert_eq!(model.control.state, State::Spike);
        assert_eq!(model.control.update(0.0, 464.0, 6, 10), Action::Slew);
        // The clock was set wrong, and all servers go on to say so.
        model.now = 500.0;
        model.error = -5.0;
        model.run(899.0);
        assert_eq!(model.steps, []);
        model.run(200.0);
        assert_eq!(model.steps, [5.0]);
        // One answer after a silence of hours does not end the wait.
        let mut quiet = Model::new(0.0, 0.0, 0.0);
        quiet.run(400.0);
        assert_eq!(quiet.control.update(5.0, 500.0, 6, 10), Action::Wait);
        assert_eq!(quiet.control.update(5.0, 9000.0, 6, 10), Action::Wait);
    }

    #[test]
    fn thresholds_and_the_gate() {
        let new = |limits| Loop::new(limits);
        assert_eq!(new(Limits::default()).update(3.5, 0.0, 6, 10), Action::Step(3.5));
        assert_eq!(new(Limits::default()).update(0.1, 0.0, 6, 10), Action::Slew);
        let slow = || Limits { step_forward: 600.0, step_back: 600.0, ..Limits::default() };
        assert_eq!(new(slow()).update(-3.5, 0.0, 6, 10), Action::Slew);
        assert_eq!(new(slow()).update(-601.0, 0.0, 6, 10), Action::Step(-601.0));
        let never = Limits { step_forward: 0.0, step_back: 0.0, ..Limits::default() };
        assert_eq!(new(never).update(900.0, 0.0, 6, 10), Action::Slew);
        let mut first = new(Limits::default());
        first.leap = true;
        assert_eq!(first.update(0.01, 0.0, 6, 10), Action::Step(0.01));
        assert_eq!(first.update(0.01, 64.0, 6, 10), Action::Slew);
        // -g is for one correction.
        let mut open = new(Limits::default());
        assert_eq!(open.update(2000.0, 0.0, 6, 10), Action::Panic);
        open.gate = true;
        assert_eq!(open.update(2000.0, 0.0, 6, 10), Action::Step(2000.0));
        assert_eq!(open.update(2000.0, 1.0, 6, 10), Action::Panic);
        let mut any = new(Limits { panic: 0.0, ..Limits::default() });
        assert_eq!(any.update(1e6, 0.0, 6, 10), Action::Step(1e6));
    }
}
