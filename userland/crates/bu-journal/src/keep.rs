//! The files that are no longer written to: which there are, and how the others become such files. Who writes a log opens
//! its file for each line, so a new name for the file is all that a rotation needs. syslogd keeps the file of the journal
//! open, and begins the next one itself.
use crate::{is_log, line, record, Journal};
use std::{
    io,
    path::{Path, PathBuf},
};

/// How many old files of a log blogd and init keep.
const ARCHIVES: usize = 4;

/// A file that nothing is written to any more.
#[derive(Clone, Debug, PartialEq)]
pub struct Old {
    /// When its first message was written, in microseconds since 1970.
    pub begun: i64,
    pub path: PathBuf,
    /// What the disk has for it.
    pub size: u64,
}

impl Journal {
    /// The old files, the oldest first, and how many others there are.
    pub fn archived(&mut self) -> io::Result<(Vec<Old>, u64)> {
        let mut logs: Vec<Vec<(PathBuf, Option<i64>)>> = Vec::new();
        let mut others = 0;
        for family in self.families()? {
            let count = family.files.len() - usize::from(family.live);
            others += u64::from(family.live);
            let begun = |path: &PathBuf| Some(line::mark(self.head(path).get(1)?)?.0);
            let files = family.files.into_iter().take(count);
            logs.push(
                files
                    .map(|path| (begun(&path), path))
                    .map(|(at, path)| (path, at))
                    .collect(),
            );
        }
        let mut files = self.stored()?;
        others += u64::from(files.pop().is_some());
        // Only what begins as such a file does, whatever has the name.
        let begun = |first: u64| {
            let path = self.path(first);
            let at = record::Record::decode(self.head(&path).first()?)?.at;
            Some((path, at))
        };
        logs.push(files.into_iter().filter_map(begun).collect());
        let mut old = Vec::new();
        for log in logs {
            // Of one log, a later file never goes first, whatever somebody did to the clock.
            let mut next = i64::MAX;
            for (path, begun) in log.into_iter().rev() {
                // A link is not followed.
                let Some(data) = self.folder.status(&path).ok().filter(|data| data.is_file())
                else {
                    continue;
                };
                next = begun
                    .unwrap_or(data.st_mtime.saturating_mul(1_000_000))
                    .min(next);
                old.push(Old {
                    begun: next,
                    path,
                    size: u64::try_from(data.st_blocks).unwrap_or(0) * 512,
                });
            }
        }
        old.reverse();
        old.sort_by(|a, b| a.begun.cmp(&b.begun));
        Ok((old, others))
    }

    /// The logs that a rotation is for, each with how many files get the next number. Every file that would get one or
    /// go has to be of such a log: an error says which one is not.
    pub fn rows(&mut self) -> io::Result<Vec<(PathBuf, usize)>> {
        let mut rows = Vec::new();
        for family in self.families()? {
            // One without a message stays.
            let live = family.files.last().filter(|_| family.live);
            let Some(path) = live.filter(|path| self.head(path).len() > 1) else {
                continue;
            };
            let mut count = 0;
            loop {
                let old = numbered(path, count);
                let data = match self.folder.status(&old) {
                    // Only as far as there is no gap.
                    Err(e) if e.kind() == io::ErrorKind::NotFound && count > 0 => break,
                    data => data?,
                };
                if !data.is_file() || !is_log(&self.head(&old)) {
                    let text = format!("{} is not a log of this system", old.display());
                    return Err(io::Error::other(text));
                }
                if count == ARCHIVES {
                    break;
                }
                count += 1;
            }
            rows.push((path.clone(), count));
        }
        Ok(rows)
    }

    /// Has the logs of the services, of init, and of the kernel begin a new file each, or none of them if a file is in
    /// the way that is no log. The result is how many did.
    pub fn rotate(&mut self) -> io::Result<usize> {
        let rows = self.rows()?;
        for (path, count) in &rows {
            // The last one goes, as with blogd.
            for index in (0..*count).rev() {
                match self
                    .folder
                    .rename(&numbered(path, index), &numbered(path, index + 1))
                {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
            }
        }
        Ok(rows.len())
    }

    /// The first number of the newest file of the journal, which syslogd writes to if it runs.
    pub fn newest(&self) -> Option<u64> {
        let store = self.store.as_deref()?;
        self.numbers(store).ok()?.pop()
    }
}

/// An old file of a log.
fn numbered(path: &Path, index: usize) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    if index > 0 {
        name.push(format!(".{index}"));
    }
    name.into()
}
