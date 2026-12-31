//! The options undofile and undodir: the changes of a text stay from one session to the next.
//! Vim's reference manual, persistent-undo.
use super::{
    access::{closed, pass_access, Heir},
    files::expanded,
    recovery::{folders, opened, remove_own},
    Editor,
};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{Read, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};

// Private format v1: signature, SHA-256 of the text with a newline after each line, SHA-256 of
// the rest, then what `Buffer::kept_changes` gives. The name is not the one that Vim uses, so
// that neither editor takes away what the other one keeps.
const MAGIC: &[u8] = b"Wonderland vi undo 1\n";
const SUM: usize = 32;
const HEAD: usize = MAGIC.len() + 2 * SUM;
const ENDING: &[u8] = b".vi.un~";

fn sum(data: &[u8]) -> Vec<u8> {
    bu_hash::new("sha256", None).map_or_else(Vec::new, |mut sum| {
        sum.update(data);
        sum.finish()
    })
}

/// A file that has the changes of some text.
fn is_ours(file: &mut File) -> bool {
    let mut start = [0; MAGIC.len()];
    file.metadata().is_ok_and(|data| data.is_file())
        && file.read_exact(&mut start).is_ok()
        && start == MAGIC
}

/// Of a longer file only this much is read, so that its changes do not count.
const MOST: u64 = 1 << 28;

/// Write the changes to a file that only those can read who can read the text.
fn write(to: &Path, text: &Path, parts: [&[u8]; 4]) -> std::io::Result<()> {
    if fs::symlink_metadata(to).is_ok() {
        let mut old = opened(to)?;
        if !is_ours(&mut old) {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        remove_own(&old, to);
    }
    let mut file = closed(to)?;
    let result = (|| {
        for part in parts {
            file.write_all(part)?;
        }
        pass_access(text, &fs::metadata(text)?, &file, Heir::Copy).map(|_| ())
    })();
    if result.is_err() {
        remove_own(&file, to);
    }
    result
}

impl Editor {
    /// The names that the changes of a file can have, the first folder of undodir first, with
    /// the file itself.
    fn changes_names(&self, name: &[u8]) -> (PathBuf, Vec<PathBuf>) {
        let path = Path::new(OsStr::from_bytes(name));
        // Each name that leads to the file has the same changes.
        let path = path.canonicalize().unwrap_or(path.to_path_buf());
        let part = |&b: &u8| if b == b'/' { b'%' } else { b };
        let whole: Vec<u8> = path.as_os_str().as_bytes().iter().map(part).collect();
        let last = path.file_name().unwrap_or_default().as_bytes();
        let names = folders(self.value("undodir")).into_iter().map(|folder| {
            if folder == b"." {
                let name = [b".", last, ENDING].concat();
                return path.with_file_name(OsStr::from_bytes(&name));
            }
            let name = [&whole[..], ENDING].concat();
            Path::new(OsStr::from_bytes(&expanded(&folder))).join(OsStr::from_bytes(&name))
        });
        let names = names.collect();
        (path, names)
    }
    /// The name of the file that keeps the changes of another one: undofile().
    pub(crate) fn name_of_changes(&self, name: &[u8]) -> Vec<u8> {
        let (_, names) = self.changes_names(&super::absolute(name));
        let there = |name: &&PathBuf| name.parent().is_some_and(Path::is_dir);
        let first = names.iter().find(there).or(names.first());
        first.map_or(Vec::new(), |name| name.as_os_str().as_bytes().to_vec())
    }
    /// The file has the text now, so its changes are kept too. Measured: a folder that is not
    /// there is no error.
    pub(crate) fn write_changes(&mut self, name: &[u8]) {
        if !self.options.ex || !self.flag("undofile") {
            return;
        }
        let Some(changes) = self.buffer.kept_changes() else {
            return;
        };
        let (path, names) = self.changes_names(name);
        let there = |name: &&PathBuf| name.parent().is_some_and(Path::is_dir);
        if let Some(to) = names.iter().find(there) {
            let text = sum(&self.buffer.bytes());
            let _ = write(to, &path, [MAGIC, &text, &sum(&changes), &changes]);
        }
    }
    /// The changes of a file that was read, if it is still the text that they lead to. Others
    /// than its owner, and than who edits it, cannot say what its changes were.
    pub(crate) fn read_changes(&mut self, name: &[u8]) {
        if !self.options.ex || name.is_empty() || !self.flag("undofile") {
            return;
        }
        let (path, names) = self.changes_names(name);
        let found = names.iter().find_map(|name| opened(name).ok());
        let Some((mut file, owner)) = found.zip(path.metadata().ok()) else {
            return;
        };
        let trusted = [owner.uid(), bu_sys::user_ids().0];
        let mut data = Vec::new();
        if file
            .metadata()
            .is_ok_and(|own| trusted.contains(&own.uid()))
            && is_ours(&mut file)
            && file.take(MOST).read_to_end(&mut data).is_ok()
            && data.len() + MAGIC.len() >= HEAD
        {
            let (sums, changes) = data.split_at(2 * SUM);
            if sums[..SUM] == sum(&self.buffer.bytes()) && sums[SUM..] == sum(changes) {
                self.buffer.with_changes(changes);
            }
        }
    }
}
