//! letsencrypt.log, and the older logs beside it.
use bu_time::{Timestamp, Zone};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub const NAME: &str = "letsencrypt.log";

pub struct Log {
    path: PathBuf,
    file: File,
    zone: Zone,
}
impl Log {
    /// Begin a log, after the last one moved to letsencrypt.log.1, that one to .2, and so
    /// on. With no older logs to keep, one log grows.
    pub fn begin(folder: &Path, keep: u32) -> io::Result<Self> {
        let path = folder.join(NAME);
        let older = |number: u32| folder.join(format!("{NAME}.{number}"));
        if keep > 0 && path.exists() {
            // Only as many as are there without a gap have to move.
            let free = (1..keep).find(|number| !older(*number).exists());
            for number in (1..free.unwrap_or(keep)).rev() {
                std::fs::rename(older(number), older(number + 1))?;
            }
            std::fs::rename(&path, older(1))?;
        }
        let file = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o644)
            .open(&path)?;
        let zone = Zone::load(None).unwrap_or_else(|_| Zone::utc());
        Ok(Self { path, file, zone })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn line(&mut self, level: &str, text: &str) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let time = Timestamp::new(now.as_secs() as i64, 0)
            .and_then(|time| self.zone.format(time, "%Y-%m-%d %H:%M:%S"))
            .unwrap_or_default();
        // A run does not fail for its log.
        let _ = writeln!(
            self.file,
            "{time},{:03}:{level}:{}:{text}",
            now.subsec_millis(),
            crate::called()
        );
    }
}
