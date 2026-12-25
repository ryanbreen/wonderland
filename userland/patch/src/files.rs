//! The files that no backup and no reject file may replace: those that the patch names, and
//! those that this run has read or written. Two names can be one file in many ways, as with
//! a link above it, another case, or an accent in one character or in two. So a file is known
//! by the number that the file system gives it. A name that is free is made first, by a call
//! that fails if it has a file, and then has a number too.
use crate::invalid;
use crate::later::make_parent;
use crate::write::{contents, publish, stage, write_output, Look};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};

pub(crate) type Id = (u64, u64);
pub(crate) fn id_of(meta: &fs::Metadata) -> Id {
    (meta.dev(), meta.ino())
}
/// The file that a name holds, without following a link.
pub(crate) fn id(path: &Path) -> Option<Id> {
    path.symlink_metadata().ok().as_ref().map(id_of)
}

#[derive(Default)]
pub(crate) struct Files {
    /// The files that the patch names, and those that were read or written.
    taken: HashSet<Id>,
    /// The backups that this run made, each with the file whose text it has.
    backups: HashMap<Id, PathBuf>,
    rejects: Vec<Reject>,
}
/// A file for rejects, whose place is held until the end of the run.
struct Reject {
    path: PathBuf,
    id: Id,
    /// Whether the option -r gives the name.
    chosen: bool,
    /// Whether this run made the file, so that it is empty.
    made: bool,
    /// The name that a message gave.
    said: PathBuf,
    text: Vec<u8>,
}
/// Whether a file has text to lose, as a device has not.
fn has_text(meta: &fs::Metadata) -> bool {
    meta.is_file() || meta.is_symlink()
}
fn in_the_way(path: &Path) -> io::Error {
    let why = "which this patch names, reads, or writes";
    invalid(format!("Can't save rejects to {}, {why}", path.display()))
}
impl Files {
    /// Let nothing replace the file at `path`, or the one that a link there leads to.
    pub fn take(&mut self, path: &Path) {
        for meta in [path.symlink_metadata(), path.metadata()] {
            self.take_file(meta);
        }
    }
    pub fn take_file(&mut self, meta: io::Result<fs::Metadata>) {
        if let Some(meta) = meta.ok().filter(has_text) {
            self.taken.insert(id_of(&meta));
        }
    }
    /// The number of a new file can be that of one that is gone.
    fn forget(&mut self, id: Id) {
        self.taken.remove(&id);
        self.backups.remove(&id);
    }
    pub fn add_backup(&mut self, path: &Path, of: PathBuf) {
        if let Some(id) = id(path) {
            self.forget(id);
            self.backups.insert(id, of);
        }
    }
    /// The file whose text the backup at `path` has, if this run made it.
    pub fn backup_of(&self, path: &Path) -> Option<&Path> {
        self.backups.get(&id(path)?).map(PathBuf::as_path)
    }
    fn reject_at(&self, id: Id) -> Option<usize> {
        self.rejects.iter().position(|r| r.id == id)
    }
    /// Whether this run made the file at `path` for a backup or for rejects. For the patch,
    /// it is not there.
    pub fn made(&self, path: &Path) -> bool {
        id(path).is_some_and(|id| self.backups.contains_key(&id) || self.reject_at(id).is_some())
    }
    /// Whether a new backup may have the name `path`.
    pub fn allows(&self, path: &Path) -> bool {
        !self.made(path) && id(path).is_none_or(|id| !self.taken.contains(&id))
    }
    /// The patch writes a file at `path`. A backup or a reject file of ours that has the name
    /// gets another one.
    pub fn clear(&mut self, path: &Path) -> io::Result<()> {
        let there = path.symlink_metadata().ok().filter(has_text);
        let Some(id) = there.as_ref().map(id_of) else {
            return Ok(());
        };
        if let Some(of) = self.backups.get(&id).cloned() {
            for place in numbered(&of)? {
                let (text, kind) = contents(path)?;
                match stage(&place, &text, Look::of(path, kind)?) {
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    result => result?,
                }
                fs::remove_file(path)?;
                self.backups.remove(&id);
                self.add_backup(&place, of);
                break;
            }
        } else if let Some(n) = self.reject_at(id) {
            if self.rejects[n].chosen {
                return Err(in_the_way(&self.rejects[n].path));
            }
            let old = self.rejects.remove(n);
            if old.made {
                fs::remove_file(path)?;
            }
            let new = self.hold(longer(old.path), false, path)?;
            self.rejects[new].text = old.text;
            self.rejects[new].said = old.said;
        }
        Ok(())
    }
    /// Hold a place for the rejects of `target` until the end of the run. Return its number.
    pub fn hold(&mut self, mut path: PathBuf, chosen: bool, target: &Path) -> io::Result<usize> {
        if !chosen {
            make_parent(&path)?;
        }
        loop {
            let made = match fs::File::create_new(&path) {
                Ok(_) => true,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
                Err(e) => return Err(e),
            };
            let id = id_of(&path.symlink_metadata()?);
            if made {
                self.forget(id);
            }
            // One file takes the rejects of every patch for it.
            let held = self.reject_at(id);
            if let Some(n) = held.filter(|&n| self.rejects[n].path == path) {
                return Ok(n);
            }
            // The place of a target that is missing is not free either.
            let target_there = target.symlink_metadata().is_ok_and(|m| id_of(&m) == id);
            if held.is_none() && !target_there && self.allows(&path) {
                self.rejects.push(Reject {
                    said: path.clone(),
                    path,
                    id,
                    chosen,
                    made,
                    text: vec![],
                });
                return Ok(self.rejects.len() - 1);
            }
            if made {
                fs::remove_file(&path)?;
            }
            if chosen {
                return Err(in_the_way(&path));
            }
            path = longer(path);
        }
    }
    pub fn reject(&mut self, n: usize) -> (&Path, &mut Vec<u8>) {
        let reject = &mut self.rejects[n];
        (&reject.path, &mut reject.text)
    }
    /// A message has given the name `said` for the reject file `n`.
    pub fn announce(&mut self, n: usize, said: PathBuf) {
        self.rejects[n].said = said;
    }
    /// Write the rejects. `moved` gets the name that a message gave, and the present one, if
    /// they differ.
    pub fn write_rejects(
        &mut self,
        mut moved: impl FnMut(&Path, &Path) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut result = Ok(());
        for r in self.rejects.drain(..) {
            let written = if !r.chosen {
                publish(&r.path, &r.text)
            } else if r.path.is_symlink() {
                Err(io::Error::from_raw_os_error(bu_sys::errno::ELOOP))
            } else {
                write_output(&r.path, &r.text, false)
            };
            let written = written.map_err(|e| match r.chosen {
                true => crate::session::os_reason("create file", r.path.as_os_str(), &e),
                false => e,
            });
            result = result.and(written);
            if r.said != r.path {
                result = result.and(moved(&r.said, &r.path));
            }
        }
        result
    }
}
fn longer(path: PathBuf) -> PathBuf {
    let mut path = path.into_os_string();
    path.push(".rej");
    path.into()
}
/// Whether a directory can only not be listed. Files can still be made in it, also once a
/// change that waits has made it in the place of a file.
pub(crate) fn unlisted(e: &io::Error) -> bool {
    use io::ErrorKind::{NotADirectory, PermissionDenied};
    matches!(e.kind(), NotADirectory | PermissionDenied)
}
/// Whether `path` is a name that `numbered` can give for `of`.
pub(crate) fn is_numbered(path: &Path, of: &Path) -> bool {
    let bytes = |path: &Path| path.file_name().unwrap_or_default().as_bytes().to_owned();
    let (name, of) = (bytes(path), bytes(of));
    let number = name.strip_prefix(&of[..]);
    let number = number.and_then(|n| n.strip_prefix(b".~")?.strip_suffix(b"~"));
    number.is_some_and(|n| !n.is_empty() && n.iter().all(u8::is_ascii_digit))
}
/// The names for backups of `path` with a number, from the first free one on.
pub(crate) fn numbered(path: &Path) -> io::Result<impl Iterator<Item = PathBuf>> {
    let first = match bu_copy::Backup::Numbered.name(path) {
        Err(e) if unlisted(&e) => PathBuf::new(),
        first => first?.unwrap_or_default(),
    };
    let text = first.to_string_lossy();
    let digits = text.trim_end_matches('~').rsplit('~').next();
    let number: u64 = digits.and_then(|n| n.parse().ok()).unwrap_or(1);
    let base = path.file_name().unwrap_or_default().to_owned();
    let path = path.to_owned();
    Ok((number..).map(move |n| {
        let mut name = base.clone();
        name.push(format!(".~{n}~"));
        path.with_file_name(name)
    }))
}
