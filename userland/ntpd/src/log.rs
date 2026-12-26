//! Messages: to standard output in the foreground, to a log file when one is
//! named, and otherwise to the system log.
use crate::config;
use bu_time::{Timestamp, Zone};
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) struct Log {
    /// Standard output is where the messages go.
    pub foreground: bool,
    file: Option<(PathBuf, File)>,
    /// The classes and kinds that logconfig lets through.
    pub mask: u16,
    /// How much -d and -D ask for.
    pub debug: u32,
    /// With -u: see `open`.
    pub guarded: bool,
    zone: Option<Zone>,
}

/// Open a file to write to. The account of -u can own the folder and put a
/// symbolic link in the file's place, and the superuser opens the file before
/// it becomes that account. So a `guarded` file is never reached by a link.
pub(super) fn open(path: &Path, options: &mut OpenOptions, guarded: bool) -> io::Result<File> {
    if guarded {
        options.custom_flags(bu_sys::OpenFlags::NOFOLLOW as i32);
    }
    options.create(true).open(path)
}

/// Everything but the events of single servers and of the system, which
/// `logconfig =all` adds.
pub(super) const USUAL: u16 = !(config::PEER_EVENTS | config::SYSTEM_EVENTS);

impl Log {
    pub fn new(foreground: bool, debug: u32) -> Self {
        // Take the zone now: the file may be out of reach after a chroot.
        let tz = std::env::var("TZ").ok();
        let zone = Zone::load(tz.as_deref()).ok();
        Self { foreground, file: None, mask: USUAL, debug, guarded: false, zone }
    }

    pub fn open(&mut self, path: &Path) -> io::Result<()> {
        let file = open(path, OpenOptions::new().append(true), self.guarded)?;
        self.file = Some((path.to_owned(), file));
        Ok(())
    }
    pub fn is_file(&self) -> bool {
        self.file.is_some()
    }
    /// SIGHUP: the file may have been moved, so take it by its name again.
    /// When that fails, the old one goes on.
    pub fn reopen(&mut self) {
        if let Some((path, _)) = &self.file {
            let path = path.clone();
            if let Err(e) = self.open(&path) {
                let name = bu_quote::locale(path.as_os_str());
                self.error(&format!("cannot reopen {name}: {}", bu_diag::file_error(&e)));
            }
        }
    }

    fn write(&mut self, class: &str, text: &str, error: bool) {
        // Names from the network are in some messages. Keep each on its line.
        let text: String = text.chars().map(|c| if c.is_control() { '?' } else { c }).collect();
        let pid = std::process::id();
        if self.file.is_none() && !self.foreground {
            let body = format!("{class}: {text}");
            // daemon.err and daemon.notice.
            let priority = if error { 27 } else { 29 };
            let _ = bu_syslog::local(priority, format!("ntpd[{pid}]").as_bytes(), body.as_bytes());
            return;
        }
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let stamp = Timestamp::new(since.as_secs() as i64, 0).ok();
        let stamp = stamp.zip(self.zone.as_ref());
        let stamp = stamp.and_then(|(t, zone)| zone.format(t, "%Y-%m-%dT%H:%M:%S").ok());
        let line = format!("{} ntpd[{pid}]: {class}: {text}\n", stamp.unwrap_or_default());
        let _ = match &mut self.file {
            Some((_, file)) => file.write_all(line.as_bytes()),
            None => bu_sys::stdout().write_all(line.as_bytes()),
        };
    }
    pub fn say(&mut self, class: &str, text: &str) {
        self.write(class, text, false);
    }
    /// The same for a message that logconfig can turn off.
    pub fn kind(&mut self, bits: u16, class: &str, text: &str) {
        if self.mask & bits != 0 {
            self.say(class, text);
        }
    }
    /// Whoever waits for -q sees this, also when the messages go to a file.
    pub fn tell(&mut self, class: &str, text: &str) {
        self.say(class, text);
        if self.foreground && self.file.is_some() {
            bu_sys::eprintln!("ntpd: {text}");
        }
    }
    pub fn error(&mut self, text: &str) {
        self.write("ERR", text, true);
    }
    /// What -d shows.
    pub fn debug(&self, level: u32, text: impl FnOnce() -> String) {
        if self.debug >= level && self.foreground {
            let _ = writeln!(bu_sys::stdout(), "{}", text());
        }
    }
}
