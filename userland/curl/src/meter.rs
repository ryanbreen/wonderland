//! How far a transfer is: the table of numbers, the bar of -#, and one line
//! for all the transfers of -Z.
use super::console;
use std::{
    cell::RefCell,
    io,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// The bytes of one direction, and how many there will be.
#[derive(Clone, Copy, Default)]
struct Flow {
    now: u64,
    total: Option<u64>,
}
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Look {
    Table,
    Bar,
}

struct State {
    look: Look,
    start: Instant,
    down: Flow,
    up: Flow,
    /// The bytes of each second so far, for the speed of the last five.
    marks: Vec<(Duration, u64)>,
    /// The bytes that the bar shows.
    shown: u64,
    /// How often the ship of an unknown size has moved.
    moves: usize,
    /// The last row of the table.
    row: Option<String>,
    ended: bool,
}
/// Prints about once a second until the end of the transfer, and a bar ten times.
pub(crate) struct Meter {
    state: Arc<(Mutex<State>, Condvar)>,
    clock: Option<JoinHandle<()>>,
}

const HEAD: &[u8] =
    b"  % Total    % Received % Xferd  Average Speed   Time    Time     Time  Current\n\
      \x20                                Dload  Upload   Total   Spent    Left  Speed\n";

fn lock(state: &(Mutex<State>, Condvar)) -> MutexGuard<'_, State> {
    state.0.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Meter {
    /// `titled` puts the titles of the table above it.
    pub(crate) fn start(look: Look, titled: bool) -> Self {
        let mut state = State {
            look,
            start: Instant::now(),
            down: Flow::default(),
            up: Flow::default(),
            marks: vec![Default::default()],
            shown: 0,
            moves: 0,
            row: None,
            ended: false,
        };
        if look == Look::Table {
            if titled {
                console::say(HEAD);
            }
            state.print();
        }
        let state = Arc::new((Mutex::new(state), Condvar::new()));
        let own = state.clone();
        let clock = std::thread::Builder::new().spawn(move || {
            let mut state = lock(&own);
            let each = Duration::from_millis(if look == Look::Bar { 100 } else { 1000 });
            let mut next = state.start + each;
            while !state.ended {
                let left = next.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    state.tick();
                    state.print();
                    state.sail();
                    next += each;
                    continue;
                }
                let woken = own.1.wait_timeout(state, left);
                state = woken.unwrap_or_else(PoisonError::into_inner).0;
            }
        });
        Self {
            state,
            clock: clock.ok(),
        }
    }
    pub(crate) fn expect(&self, down: Option<u64>) {
        let mut state = lock(&self.state);
        if state.look == Look::Bar {
            state.print();
        }
        state.down.total = down;
    }
    pub(crate) fn upload(&self, total: Option<u64>) {
        let mut state = lock(&self.state);
        state.up = Flow { now: 0, total };
    }
    pub(crate) fn got(&self, bytes: usize) {
        lock(&self.state).down.now += bytes as u64;
    }
    pub(crate) fn sent(&self, bytes: usize) {
        lock(&self.state).up.now += bytes as u64;
    }
    /// Print the end of one request, before the next one starts at zero.
    pub(crate) fn turn(&self) {
        let mut state = lock(&self.state);
        state.print();
        if state.look == Look::Table {
            console::say(b"\n");
        }
        state.down = Flow::default();
        state.up = Flow::default();
        state.marks.clear();
    }
    /// Print the end. A transfer that never connected has none. The result
    /// tells whether the line of a bar is still to end, which comes after an
    /// error.
    pub(crate) fn end(mut self, reached: bool) -> bool {
        if reached {
            self.last();
        }
        self.stop();
        let look = lock(&self.state).look;
        look == Look::Bar
    }
    /// Print the last row, once.
    fn last(&self) {
        let mut state = lock(&self.state);
        if std::mem::replace(&mut state.ended, true) {
            return;
        }
        // A tick may have said it all.
        let row = state.table(state.start.elapsed());
        if state.marks.len() < 2 || state.row != Some(row) {
            state.print();
        }
        if state.look == Look::Table {
            console::say(b"\n");
        }
    }
    fn stop(&mut self) {
        lock(&self.state).ended = true;
        self.state.1.notify_all();
        if let Some(clock) = self.clock.take() {
            let _ = clock.join();
        }
    }
}
impl Drop for Meter {
    fn drop(&mut self) {
        self.stop();
    }
}

impl State {
    fn bytes(&self) -> u64 {
        self.down.now + self.up.now
    }
    fn tick(&mut self) {
        let mark = (self.start.elapsed(), self.bytes());
        self.marks.push(mark);
        if self.marks.len() > 6 {
            self.marks.remove(0);
        }
    }
    /// The hundredths of the whole that are done, if it has a size.
    fn share(&self) -> Option<f64> {
        let expected = |flow: &Flow| flow.total.unwrap_or(flow.now);
        let total = expected(&self.down) + expected(&self.up);
        let known = self.down.total.is_some_and(|n| n > 0) || self.up.total.is_some_and(|n| n > 0);
        known.then(|| 100.0 * self.bytes().min(total) as f64 / total as f64)
    }
    fn print(&mut self) {
        let elapsed = self.start.elapsed();
        let line = match self.look {
            Look::Table => self.table(elapsed),
            Look::Bar => match self.share() {
                // Only news changes the bar.
                Some(share) if self.bytes() != self.shown => bar(share, console::columns()),
                _ => return,
            },
        };
        self.shown = self.bytes();
        console::say(line.as_bytes());
        self.row = Some(line);
    }
    /// Without a size there is a ship that moves while data comes.
    fn sail(&mut self) {
        if self.look == Look::Bar && self.bytes() != self.shown && self.share().is_none() {
            console::say(ship(self.moves, console::columns()).as_bytes());
            self.moves += 1;
            self.shown = self.bytes();
        }
    }
    fn table(&self, elapsed: Duration) -> String {
        let seconds = elapsed.as_secs_f64().max(1e-6);
        let speed = |bytes: u64| (bytes as f64 / seconds) as u64;
        let (down, up) = (speed(self.down.now), speed(self.up.now));
        let share = |flow: &Flow| match flow.total {
            // A mail can need more bytes than its file has.
            Some(total) if total > 0 => flow.now.saturating_mul(100) / total,
            _ => 0,
        };
        let expected = |flow: &Flow| flow.total.filter(|n| *n > 0).unwrap_or(flow.now);
        let total = expected(&self.down) + expected(&self.up);
        let whole = if total > 0 {
            self.bytes().saturating_mul(100) / total
        } else {
            0
        };
        // How long each direction takes in all, as far as its speed tells.
        let need = |flow: &Flow, speed: u64| match flow.total {
            Some(total) if speed > 0 => total / speed,
            _ => 0,
        };
        let all = need(&self.down, down).max(need(&self.up, up));
        let spent = elapsed.as_secs();
        let left = all.saturating_sub(spent);
        // The speed of the last five seconds, or of all of them after a
        // redirect.
        let current = self.marks.first().map_or(down + up, |(since, before)| {
            let recent = elapsed.saturating_sub(*since).as_secs_f64().max(0.001);
            (self.bytes().saturating_sub(*before) as f64 / recent) as u64
        });
        format!(
            "\r{whole:3} {}  {:3} {}  {:3} {}  {}  {} {} {} {} {}",
            short(total),
            share(&self.down),
            short(self.down.now),
            share(&self.up),
            short(self.up.now),
            short(down),
            short(up),
            clock(all),
            clock(spent),
            clock(left),
            short(current),
        )
    }
}

fn bar(share: f64, columns: usize) -> String {
    let width = columns.saturating_sub(7).clamp(1, 400);
    let filled = (width as f64 * share / 100.0) as usize;
    format!("\r{:<width$} {share:5.1}%", "#".repeat(filled))
}

/// The ship of curl(1) -# after so many moves. It goes back and forth, and over it fly four
/// hash signs, each a step ahead of the one before. Their waves are measured from the
/// original, at 30, 80, and 130 columns.
fn ship(moves: usize, columns: usize) -> String {
    const SHIP: &[u8] = b"-=O=-";
    let width = columns.clamp(20, 400);
    let mut row = vec![b' '; width - 1];
    let last = row.len() - SHIP.len();
    let at = moves % (2 * last);
    let at = at.min(2 * last - at);
    row[at..at + SHIP.len()].copy_from_slice(SHIP);
    for hash in 0..4 {
        let turn = (moves * 2 + hash * 5 + 1) as f64 / 100.0 * std::f64::consts::PI;
        row[((1.0 - turn.cos()) / 2.0 * (width - 2) as f64) as usize] = b'#';
    }
    format!("\r{}", String::from_utf8_lossy(&row))
}

/// A number of bytes in five columns.
fn short(bytes: u64) -> String {
    const K: u64 = 1024;
    let tenth = |unit: u64| (bytes / unit, bytes % unit / (unit / 10));
    match bytes {
        0..100_000 => format!("{bytes:5}"),
        n if n < 10_000 * K => format!("{:4}k", n / K),
        n if n < 100 * K * K => {
            let (whole, part) = tenth(K * K);
            format!("{whole:2}.{}M", part.min(9))
        }
        n if n < 10_000 * K * K => format!("{:4}M", n / K / K),
        n if n < 100 * K * K * K => {
            let (whole, part) = tenth(K * K * K);
            format!("{whole:2}.{}G", part.min(9))
        }
        n if n < 10_000 * K * K * K => format!("{:4}G", n / K / K / K),
        n if n < 10_000 * K * K * K * K => format!("{:4}T", n / K / K / K / K),
        n => format!("{:4}P", n / K / K / K / K / K),
    }
}
/// Seconds in eight columns.
fn clock(seconds: u64) -> String {
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    match hours {
        _ if seconds == 0 => "--:--:--".into(),
        0..100 => format!("{hours:2}:{minutes:02}:{:02}", seconds % 60),
        _ if hours / 24 < 1000 => format!("{:3}d {:02}h", hours / 24, hours % 24),
        _ => format!("{:7}d", hours / 24),
    }
}

/// The transfers of -Z, all in one line.
#[derive(Clone, Default)]
pub(crate) struct Crowd {
    pub(crate) down: u64,
    pub(crate) up: u64,
    /// The sizes that are known, of the transfers that have one.
    pub(crate) down_total: u64,
    pub(crate) up_total: u64,
    /// Whether the size of each transfer is known.
    pub(crate) unsized_down: bool,
    pub(crate) started: u64,
    pub(crate) running: u64,
}
impl Crowd {
    pub(crate) const HEAD: &'static [u8] =
        b"DL% UL%  Dled  Uled  Xfers  Live Total     Current  Left    Speed\n";
    pub(crate) fn line(&self, elapsed: Duration, speed: u64) -> String {
        let share = |now: u64, total: u64, known: bool| {
            if known && total > 0 {
                format!("{:3}", now.min(total) * 100 / total)
            } else {
                "-- ".into()
            }
        };
        let known = !self.unsized_down && self.down_total > 0;
        let total = if known && speed > 0 {
            self.down_total / speed
        } else {
            0
        };
        let spent = elapsed.as_secs();
        format!(
            "\r{} {} {} {} {:5} {:5}  {} {} {} {}     ",
            share(self.down, self.down_total, known),
            share(self.up, self.up_total, self.up_total > 0),
            short(self.down),
            short(self.up),
            self.started,
            self.running,
            clock(total),
            clock(spent),
            clock(total.saturating_sub(spent)),
            short(speed),
        )
    }
}

/// The line of -Z, printed once a second until the end.
pub(crate) struct Board {
    state: Arc<(Mutex<Sum>, Condvar)>,
    clock: Option<JoinHandle<()>>,
    shown: bool,
}
struct Sum {
    crowd: Crowd,
    start: Instant,
    ended: bool,
}
impl Sum {
    fn print(&self) {
        let elapsed = self.start.elapsed();
        let bytes = self.crowd.down + self.crowd.up;
        let speed = (bytes as f64 / elapsed.as_secs_f64().max(0.001)) as u64;
        console::say(self.crowd.line(elapsed, speed).as_bytes());
        if !self.ended {
            console::say(b" ");
        }
    }
}
impl Board {
    pub(crate) fn start(count: u64, shown: bool) -> Self {
        let sum = Sum {
            crowd: Crowd {
                started: count,
                running: count,
                ..Crowd::default()
            },
            start: Instant::now(),
            ended: false,
        };
        if shown {
            console::say(Crowd::HEAD);
            sum.print();
        }
        let state = Arc::new((Mutex::new(sum), Condvar::new()));
        let own = state.clone();
        let clock = std::thread::Builder::new().spawn(move || {
            let mut sum = own.0.lock().unwrap_or_else(PoisonError::into_inner);
            while !sum.ended {
                let woken = own.1.wait_timeout(sum, Duration::from_secs(1));
                let late;
                (sum, late) = woken.unwrap_or_else(PoisonError::into_inner);
                if late.timed_out() && shown && !sum.ended {
                    sum.print();
                }
            }
        });
        Self {
            state,
            clock: clock.ok(),
            shown,
        }
    }
    fn change(&self, change: impl FnOnce(&mut Crowd)) {
        let mut sum = self.state.0.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut sum.crowd);
    }
    pub(crate) fn add(&self) {
        self.change(|crowd| {
            crowd.started += 1;
            crowd.running += 1;
        });
    }
    pub(crate) fn done(&self) {
        self.change(|crowd| crowd.running -= 1);
    }
    pub(crate) fn end(mut self) {
        let mut sum = self.state.0.lock().unwrap_or_else(PoisonError::into_inner);
        sum.ended = true;
        if self.shown {
            sum.print();
            console::say(b"\n");
        }
        drop(sum);
        self.state.1.notify_all();
        if let Some(clock) = self.clock.take() {
            let _ = clock.join();
        }
    }
    /// Another hand on the same line.
    fn share(&self) -> Self {
        Self {
            state: self.state.clone(),
            clock: None,
            shown: self.shown,
        }
    }
}

/// Where the transfer of a thread tells how far it is.
enum Gauge {
    Own(Meter),
    Crowd(Board),
}
thread_local! {
    static GAUGE: RefCell<Option<Gauge>> = const { RefCell::new(None) };
}
fn tell(own: impl FnOnce(&Meter), crowd: impl FnOnce(&mut Crowd)) {
    GAUGE.with_borrow(|gauge| match gauge {
        Some(Gauge::Own(meter)) => own(meter),
        Some(Gauge::Crowd(board)) => board.change(crowd),
        None => {}
    });
}
/// Start to show the transfer of this thread.
pub(crate) fn begin(look: Look, titled: bool) {
    GAUGE.set(Some(Gauge::Own(Meter::start(look, titled))));
}
pub(crate) fn join(board: &Board) {
    GAUGE.set(Some(Gauge::Crowd(board.share())));
}
pub(crate) fn expect(total: Option<u64>) {
    tell(
        |meter| meter.expect(total),
        |crowd| match total {
            Some(total) => crowd.down_total += total,
            None => crowd.unsized_down = true,
        },
    );
}
pub(crate) fn upload(total: Option<u64>) {
    tell(
        |meter| meter.upload(total),
        |crowd| crowd.up_total += total.unwrap_or(0),
    );
}
pub(crate) fn got(bytes: usize) {
    tell(|meter| meter.got(bytes), |crowd| crowd.down += bytes as u64);
}
/// Takes a body that has no other use. The meter of one transfer counts it all
/// the same, and the line of -Z does not.
pub(crate) struct Unseen;
impl io::Write for Unseen {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        tell(|meter| meter.got(data.len()), |_| ());
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
pub(crate) fn sent(bytes: usize) {
    tell(|meter| meter.sent(bytes), |crowd| crowd.up += bytes as u64);
}
pub(crate) fn turn() {
    tell(Meter::turn, |_| ());
}
/// The last byte came, whatever becomes of the connection.
pub(crate) fn last() {
    tell(Meter::last, |_| ());
}
/// The end of the transfer. One that never reached a server has no last row.
/// The result tells whether a bar still needs the end of its line.
pub(crate) fn end(reached: bool) -> bool {
    match GAUGE.take() {
        Some(Gauge::Own(meter)) => meter.end(reached),
        _ => false,
    }
}

/// Rows and bars that the reference printed for these numbers.
#[test]
fn rows() {
    let flow = |now, total| Flow { now, total };
    let row = |down, up, marks: &[(u64, u64)], elapsed: f64| {
        let state = State {
            look: Look::Table,
            start: Instant::now(),
            down,
            up,
            shown: 0,
            moves: 0,
            row: None,
            marks: marks
                .iter()
                .map(|(at, bytes)| (Duration::from_secs(*at), *bytes))
                .collect(),
            ended: false,
        };
        state.table(Duration::from_secs_f64(elapsed))
    };
    let none = flow(0, None);
    assert_eq!(
        row(none, none, &[(0, 0)], 0.0),
        "\r  0     0    0     0    0     0      0      0 --:--:-- --:--:-- --:--:--     0"
    );
    assert_eq!(
        row(flow(0, Some(6)), none, &[(0, 0)], 0.1),
        "\r  0     6    0     0    0     0      0      0 --:--:-- --:--:-- --:--:--     0"
    );
    assert_eq!(
        row(flow(39938, Some(100_000)), none, &[(0, 0)], 0.99959),
        "\r 39   97k   39 39938    0     0  39954      0  0:00:02 --:--:--  0:00:02 39954"
    );
    assert_eq!(
        row(flow(93, Some(93)), flow(18, Some(18)), &[(0, 0)], 0.001),
        "\r100   111  100    93  100    18  93000  18000 --:--:-- --:--:-- --:--:--  108k"
    );
    assert_eq!(bar(100.0, 79), format!("\r{} 100.0%", "#".repeat(72)));
    for (moves, columns, row) in [
        (0, 80, "#=#=#"),
        (4, 80, " # #-=#=- #"),
        (31, 80, "                               -=O=-                  #    #    #    #"),
        (31, 130, "                               -=O=-                                                     #        #       #      #"),
        (28, 30, "                 # #-##=-"),
    ] {
        assert_eq!(ship(moves, columns).trim_end(), format!("\r{row}").trim_end(), "{moves}");
        assert_eq!(ship(moves, columns).len(), columns);
    }
    assert_eq!(
        (short(34_812_723), clock(90_061)),
        ("33.2M".into(), "25:01:01".into())
    );
    assert_eq!(clock(400_000), "  4d 15h");
}
#[test]
fn the_line_of_parallel_transfers() {
    let mut crowd = Crowd {
        started: 2,
        running: 2,
        ..Crowd::default()
    };
    assert_eq!(
        crowd.line(Duration::ZERO, 0),
        "\r--  --      0     0     2     2  --:--:-- --:--:-- --:--:--     0     "
    );
    crowd.down = 4;
    crowd.down_total = 4;
    crowd.running = 0;
    assert_eq!(
        crowd.line(Duration::ZERO, 1333),
        "\r100 --      4     0     2     0  --:--:-- --:--:-- --:--:--  1333     "
    );
}
