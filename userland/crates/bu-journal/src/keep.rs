//! The files that are no longer written to: which there are, and how the others become such files. Who writes a log opens
//! its file for each line, so a new name for the file is all that a rotation needs. syslogd keeps the file of the journal
//! open, and begins the next one itself.
use crate::{line, record, Journal};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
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
            let begun = |path: &PathBuf| Some(line::mark(crate::head(path).get(1)?)?.0);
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
        let begun = |path: &PathBuf| record::Record::decode(crate::head(path).first()?)?.at;
        let files = files.into_iter().map(|first| self.path(first));
        logs.push(
            files
                .map(|path| (begun(&path), path))
                .map(|(at, path)| (path, at))
                .collect(),
        );
        let mut old = Vec::new();
        for log in logs {
            // Of one log, a later file never goes first, whatever somebody did to the clock.
            let mut next = i64::MAX;
            for (path, begun) in log.into_iter().rev() {
                // A link is not followed.
                let Some(data) = fs::symlink_metadata(&path)
                    .ok()
                    .filter(|data| data.is_file())
                else {
                    continue;
                };
                next = begun
                    .unwrap_or(data.mtime().saturating_mul(1_000_000))
                    .min(next);
                old.push(Old {
                    begun: next,
                    path,
                    size: data.blocks() * 512,
                });
            }
        }
        old.reverse();
        old.sort_by(|a, b| a.begun.cmp(&b.begun));
        Ok((old, others))
    }

    /// Has the logs of the services, of init, and of the kernel begin a new file each. The result is how many did.
    pub fn rotate(&mut self) -> io::Result<usize> {
        let mut count = 0;
        for family in self.families()? {
            let Some(path) = family.files.last().filter(|_| family.live) else {
                continue;
            };
            // One without a message stays.
            if crate::head(path).len() > 1 {
                shift(path)?;
                count += 1;
            }
        }
        Ok(count)
    }

    /// The first number of the newest file of the journal, which syslogd writes to if it runs.
    pub fn newest(&self) -> Option<u64> {
        let store = self.store.as_deref()?;
        record::files(store).ok()?.pop()
    }
}

/// Gives a log the name `NAME.1`, and each old one the next number. The last one goes, as with blogd.
fn shift(path: &Path) -> io::Result<()> {
    let numbered = |index: usize| {
        let mut name = path.as_os_str().to_owned();
        if index > 0 {
            name.push(format!(".{index}"));
        }
        PathBuf::from(name)
    };
    // Only as far as there is no gap.
    let there = |index: &usize| fs::symlink_metadata(numbered(*index)).is_ok();
    let end = (1..ARCHIVES)
        .find(|index| !there(index))
        .unwrap_or(ARCHIVES);
    for index in (0..end).rev() {
        match fs::rename(numbered(index), numbered(index + 1)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}
