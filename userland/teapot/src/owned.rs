//! The names that the server puts in the file system for as long as it runs: those of its Unix
//! sockets, and that of its pid file. Each goes away with the last configuration that has it, so
//! that a reload that fails leaves none behind, and takes none that is still in use.
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

/// Whether this is the process that takes the names away.
static IS_OWNER: AtomicBool = AtomicBool::new(true);

/// Leave all names to another process. A worker does, and what a daemon leaves behind.
pub fn disown() {
    IS_OWNER.store(false, Relaxed);
}

pub struct Owned {
    path: PathBuf,
    id: Id,
}
impl Owned {
    /// Take over what is at a path now.
    pub fn new(path: &Path) -> io::Result<Self> {
        Ok(Self {
            path: path.into(),
            id: id(path)?,
        })
    }
}
/// What a file is, whatever its name: its device, and its number there.
pub type Id = (u64, u64);
pub fn id_of(found: &fs::Metadata) -> Id {
    (found.dev(), found.ino())
}
/// What a path names now.
pub fn id(path: &Path) -> io::Result<Id> {
    Ok(id_of(&fs::symlink_metadata(path)?))
}
impl Drop for Owned {
    fn drop(&mut self) {
        // Somebody else may have put another file there meanwhile.
        if IS_OWNER.load(Relaxed) && id(&self.path).is_ok_and(|id| id == self.id) {
            let _ = fs::remove_file(&self.path);
        }
    }
}
