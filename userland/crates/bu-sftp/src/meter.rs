//! The line that shows how far a file is, and the limit of -l.
use crate::{shown, stop};
use bu_ssh::sftp::Pace;
use std::{
    io::{self, IsTerminal, Write},
    os::fd::AsFd,
    time::{Duration, Instant},
};

const SECOND: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct Meter {
    /// Whether the user wants to see it.
    pub on: bool,
    /// Bytes in a second.
    limit: Option<u64>,
    /// When the limit began to count, and what went through since then.
    paced: Option<(Instant, u64)>,
    now: Option<Run>,
}
/// One file.
struct Run {
    name: Vec<u8>,
    begun: Instant,
    drawn: Instant,
    /// Bytes: where the copy began, where it was at the last line, where it is, and the end.
    first: u64,
    before: u64,
    done: u64,
    total: u64,
    /// Bytes in a second, over the last few.
    speed: f64,
}
impl Meter {
    /// A meter for a limit in kilobits a second.
    pub fn new(on: bool, limit: Option<u64>) -> Self {
        Self {
            on,
            limit: limit.map(|limit| limit.saturating_mul(1024 / 8)),
            ..Self::default()
        }
    }
    /// Make the requests so small and so few that the limit holds for each second.
    pub fn fit(&self, pace: Pace) -> Pace {
        let Some(limit) = self.limit else { return pace };
        let piece = pace.piece.min(limit.max(1024) as usize);
        let ahead = (limit / piece as u64 / 4).clamp(1, 128) as usize;
        Pace { piece, ahead }
    }
    pub fn begin(&mut self, name: &[u8], first: u64, total: u64) {
        if !self.on || !io::stdout().is_terminal() {
            return;
        }
        let now = Instant::now();
        let run = Run {
            name: shown(name).into_bytes(),
            begun: now,
            drawn: now,
            first,
            before: first,
            done: first,
            total,
            speed: 0.0,
        };
        run.draw(false);
        self.now = Some(run);
    }
    /// So many more bytes went through.
    pub fn add(&mut self, bytes: usize) {
        let now = Instant::now();
        if let Some(run) = &mut self.now {
            run.done += bytes as u64;
            let since = now - run.drawn;
            if since >= SECOND {
                let speed = (run.done - run.before) as f64 / since.as_secs_f64();
                run.speed = match run.speed {
                    0.0 => speed,
                    old => old * 0.8 + speed * 0.2,
                };
                (run.drawn, run.before) = (now, run.done);
                run.draw(false);
            }
        }
        if let Some(limit) = self.limit {
            let (since, sum) = self.paced.get_or_insert((now, 0));
            *sum += bytes as u64;
            let due = Duration::from_secs_f64(*sum as f64 / limit.max(1) as f64);
            match due.checked_sub(now - *since) {
                Some(early) if pause(now + early) => {}
                // What the user stopped is not paid for by the next copy.
                Some(_) => self.paced = None,
                // A pause before this gives no right to be faster now.
                None => self.paced = Some((now, 0)),
            }
        }
    }
    pub fn end(&mut self) {
        if let Some(mut run) = self.now.take() {
            let whole = run.begun.elapsed().as_secs_f64().max(1e-6);
            run.speed = (run.done - run.first) as f64 / whole;
            run.draw(true);
        }
    }
}
/// Sleep until then. False says that a signal came.
fn pause(end: Instant) -> bool {
    while !(stop::interrupted() || stop::ends()) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
    false
}
/// A number of at most four digits and its unit.
fn size(bytes: u64) -> String {
    let (mut bytes, mut unit) = (bytes, 0);
    while bytes >= 10_000 && unit < 5 {
        bytes = (bytes + 512) / 1024;
        unit += 1;
    }
    format!("{bytes:4}{}", ["  ", "KB", "MB", "GB", "TB", "PB"][unit])
}
fn speed(bytes: f64) -> String {
    let (mut speed, mut unit) = (bytes / 1024.0, 0);
    while speed >= 999.95 && unit < 4 {
        speed /= 1024.0;
        unit += 1;
    }
    format!("{speed:5.1}{}/s", ["KB", "MB", "GB", "TB", "PB"][unit])
}
fn time(seconds: u64) -> String {
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, minutes, seconds) => format!("   {minutes:02}:{seconds:02}"),
        (hours, minutes, seconds) => format!("{hours:2}:{minutes:02}:{seconds:02}"),
    }
}
impl Run {
    fn draw(&self, ends: bool) {
        let out = io::stdout();
        let width = bu_sys::terminal::window_size(out.as_fd()).map_or(0, |size| size.ws_col);
        let width = match width {
            0 => 80,
            width => usize::from(width).min(512),
        };
        let line = self.line(width, ends);
        let mut out = out.lock();
        let _ = out.write_all(&line).and_then(|()| out.flush());
    }
    fn line(&self, width: usize, ends: bool) -> Vec<u8> {
        let part = match self.total {
            0 => 100,
            total => (u128::from(self.done) * 100 / u128::from(total)).min(100),
        };
        let left = self.total.saturating_sub(self.done);
        let time = match (ends, self.speed > 0.0) {
            (true, _) => time(self.begun.elapsed().as_secs()) + "    ",
            (_, true) => time((left as f64 / self.speed) as u64) + " ETA",
            _ => "   --:-- ETA".to_owned(),
        };
        let numbers = format!(" {part:3}% {} {}{time}", size(self.done), speed(self.speed));
        let room = width.saturating_sub(numbers.len() + 1);
        let mut name = String::from_utf8_lossy(&self.name).into_owned();
        let letters = name.chars().count();
        name = match letters > room {
            true => name.chars().take(room).collect(),
            false => name + &" ".repeat(room - letters),
        };
        let mut line = format!("\r{name}{numbers}").into_bytes();
        if ends {
            line.push(b'\n');
        }
        line
    }
}

#[test]
fn numbers_keep_their_columns() {
    let run = |first, done, total, speed| Run {
        name: b"big".to_vec(),
        begun: Instant::now(),
        drawn: Instant::now(),
        first,
        before: first,
        done,
        total,
        speed,
    };
    // These lines are those of OpenSSH 10.0, on a terminal of 70 columns.
    let line = |run: Run, ends| String::from_utf8(run.line(70, ends)).unwrap();
    let name = "big".to_owned() + &" ".repeat(32);
    assert_eq!(
        line(run(0, 0, 3_000_000, 0.0), false),
        format!("\r{name}   0%    0     0.0KB/s   --:-- ETA")
    );
    assert_eq!(
        line(run(0, 3_000_000, 3_000_000, 458.8 * 1048576.0), true),
        format!("\r{name} 100% 2930KB 458.8MB/s   00:00    \n")
    );
    let far = line(run(0, 5 << 40, 6 << 40, 1e8), false);
    assert_eq!(far, format!("\r{name}  83% 5120GB  95.4MB/s 3:03:15 ETA"));
}
