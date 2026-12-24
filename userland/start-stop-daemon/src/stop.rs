//! --stop: send signals, and see whether the processes end.
use crate::{
    fatal,
    find::{Existence, Finder},
    options::{Options, Step},
    say, warn, Failure, Level, FAILED,
};
use bu_sys::signal;
use std::{
    fs, io,
    os::unix::ffi::OsStrExt,
    thread::sleep,
    time::{Duration, Instant},
};

/// How often --retry looks for the processes.
const PAUSE: Duration = Duration::from_millis(20);

pub fn run(options: &Options) -> Result<u8, Failure> {
    let finder = Finder::new(options)?;
    if options.test {
        if options.retry.is_some() && options.level > Level::Quiet {
            say(&[b"Ignoring --retry in test mode\n"]);
        }
        let found = finder.find(Existence::Checked)?;
        if options.level > Level::Quiet {
            for pid in &found {
                let line = format!("Would send signal {} to {pid}.\n", options.signal);
                say(&[line.as_bytes()]);
            }
        }
        return Ok(if found.is_empty() { finder.none() } else { 0 });
    }
    let status = Stop {
        options,
        finder: &finder,
        sent: 0,
        refused: false,
    }
    .run()?;
    if status != FAILED && options.remove_pidfile {
        remove_pidfile(options)?;
    }
    Ok(status)
}

struct Stop<'a> {
    options: &'a Options,
    finder: &'a Finder<'a>,
    /// How many times a signal went out.
    sent: usize,
    /// Whether the last signal could not be sent to a process that goes on.
    refused: bool,
}

impl Stop<'_> {
    fn run(mut self) -> Result<u8, Failure> {
        let Some(schedule) = &self.options.retry else {
            let done = self.signal(self.options.signal)?;
            // The original calls this nothing to do, or done with --oknodo.
            return Ok(match (self.refused, done) {
                (true, _) => FAILED,
                (false, true) => 0,
                (false, false) => self.finder.none(),
            });
        };
        let mut next = 0;
        loop {
            let Some(&step) = schedule.steps.get(next) else {
                match schedule.repeat {
                    Some(first) => next = first,
                    None => break,
                }
                continue;
            };
            next += 1;
            let left = match step {
                Step::Signal(number) => self.signal(number)?,
                Step::Wait(time) => {
                    self.refused = false;
                    self.wait(time)?
                }
            };
            if !left && self.refused {
                return Ok(FAILED);
            }
            if !left {
                return Ok(self.gone());
            }
        }
        let left = self.finder.find(Existence::Checked)?.len();
        if left == 0 {
            return Ok(self.gone());
        }
        if self.options.level > Level::Quiet {
            let tail = format!(", {left} process(es), refused to die.\n");
            say(&[b"Program ", self.finder.what().as_bytes(), tail.as_bytes()]);
        }
        Ok(FAILED)
    }

    fn gone(&self) -> u8 {
        if self.sent > 0 {
            0
        } else {
            self.finder.none()
        }
    }

    /// Signal the processes, and tell whether one of them took it.
    fn signal(&mut self, number: i32) -> Result<bool, Failure> {
        let (mut done, mut failed) = (Vec::new(), 0);
        self.refused = false;
        for pid in self.finder.find(Existence::Assumed)? {
            match signal::kill(pid, number) {
                Ok(()) => done.push(pid.to_string()),
                Err(e) => {
                    let why = bu_diag::file_error(&e);
                    warn(format_args!("failed to kill {pid}: {why}"));
                    failed += 1;
                    // One that ended before the signal is as good as stopped.
                    self.refused |= e.raw_os_error() != Some(bu_sys::errno::ESRCH);
                }
            }
        }
        if self.options.level == Level::Verbose && !done.is_empty() {
            let retry = match self.sent {
                0 => String::new(),
                n => format!(", retry #{n}"),
            };
            let tail = format!(" (pid {}){retry}.\n", done.join(" "));
            say(&[b"Stopped ", self.finder.what().as_bytes(), tail.as_bytes()]);
        }
        let last = self.options.retry.is_none() || self.refused && done.is_empty();
        if self.options.level > Level::Quiet && last && failed > 0 {
            say(&[format!("{failed} pids were not killed\n").as_bytes()]);
        }
        self.sent += usize::from(!done.is_empty());
        Ok(!done.is_empty())
    }

    /// Wait for the processes to end, and tell whether some go on.
    fn wait(&self, time: Duration) -> Result<bool, Failure> {
        let start = Instant::now();
        loop {
            if self.finder.find(Existence::Checked)?.is_empty() {
                return Ok(false);
            }
            let left = time.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Ok(true);
            }
            sleep(left.min(PAUSE));
        }
    }
}

/// Remove the PID file, and never a device that stands in for one. The original
/// removes /dev/null too.
fn remove_pidfile(options: &Options) -> Result<(), Failure> {
    let Some(path) = &options.pidfile else {
        return Ok(());
    };
    if fs::symlink_metadata(path).is_ok_and(|m| crate::find::is_null(&m)) {
        return Ok(());
    }
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            let quoted: std::ffi::OsString = [path.as_os_str(), "'".as_ref()].into_iter().collect();
            Err(fatal("cannot remove pidfile '", &quoted, Some(&e)))
        }
        _ => Ok(()),
    }
}
