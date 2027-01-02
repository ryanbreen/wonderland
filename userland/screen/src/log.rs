//! What a window writes, kept in a file. A file that takes nothing for a time, because the disk is full or a pipe is slow,
//! gets the rest later, and a line about it where text is missing.
use crate::{
    format::Place,
    model::{Id, Session, Timer},
};
use bu_mux::text;
use bu_sys::OpenFlags;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub struct Log {
    pub name: String,
    path: PathBuf,
    file: File,
    waiting: Vec<u8>,
    /// The last bytes that wait can be the line about missing ones: so many are missing, and so long is the line.
    gap: (u64, usize),
    due: bool,
    last: Instant,
    /// So many bytes were too many while the file took nothing, and they come after what waits.
    missing: u64,
    /// The last write failed, and why was told.
    fails: bool,
    told: bool,
}

/// So much is written at once, and so much waits for a file that takes nothing.
const MOST: usize = 1 << 16;
const KEPT: usize = 1 << 20;

/// A log without a window is given up when it took nothing for so long, and in any case after that.
const STALLED: Duration = Duration::from_secs(2);
const LONGEST: Duration = Duration::from_secs(10);

/// What is left of a log whose window is gone, or that was switched off.
pub struct Rest {
    log: Log,
    pub stalled: Instant,
    pub until: Instant,
}

/// So long later a file is tried again, and a pipe that is full.
const AGAIN: Duration = Duration::from_secs(2);
const SOON: Duration = Duration::from_millis(100);

impl Log {
    /// The answer is also whether there was no such file.
    pub fn open(name: &str, path: &Path) -> io::Result<(Self, bool)> {
        let about = fs::symlink_metadata(path);
        // A link in a folder for all can be a trap of someone else, and opening a pipe would keep all windows waiting.
        let trusted = about.as_ref().is_ok_and(|about| {
            about.is_symlink() && [0, bu_sys::user_ids().0].contains(&about.uid())
        });
        let flags = OpenFlags::NONBLOCK | if trusted { 0 } else { OpenFlags::NOFOLLOW };
        let file = OpenOptions::new()
            .append(true)
            .create(true)
            .custom_flags(flags as i32)
            .open(path)?;
        Ok((
            Self {
                name: name.to_owned(),
                path: path.to_owned(),
                file,
                waiting: Vec::new(),
                gap: (0, 0),
                due: false,
                last: Instant::now(),
                missing: 0,
                fails: false,
                told: false,
            },
            about.is_err(),
        ))
    }

    fn add(&mut self, bytes: &[u8]) {
        if self.missing > 0 || self.fails && self.waiting.len() + bytes.len() > KEPT {
            self.missing += bytes.len() as u64;
        } else {
            self.waiting.extend_from_slice(bytes);
        }
    }

    /// Write what waits. What the file does not take now stays.
    fn flush(&mut self) -> io::Result<()> {
        loop {
            if self.waiting.is_empty() {
                if self.missing == 0 {
                    (self.fails, self.told) = (false, false);
                    return Ok(());
                }
                let missing = std::mem::take(&mut self.missing);
                self.waiting =
                    format!("\r\n[screen: {missing} bytes are missing here]\r\n").into_bytes();
                self.gap = (missing, self.waiting.len());
            }
            match self.file.write(&self.waiting) {
                Ok(0) => {
                    self.fails = true;
                    return Err(io::ErrorKind::WriteZero.into());
                }
                Ok(count) => {
                    self.waiting.drain(..count);
                    self.gap.1 = self.gap.1.saturating_sub(count);
                    if self.gap.1 == 0 {
                        self.gap.0 = 0;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    self.fails = true;
                    return Err(error);
                }
            }
        }
    }

    /// How many bytes of the window are not in the file, and that is not said there.
    fn left(&self) -> u64 {
        self.missing + self.gap.0 + (self.waiting.len() - self.gap.1) as u64
    }
}

impl Session {
    pub fn write_log(&mut self, id: Id, bytes: &[u8]) {
        let (seconds, after) = (
            self.settings.log_flush,
            Duration::from_secs(self.settings.stamp_after),
        );
        let stamps = self.settings.stamp
            && self
                .windows
                .get(&id)
                .and_then(|window| window.log.as_ref())
                .is_some_and(|log| log.last.elapsed() >= after);
        let stamp = if stamps {
            text::to_bytes(&self.expand_text(Place::of(Some(id)), &self.settings.stamp_string))
        } else {
            Vec::new()
        };
        let Some(log) = self
            .windows
            .get_mut(&id)
            .and_then(|window| window.log.as_mut())
        else {
            return;
        };
        log.last = Instant::now();
        log.add(&stamp);
        log.add(bytes);
        // One that failed is tried when its time comes, and not with each byte.
        if !log.fails && (seconds == 0 || log.waiting.len() > MOST) {
            return self.flush_log(id);
        }
        if !std::mem::replace(&mut log.due, true) {
            self.after(Duration::from_secs(seconds), Timer::Flush(id));
        }
    }

    pub fn flush_log(&mut self, id: Id) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let Some(log) = &mut window.log else { return };
        log.due = false;
        let Err(error) = log.flush() else { return };
        log.due = true;
        // A pipe that is slow is nothing to be told about, and the rest is told once, now or to the next one who comes.
        let is_slow = error.kind() == io::ErrorKind::WouldBlock;
        let is_known = is_slow || std::mem::replace(&mut log.told, true);
        self.after(if is_slow { SOON } else { AGAIN }, Timer::Flush(id));
        if is_known {
            return;
        }
        let message = format!("Error writing logfile: {}", bu_diag::file_error(&error));
        self.tell_someone(message);
    }

    fn is_seen(&self) -> bool {
        self.displays.values().any(|display| !display.ending)
    }

    /// Tell all who are there, or else the next one who comes.
    fn tell_someone(&mut self, message: String) {
        if self.is_seen() {
            self.tell_all(&message);
        } else if self.unheard.len() < 20 {
            self.unheard.push(message);
        }
    }

    /// End a log. What its file does not take now has a short time to get there, and nobody waits for it meanwhile.
    pub fn close_log(&mut self, id: Id) -> bool {
        let Some(mut log) = self
            .windows
            .get_mut(&id)
            .and_then(|window| window.log.take())
        else {
            return false;
        };
        if log.flush().is_err() {
            let now = Instant::now();
            self.closing.push(Rest {
                log,
                stalled: now + STALLED,
                until: now + LONGEST,
            });
            if self.closing.len() == 1 {
                self.after(SOON, Timer::Logs);
            }
        }
        true
    }

    /// Go on with the logs that have no window any more, and say what will never be written.
    pub fn finish_logs(&mut self) {
        let mut lost = Vec::new();
        self.closing.retain_mut(|rest| {
            let before = rest.log.left();
            let Err(error) = rest.log.flush() else {
                return false;
            };
            let (now, left) = (Instant::now(), rest.log.left());
            if left < before {
                rest.stalled = now + STALLED;
            }
            if now < rest.stalled.min(rest.until) {
                return true;
            }
            let why = if error.kind() == io::ErrorKind::WouldBlock {
                "Nobody reads it".to_owned()
            } else {
                bu_diag::file_error(&error).to_string()
            };
            lost.push(format!(
                "Logfile \"{}\" lacks its last {left} bytes: {why}",
                rest.log.name
            ));
            false
        });
        // Without anybody it is kept for the next one who comes, or for the end of the session.
        if self.leaving || !self.is_seen() {
            self.lost.append(&mut lost);
        } else {
            for message in lost {
                self.tell_all(&message);
            }
        }
        if !self.closing.is_empty() {
            self.after(SOON, Timer::Logs);
        } else if self.leaving && self.leaves_at.is_none() {
            self.part();
        }
    }

    /// A new log of the same file comes after what an old one has yet to write there.
    pub fn go_on(&mut self, id: Id) {
        let Some(log) = self
            .windows
            .get_mut(&id)
            .and_then(|window| window.log.as_mut())
        else {
            return;
        };
        let Some(at) = self
            .closing
            .iter()
            .position(|rest| rest.log.path == log.path)
        else {
            return;
        };
        let old = self.closing.remove(at).log;
        (log.waiting, log.gap, log.missing, log.fails, log.due) =
            (old.waiting, old.gap, old.missing, true, true);
        self.after(SOON, Timer::Flush(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_goes_on_when_it_can() {
        let path = std::env::temp_dir().join(format!("screenlog-{}", std::process::id()));
        let (mut log, new) = Log::open("log", &path).unwrap();
        assert!(new);
        // A file that is open for reading alone fails like a disk that is full.
        let good = std::mem::replace(&mut log.file, File::open(&path).unwrap());
        log.add(b"first ");
        assert!(log.flush().is_err());
        let line = [b'x'; 1000];
        for _ in 0..2000 {
            log.add(&line);
        }
        assert!(log.flush().is_err() && log.waiting.len() <= KEPT);
        log.file = good;
        log.flush().unwrap();
        log.add(b"last");
        log.flush().unwrap();
        let text = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        let kept = (KEPT - 6) / 1000;
        let end = format!(
            "\r\n[screen: {} bytes are missing here]\r\nlast",
            (2000 - kept) * 1000
        );
        assert!(text.starts_with(b"first xxx") && text.ends_with(end.as_bytes()));
        assert_eq!(text.len(), 6 + kept * 1000 + end.len());
    }

    #[test]
    fn a_log_waits_for_no_pipe() {
        let path = std::env::temp_dir().join(format!("screenpipe-{}", std::process::id()));
        assert!(std::process::Command::new("mkfifo")
            .arg(&path)
            .status()
            .unwrap()
            .success());
        assert!(Log::open("log", &path).is_err());
        fs::remove_file(&path).unwrap();
    }
}
