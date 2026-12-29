//! What a window writes, kept in a file.
use crate::{format::Place, model::{Id, Session, Timer}};
use bu_mux::text;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::Path,
    time::{Duration, Instant},
};

pub struct Log {
    pub name: String,
    file: File,
    waiting: Vec<u8>,
    due: bool,
    last: Instant,
}

/// What waits for the file at most.
const MOST: usize = 1 << 16;

impl Log {
    /// The answer is also whether there was no such file.
    pub fn open(name: &str, path: &Path) -> io::Result<(Self, bool)> {
        let new = fs::symlink_metadata(path).is_err();
        let file = OpenOptions::new().append(true).create(true).open(path)?;
        Ok((Self { name: name.to_owned(), file, waiting: Vec::new(), due: false, last: Instant::now() }, new))
    }

    fn flush(&mut self) -> io::Result<()> {
        let result = self.file.write_all(&self.waiting);
        self.waiting.clear();
        result
    }
}

impl Session {
    pub fn write_log(&mut self, id: Id, bytes: &[u8]) {
        let (seconds, after) = (self.settings.log_flush, Duration::from_secs(self.settings.stamp_after));
        let stamps = self.settings.stamp && self.windows.get(&id).and_then(|window| window.log.as_ref()).is_some_and(|log| log.last.elapsed() >= after);
        let stamp = if stamps { text::to_bytes(&self.expand_text(Place::of(Some(id)), &self.settings.stamp_string)) } else { Vec::new() };
        let Some(log) = self.windows.get_mut(&id).and_then(|window| window.log.as_mut()) else { return };
        log.last = Instant::now();
        log.waiting.extend_from_slice(&stamp);
        log.waiting.extend_from_slice(bytes);
        if seconds == 0 || log.waiting.len() > MOST { return self.flush_log(id); }
        if !std::mem::replace(&mut log.due, true) { self.after(Duration::from_secs(seconds), Timer::Flush(id)); }
    }

    pub fn flush_log(&mut self, id: Id) {
        let Some(window) = self.windows.get_mut(&id) else { return };
        let Some(log) = &mut window.log else { return };
        log.due = false;
        if let Err(error) = log.flush() {
            window.log = None;
            self.tell_all(&format!("Error writing logfile: {}", bu_diag::file_error(&error)));
        }
    }

    pub fn close_log(&mut self, id: Id) -> bool {
        self.flush_log(id);
        self.windows.get_mut(&id).is_some_and(|window| window.log.take().is_some())
    }
}
