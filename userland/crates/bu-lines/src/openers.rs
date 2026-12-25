//! Who else has a file open. Each editor keeps an empty file, locked as long as it has the
//! file open, in the folder of the copies for -r. Its name has the process and a number made
//! from the name of the file, so that nobody else reads that name there.
use super::{
    recovery::{key, opened, remove_own, PREFIX},
    Editor, Result,
};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions, TryLockError},
    hash::{DefaultHasher, Hash, Hasher},
    io::Read,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

/// What another editor does, or did, with the file that is edited here.
#[derive(Debug, PartialEq)]
pub struct Opener {
    pub process: u32,
    /// Whether it still has the file open, or else ended without saving its edits.
    pub running: bool,
    pub modified: bool,
    /// The copy of the edits, if they were not saved.
    copy: Option<PathBuf>,
}

/// The locked file that says that this editor has a file open.
pub(crate) struct Marker {
    file: File,
    path: PathBuf,
}

impl Drop for Marker {
    fn drop(&mut self) {
        remove_own(&self.file, &self.path);
    }
}

/// What comes after the prefix of the copies and before the process.
const KIND: &str = "open-";

/// The number that stands for a file, by whichever name it is opened.
fn number_of(name: &[u8]) -> Result<u64> {
    let whole = match Path::new(OsStr::from_bytes(name)).canonicalize() {
        Ok(path) => path.into_os_string().as_bytes().to_vec(),
        Err(_) => key(name)?,
    };
    let mut hasher = DefaultHasher::new();
    whole.hash(&mut hasher);
    Ok(hasher.finish())
}

/// The number and the process in the name of a marker.
fn parts(name: &OsStr) -> Option<(u64, u32)> {
    let rest = name.to_str()?.strip_prefix(PREFIX)?.strip_prefix(KIND)?;
    let (number, process) = rest.split_once('-')?;
    let number = u64::from_str_radix(number, 16).ok()?;
    Some((number, process.parse().ok()?))
}

fn is_alive(process: u32) -> bool {
    let sent = i32::try_from(process).map(|process| bu_sys::process::kill(process, 0));
    // The process of another user is there, though it takes no signal.
    let denied = |error: &std::io::Error| error.kind() == std::io::ErrorKind::PermissionDenied;
    sent.is_ok_and(|sent| sent.as_ref().err().is_none_or(denied))
}

/// Whether the editor that made a marker still has it. One that an editor left behind when it
/// was killed goes away.
fn is_held(path: &Path, process: u32) -> bool {
    let Ok(file) = opened(path) else {
        return false;
    };
    let Ok(meta) = file.metadata() else {
        return false;
    };
    let held = match file.try_lock_shared() {
        _ if !meta.is_file() => false,
        Ok(()) => false,
        Err(TryLockError::WouldBlock) => true,
        // This file system has no locks.
        Err(TryLockError::Error(_)) => is_alive(process),
    };
    if !held && meta.uid() == bu_sys::user_ids().0 && !is_alive(process) {
        remove_own(&file, path);
    }
    held
}

impl Editor {
    /// Whether another editor matters for the file that is edited.
    fn is_shared(&self) -> bool {
        self.options.ex
            && !self.options.script
            && !self.options.readonly
            && !self.name.is_empty()
            && self.flag("swapfile")
    }

    /// Say to other editors that this one has the file open.
    pub(crate) fn mark_open(&mut self) {
        if self.recovery.marked == self.name || !self.is_shared() {
            return;
        }
        self.recovery.marked.clone_from(&self.name);
        self.recovery.marker = None;
        let Ok(number) = number_of(&self.name) else {
            return;
        };
        let name = format!("{PREFIX}{KIND}{number:016x}-{}", std::process::id());
        let mut folders = self.recovery_folders(&self.name).into_iter();
        self.recovery.marker = folders.find_map(|dir| {
            let path = dir.join(&name);
            let mut options = OpenOptions::new();
            options.write(true).create_new(true).mode(0o644);
            let marker = Marker {
                file: options.open(&path).ok()?,
                path,
            };
            match marker.file.try_lock() {
                Err(TryLockError::WouldBlock) => None,
                _ => Some(marker),
            }
        });
    }

    /// Take the markers away, because the program ends without its usual way out.
    pub fn unmark(&mut self) {
        self.recovery.marker = None;
        for other in &mut self.others {
            other.recovery.marker = None;
        }
    }

    /// Whether there is a question about the file that was read last, which the screen asks
    /// before anything else is done with the text.
    pub fn is_met(&mut self) -> bool {
        // Text that ex changed has no question, because an answer could lose the changes.
        if self.ask && std::mem::take(&mut self.recovery.fresh) && !self.buffer.modified() {
            self.recovery.opener = self.opener();
        }
        self.recovery.opener.is_some()
    }

    /// Who the question is about. That is told once.
    pub fn take_opener(&mut self) -> Option<Opener> {
        self.is_met();
        self.recovery.opener.take()
    }

    /// Whether another editor has the file open, or ended without saving what it did to it.
    fn opener(&self) -> Option<Opener> {
        if !self.is_shared() {
            return None;
        }
        let number = number_of(&self.name).ok()?;
        let own = std::process::id();
        let mut holders = Vec::new();
        for dir in self.recovery_folders(&self.name) {
            for entry in fs::read_dir(dir).ok()?.flatten() {
                match parts(&entry.file_name()) {
                    Some((other, process)) if process != own => {
                        if is_held(&entry.path(), process) && other == number {
                            holders.push(process);
                        }
                    }
                    _ => {}
                }
            }
        }
        let target = key(&self.name).ok()?;
        let mut copies: Vec<_> = self.records(&self.name).collect();
        copies.retain(|copy| copy.name == target && copy.process.is_some_and(|p| p != own));
        if let Some(&process) = holders.first() {
            return Some(Opener {
                process,
                running: true,
                modified: copies.iter().any(|copy| copy.process == Some(process)),
                copy: None,
            });
        }
        let mut last = copies.into_iter().max_by_key(|copy| copy.time)?;
        // The letter of the format comes before the text.
        let skipped = u64::from(last.formatted);
        let mut text = Vec::new();
        last.reader.read_to_end(&mut text).ok()?;
        let same = text.get(skipped as usize..) == Some(&self.buffer.bytes()[..]);
        (!same).then_some(Opener {
            process: last.process?,
            running: false,
            modified: true,
            copy: Some(last.path),
        })
    }

    /// Only read the file that is edited.
    pub fn protect(&mut self) {
        self.set_flag("readonly", true);
    }

    /// Delete the copy that a question was about. There can be older ones, with other edits,
    /// and each has its own question.
    pub fn delete_copy(&mut self, opener: &Opener) -> Result<()> {
        if let Some(copy) = &opener.copy {
            fs::remove_file(copy).map_err(|_| "Cannot delete the copy")?;
        }
        self.recovery.fresh = true;
        Ok(())
    }
}
