//! The watchdog device, and the file of the times at which it was fed.
use crate::{
    config::{Config, Refresh},
    log::{cause, say, Log, ERR, INFO, WARNING},
    path,
};
use bu_sys::{watchdog_identity, watchdog_ioctl};
use std::{
    collections::VecDeque,
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, Seek, Write},
    os::{fd::AsFd, unix::fs::FileTypeExt},
};

/// The driver whose timer only a new timeout winds up again, by the name it gives.
const NEEDS_TIMEOUT: &[u8] = b"IT87 WDT";

pub struct Device {
    file: File,
    /// The timeout to set again, where that is how to feed this device.
    refresh: Option<i32>,
    interval: i32,
    /// It took a timeout, so it is a timer, and restarts the machine by itself.
    pub resets: bool,
}
impl Device {
    /// Open the device, which starts its timer. Without one, the daemon still checks.
    pub fn open(name: &[u8], config: &Config, log: &Log) -> Option<Self> {
        // A mistaken name must not cost a file or a disk its first bytes.
        match path(name).metadata() {
            Ok(found) if !found.file_type().is_char_device() => {
                say!(log, ERR, "cannot open ", name, " (it is not a character device)");
                return None;
            }
            _ => (),
        }
        let file = match OpenOptions::new().write(true).open(path(name)) {
            Ok(file) => file,
            Err(e) => {
                say!(log, ERR, "cannot open ", name, " (", cause(&e), ")");
                return None;
            }
        };
        let mut device = Self {
            file,
            refresh: None,
            interval: config.interval,
            resets: false,
        };
        device.resets = device.set_timeout(config.timeout, log);
        let identity = watchdog_identity(device.file.as_fd());
        match &identity {
            Ok(name) => say!(log, INFO, "hardware watchdog identity: ", name),
            Err(e) => say!(log, ERR, "cannot get watchdog identity (", cause(e), ")"),
        }
        let refresh = match config.refresh {
            Refresh::No => false,
            Refresh::Yes => {
                say!(log, INFO, "Running ioctl-based refresh");
                true
            }
            Refresh::Auto => {
                let needed = identity.is_ok_and(|name| name == NEEDS_TIMEOUT);
                if needed {
                    say!(log, INFO, "Running IT87 module fix-up");
                }
                needed
            }
        };
        device.refresh = refresh.then_some(config.timeout);
        Some(device)
    }
    pub fn set_timeout(&self, seconds: i32, log: &Log) -> bool {
        let answer = watchdog_ioctl(self.file.as_fd(), Some(seconds));
        match &answer {
            Err(e) => say!(log, ERR, "cannot set timeout ", seconds.to_string(), " (", cause(e), ")"),
            Ok(set) if i64::from(*set) <= 2 * i64::from(self.interval) => say!(
                log,
                WARNING,
                "Warning: watchdog now set to ",
                set.to_string(),
                " seconds, should be more than double interval = ",
                self.interval.to_string()
            ),
            Ok(set) => say!(log, INFO, "watchdog now set to ", set.to_string(), " seconds"),
        }
        answer.is_ok()
    }
    /// Wind the timer up again. This says what was done for it, too.
    pub fn feed(&mut self) -> (&'static str, io::Result<()>) {
        match self.refresh {
            Some(seconds) => (
                "set watchdog timeout",
                watchdog_ioctl(self.file.as_fd(), Some(seconds)).map(drop),
            ),
            None => ("write watchdog device", self.file.write_all(&[0])),
        }
    }
    /// Close the device so that its timer stops, where the kernel lets it.
    pub fn close(mut self) -> io::Result<()> {
        self.file.write_all(b"V")
    }
}

/// heartbeat-file: the newest times, one to a line, after a mark for each start.
pub struct Heartbeat {
    file: File,
    lines: VecDeque<Vec<u8>>,
    most: usize,
}
impl Heartbeat {
    pub fn open(name: &[u8], stamps: i32) -> io::Result<Self> {
        // The times are written from the start, which would cost a disk its first bytes.
        if path(name).metadata().is_ok_and(|found| !found.is_file()) {
            return Err(io::Error::other("it is not a regular file"));
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path(name))?;
        let mut kept = Self {
            file,
            lines: VecDeque::new(),
            most: stamps.max(1) as usize,
        };
        for line in BufReader::new(kept.file.try_clone()?).split(b'\n') {
            kept.keep(line?);
        }
        kept.keep(b"--restart--".to_vec());
        Ok(kept)
    }
    fn keep(&mut self, line: Vec<u8>) {
        if self.lines.len() == self.most {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }
    pub fn beat(&mut self, seconds: i64) -> io::Result<()> {
        self.keep(format!(" {seconds}").into_bytes());
        let text: Vec<u8> = self.lines.iter().flat_map(|line| [line, &b"\n"[..]].concat()).collect();
        self.file.rewind()?;
        self.file.write_all(&text)?;
        self.file.set_len(text.len() as u64)
    }
}
