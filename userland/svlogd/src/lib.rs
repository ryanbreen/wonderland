//! svlogd: write standard input to rotated logs. Written from svlogd(8) and
//! the capture image's runit, run as a black box.
#![forbid(unsafe_code)]
mod config;
mod directory;

use bu_service::{complain, event::Signals, number, reason, tai::Time, TROUBLE};
use bu_sys::signal::{SIGALRM, SIGCHLD, SIGHUP, SIGTERM};
use directory::Directory;
use std::{
    ffi::{OsStr, OsString},
    io,
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::PathBuf,
    process::ExitCode,
    time::{Duration, Instant},
};

const USAGE: &str = "svlogd [-ttv] [-r c] [-R abc] [-l len] [-b buflen] dir ...";
const HELP: &str = "Write standard input to the file current in each dir, and rotate it.\n\
    \x20 -t         put a TAI64N time before each line\n\
    \x20 -tt, -ttt  put YYYY-MM-DD_HH:MM:SS.xxxxx, or the same with a T, before each line\n\
    \x20 -r C       replace characters that don't print with C\n\
    \x20 -R CHARS   also replace these characters\n\
    \x20 -l LEN     match patterns against the first LEN characters (1000)\n\
    \x20 -b BUFLEN  read this much at a time (1024)\n\
    \x20 -v         describe each step on standard error";

pub(crate) fn say(level: &str, what: &str, on: &OsStr, why: Option<&io::Error>) {
    let why = why.map(|e| format!(": {}", reason(e))).unwrap_or_default();
    complain(&[
        format!("svlogd: {level}: {what}: ").as_bytes(),
        on.as_bytes(),
        why.as_bytes(),
    ]);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stamp {
    None,
    Tai,
    Human(char),
}

impl Stamp {
    fn text(self) -> Vec<u8> {
        let now = Time::now();
        match self {
            Stamp::None => Vec::new(),
            Stamp::Tai => format!("{} ", now.label()).into_bytes(),
            Stamp::Human(between) => human(now, between).into_bytes(),
        }
    }
}

/// UTC, to the hundredth of a millisecond.
fn human(at: Time, between: char) -> String {
    let (days, second) = (at.unix() / 86_400, at.unix() % 86_400);
    // Count from 1 March of year 0, so a leap day ends its year.
    let days = days + 719_468;
    let era = days / 146_097;
    let of_era = days % 146_097;
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let shifted = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}{between}{:02}:{:02}:{:02}.{:05} ",
        second / 3600,
        second / 60 % 60,
        second % 60,
        at.nanos / 10_000
    )
}

pub(crate) struct Settings {
    stamp: Stamp,
    replacement: Option<u8>,
    replaced: Vec<u8>,
    /// How much of a line the patterns see.
    pub length: usize,
    buffer: usize,
    pub verbose: bool,
}

fn settings(given: &[(u8, Option<&OsStr>)]) -> Option<Settings> {
    let mut stamps = 0;
    let mut s = Settings {
        stamp: Stamp::None,
        replacement: None,
        replaced: Vec::new(),
        length: 1000,
        buffer: 1024,
        verbose: false,
    };
    for &(option, value) in given {
        let text = value.unwrap_or_default();
        // Zero asks for the default.
        let size = |old| match number(text)? {
            0 => Some(old),
            n => usize::try_from(n).ok(),
        };
        match option {
            b't' => stamps += 1,
            b'v' => s.verbose = true,
            b'r' => {
                let &[c] = text.as_bytes() else { return None };
                s.replacement = Some(c);
            }
            b'R' => {
                s.replaced = text.as_bytes().to_vec();
                s.replacement.get_or_insert(b'_');
            }
            b'l' => s.length = size(1000)?,
            _ => s.buffer = size(1024)?,
        }
    }
    s.stamp = match stamps {
        0 => Stamp::None,
        1 => Stamp::Tai,
        2 => Stamp::Human('_'),
        _ => Stamp::Human('T'),
    };
    (s.buffer > s.length).then_some(s)
}

/// The line that is being read. Its first `length` characters decide where it
/// goes, and what follows them goes the same way.
#[derive(Default)]
struct Line {
    head: Vec<u8>,
    sent: bool,
}

struct Logger {
    settings: Settings,
    paths: Vec<PathBuf>,
    /// One for each path that opened.
    dirs: Vec<Directory>,
    line: Line,
}

impl Logger {
    /// Open each directory that isn't open.
    fn open(&mut self) -> bool {
        for path in &self.paths {
            if self.dirs.iter().any(|dir| dir.path == *path) {
                continue;
            }
            if let Ok(dir) = Directory::open(path, &self.settings) {
                self.dirs.push(dir);
            }
        }
        if self.dirs.is_empty() {
            complain(&[b"svlogd: fatal: no functional log directories."]);
        }
        !self.dirs.is_empty()
    }

    fn info(&self, text: &str) {
        if self.settings.verbose {
            complain(&[b"svlogd: info: ", text.as_bytes()]);
        }
    }

    /// Send the start of a line where the patterns say.
    fn decide(&mut self) {
        let stamp = self.settings.stamp.text();
        for dir in &mut self.dirs {
            dir.begin(&stamp, &self.line.head);
        }
        self.line.sent = true;
    }

    fn end_line(&mut self) {
        if !self.line.sent {
            self.decide();
        }
        for dir in &mut self.dirs {
            dir.more(b"\n");
        }
        self.line = Line::default();
    }

    fn feed(&mut self, bytes: &mut [u8]) {
        if let Some(c) = self.settings.replacement {
            for b in bytes.iter_mut() {
                let odd = !matches!(b, b' '..=b'~' | b'\n');
                if odd || (*b != b'\n' && self.settings.replaced.contains(b)) {
                    *b = c;
                }
            }
        }
        for piece in bytes.split_inclusive(|&b| b == b'\n') {
            let (mut text, ended) = match piece.strip_suffix(b"\n") {
                Some(text) => (text, true),
                None => (piece, false),
            };
            if !self.line.sent {
                let room = self.settings.length - self.line.head.len();
                let (head, rest) = text.split_at(text.len().min(room));
                self.line.head.extend_from_slice(head);
                text = rest;
                if self.line.head.len() == self.settings.length {
                    self.decide();
                }
            }
            if self.line.sent && !text.is_empty() {
                for dir in &mut self.dirs {
                    dir.more(text);
                }
            }
            if ended {
                self.end_line();
            }
        }
    }

    /// Close and open every directory again, with its new configuration.
    fn reload(&mut self) -> bool {
        let settings = &self.settings;
        self.dirs.retain_mut(|dir| dir.reload(settings).is_ok());
        self.open()
    }

    fn run(&mut self, signals: &mut Signals) -> io::Result<bool> {
        let stdin = io::stdin();
        let mut buffer = vec![0; self.settings.buffer];
        let mut reading = true;
        loop {
            for signal in signals.take() {
                match signal {
                    SIGTERM => {
                        self.info("sigterm received.");
                        reading = false;
                    }
                    SIGHUP => {
                        self.info("sighangup received.");
                        if !self.reload() {
                            return Ok(false);
                        }
                    }
                    SIGALRM => {
                        self.info("sigalarm received.");
                        for dir in &mut self.dirs {
                            dir.force();
                        }
                    }
                    _ => self.info("sigchild received."),
                }
            }
            if !reading && (self.line.sent || !self.line.head.is_empty()) {
                self.end_line();
            }
            let settings = &self.settings;
            let mut busy = false;
            for dir in &mut self.dirs {
                busy |= !dir.advance(settings);
            }
            if !reading && !busy && !self.dirs.iter().any(Directory::processing) {
                return Ok(true);
            }
            let until = self.dirs.iter().filter_map(Directory::due).min();
            // Input waits while a log can't take what it already has.
            if reading && !busy {
                if signals.wait(&[stdin.as_fd()], until)? != [true] {
                    continue;
                }
                match bu_sys::shell::read(0, &mut buffer) {
                    Ok(0) => reading = false,
                    Ok(n) => self.feed(&mut buffer[..n]),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                    Err(e) => {
                        say(
                            "warning",
                            "unable to read",
                            OsStr::new("standard input"),
                            Some(&e),
                        );
                        reading = false;
                    }
                }
            } else {
                signals.wait(&[], until)?;
            }
        }
    }
}

/// How long to wait before trying again what failed.
pub(crate) const RETRY: Duration = Duration::from_secs(1);

pub(crate) fn later() -> Instant {
    Instant::now() + RETRY
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_service::options(&args, b"tv", b"rRlb") {
        Ok(parsed) => parsed,
        Err(stop) => {
            let version = env!("CARGO_PKG_VERSION");
            return bu_service::stop("svlogd", version, USAGE, HELP, stop, TROUBLE);
        }
    };
    let settings = settings(&parsed.given).filter(|_| !parsed.operands.is_empty());
    let Some(settings) = settings else {
        return bu_service::wrong_use(USAGE, TROUBLE);
    };
    let mut signals = match Signals::catch(&[SIGCHLD, SIGHUP, SIGALRM, SIGTERM]) {
        Ok(signals) => signals,
        Err(e) => {
            say(
                "fatal",
                "unable to catch signals",
                OsStr::new("svlogd"),
                Some(&e),
            );
            return TROUBLE.into();
        }
    };
    let mut logger = Logger {
        settings,
        paths: parsed.operands.iter().map(PathBuf::from).collect(),
        dirs: Vec::new(),
        line: Line::default(),
    };
    if !logger.open() {
        return TROUBLE.into();
    }
    let done = logger.run(&mut signals);
    for dir in &mut logger.dirs {
        dir.close(&logger.settings);
    }
    match done {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => TROUBLE.into(),
        Err(e) => {
            say(
                "fatal",
                "unable to wait",
                OsStr::new("standard input"),
                Some(&e),
            );
            TROUBLE.into()
        }
    }
}

#[cfg(test)]
mod tests;
