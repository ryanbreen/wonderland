//! The sessions of a user begin and end one after the other where the first one makes a folder and the
//! last one takes it away. Each user has a lock of their own, in a folder that only root can enter, and
//! nobody waits for it without an end.
use bu_sys::process::flock;
use std::{
    fs::{self, DirBuilder, File, OpenOptions, Permissions},
    io,
    os::{
        fd::AsFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::Path,
    time::{Duration, Instant},
};

/// How long a session waits for another one of its user that begins or ends.
pub const PATIENCE: Duration = Duration::from_secs(15);

/// Operations of flock(2).
pub const SHARED: i32 = 1;
pub const EXCLUSIVE: i32 = 2;
pub const AT_ONCE: i32 = 4;

/// Make a folder that is root's, unless it is there. No link counts as one.
pub fn own_folder(path: &Path, mode: u32) -> io::Result<()> {
    match DirBuilder::new().mode(mode).create(path) {
        // The mask of the process does not count for it.
        Ok(()) => return fs::set_permissions(path, Permissions::from_mode(mode)),
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        Err(_) => {}
    }
    let about = path.symlink_metadata()?;
    // Others could have put something into a folder where only root may look.
    let was_open = mode & 0o077 == 0 && about.mode() & 0o022 != 0;
    if !about.is_dir() || about.uid() != bu_sys::user_ids().1 || was_open {
        return Err(io::Error::other(format!("{} is not root's own", path.display())));
    }
    match about.mode() & 0o7777 == mode {
        true => Ok(()),
        false => fs::set_permissions(path, Permissions::from_mode(mode)),
    }
}

/// Open a file of the folder of the locks.
pub fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(path)
}

/// Whether the lock is free, and ours now.
pub fn takes(file: &File, how: i32) -> io::Result<bool> {
    match flock(file.as_fd(), how | AT_ONCE) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(false),
        Err(error) => Err(error),
    }
}

/// Wait until no other session of the user begins or ends, but no longer than this. The error is
/// `TimedOut` then.
pub fn take(folder: &Path, uid: u32, patience: Duration) -> io::Result<File> {
    own_folder(folder, 0o700)?;
    let file = open(&folder.join(format!("{uid}.lock")))?;
    let end = Instant::now() + patience;
    while !takes(&file, EXCLUSIVE)? {
        if Instant::now() > end {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "another session does not let go of it"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(file)
}
