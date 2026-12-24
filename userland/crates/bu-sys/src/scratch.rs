//! Files that an error, or a signal that ends the program, removes again.
use super::{
    set_disposition,
    signal::{sigaction, Sigaction, SIG_DFL, SIG_IGN},
    Handler,
};
use std::cell::UnsafeCell;
use std::ffi::{c_char, CString};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::{
    ffi::OsStrExt,
    fs::{MetadataExt, OpenOptionsExt},
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};
use std::sync::Mutex;

extern "C" {
    fn unlink(path: *const c_char) -> i32;
    fn raise(sig: i32) -> i32;
}

const IDLE: i32 = 0;
const EDITING: i32 = -1;
// Positive values are pending signals. A handler interrupting create_new
// must wait for the result: the path might belong to someone else.
static STATE: AtomicI32 = AtomicI32::new(IDLE);
static OWNER: AtomicU32 = AtomicU32::new(0);
static INSTALLED: Mutex<bool> = Mutex::new(false);

/// A file to remove. Another program can have put its own file at the path
/// meanwhile, and that one stays.
struct Held {
    path: CString,
    /// The device and inode.
    id: (u64, u64),
    /// The time of the last change and the length, once no descriptor holds the
    /// file. From then on a new file can get the same inode.
    settled: Option<(i64, i64, i64)>,
}
impl Held {
    /// This allocates nothing, because the signal handler calls it.
    fn in_place(&self) -> bool {
        crate::Entry::status_of(&self.path).is_ok_and(|now| {
            (now.st_dev, now.st_ino) == self.id
                && self.settled.is_none_or(|settled| settled == state(&now))
        })
    }
}
fn state(status: &crate::Status) -> (i64, i64, i64) {
    (status.st_mtime, status.st_mtime_nsec, status.st_size)
}
fn identity(file: &File) -> io::Result<(u64, u64)> {
    file.metadata().map(|m| (m.dev(), m.ino()))
}

struct Paths(UnsafeCell<Vec<Held>>);
// SAFETY: writers serialize with INSTALLED and hold EDITING throughout
// mutation. Only the handler that takes IDLE can read the vector, so no
// access overlaps a write. Std's locks are not documented as
// async-signal-safe, so a Mutex cannot serve the handler.
unsafe impl Sync for Paths {}
static PATHS: Paths = Paths(UnsafeCell::new(Vec::new()));

extern "C" fn terminate(sig: i32) {
    if STATE.swap(sig, Ordering::AcqRel) != IDLE {
        return;
    }
    // A compressor between fork and exec inherits the handler, but must not
    // remove its parent's runs.
    if std::process::id() == OWNER.load(Ordering::Relaxed) {
        // SAFETY: taking IDLE excludes an active editor. While STATE is
        // positive, edit returns Interrupted before touching PATHS.
        // A std lock is not documented as async-signal-safe.
        for held in unsafe { &*PATHS.0.get() } {
            if held.in_place() {
                // SAFETY: unlink(2) only reads the terminated string, which the
                // frozen vector keeps alive. Std's remove_file can allocate,
                // which a signal handler must not do.
                unsafe { unlink(held.path.as_ptr()) };
            }
        }
    }
    let _ = set_disposition(sig, SIG_DFL);
    // SAFETY: raise(3) takes one integer and is async-signal-safe. Std
    // cannot send a signal.
    unsafe { raise(sig) };
    // The signal is normally masked until this handler returns.
}

struct Edit;
impl Drop for Edit {
    fn drop(&mut self) {
        let pending = STATE.swap(IDLE, Ordering::AcqRel);
        if pending > 0 {
            terminate(pending);
        }
    }
}

fn edit<T>(action: impl FnOnce(&mut Vec<Held>) -> io::Result<T>) -> io::Result<T> {
    let mut installed = INSTALLED.lock().unwrap();
    if !*installed {
        OWNER.store(std::process::id(), Ordering::Relaxed);
        use super::signal::{SIGALRM, SIGHUP, SIGINT, SIGPIPE, SIGQUIT, SIGTERM, SIGXCPU, SIGXFSZ};
        for sig in [
            SIGHUP, SIGINT, SIGTERM, SIGQUIT, SIGALRM, SIGXCPU, SIGXFSZ, SIGPIPE,
        ] {
            // Preserve dispositions inherited from nohup or a background shell.
            let mut old = Sigaction::default();
            sigaction(sig, None, Some(&mut old))
                .map_err(|e| io::Error::other(crate::errno_name(&e)))?;
            if old.handler != SIG_IGN {
                set_disposition(sig, Handler::call(terminate))?;
            }
        }
        *installed = true;
    }
    STATE
        .compare_exchange(IDLE, EDITING, Ordering::AcqRel, Ordering::Acquire)
        .map_err(|_| io::Error::from(io::ErrorKind::Interrupted))?;
    let _edit = Edit;
    // SAFETY: the INSTALLED guard excludes other writers, and EDITING keeps
    // a handler from reading PATHS until Edit drops. A std lock is not
    // documented as async-signal-safe.
    action(unsafe { &mut *PATHS.0.get() })
}

pub struct ScratchFile(PathBuf);

impl ScratchFile {
    /// Install process-wide termination cleanup on first use. Only the
    /// creating process should own the guard or drop it after a fork.
    pub fn create(path: PathBuf) -> io::Result<(Self, File)> {
        Self::create_with_mode(path, 0o600)
    }

    /// Request creation permissions subject to the process umask.
    pub fn create_with_mode(path: PathBuf, mode: u32) -> io::Result<(Self, File)> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true).mode(mode);
        Self::register(path, |path| {
            let file = options.open(path)?;
            Ok((identity(&file)?, file))
        })
    }

    /// Create the file as `entry`, so that a change of a directory in its
    /// path cannot redirect it. Cleanup removes it by `path`.
    pub fn create_at(entry: &crate::Entry, path: PathBuf) -> io::Result<(Self, File)> {
        Self::register(path, |_| {
            let file = entry.create_new(0o600)?;
            Ok((identity(&file)?, file))
        })
    }

    /// Open `path` for writing as File::create does, whatever it holds. If it
    /// is a link, cleanup removes the link.
    pub fn overwrite(path: PathBuf) -> io::Result<(Self, File)> {
        // To open a FIFO can wait for its reader, and a signal must end that.
        let file = File::create(&path)?;
        Self::register(path, |path| {
            let name = std::fs::symlink_metadata(path)?;
            let id = if name.is_symlink() {
                (name.dev(), name.ino())
            } else {
                identity(&file)?
            };
            Ok((id, file))
        })
    }

    fn register(
        path: PathBuf,
        open: impl FnOnce(&Path) -> io::Result<((u64, u64), File)>,
    ) -> io::Result<(Self, File)> {
        let name = CString::new(path.as_os_str().as_bytes())?;
        edit(|paths| {
            let (id, file) = open(&path)?;
            paths.push(Held {
                path: name,
                id,
                settled: None,
            });
            Ok((Self(path), file))
        })
    }

    /// This program, or one that it ran, has put `file` at the path, and
    /// cleanup removes that one.
    pub fn adopt(&self, file: &File) -> io::Result<()> {
        let id = identity(file)?;
        edit(|paths| {
            if let Some(i) = self.position(paths) {
                paths[i].id = id;
            }
            Ok(())
        })
    }

    /// The file is closed, and nothing here writes to it again. One that is
    /// written later belongs to someone else, even if it gets the same inode.
    pub fn settle(&self) -> io::Result<()> {
        edit(|paths| {
            if let Some(i) = self.position(paths) {
                let held = &mut paths[i];
                let now = crate::Entry::status_of(&held.path);
                held.settled = now.ok().map(|now| state(&now)).or(held.settled);
            }
            Ok(())
        })
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The file is complete, and stays.
    pub fn keep(self) -> io::Result<()> {
        edit(|paths| {
            if let Some(i) = self.position(paths) {
                paths.swap_remove(i);
            }
            Ok(())
        })
    }

    /// Where the file is listed, if it is still to be removed. The newest is
    /// found first.
    fn position(&self, paths: &[Held]) -> Option<usize> {
        let name = self.0.as_os_str().as_bytes();
        paths.iter().rposition(|held| held.path.as_bytes() == name)
    }
}

impl Drop for ScratchFile {
    fn drop(&mut self) {
        let _ = edit(
            |paths| match self.position(paths).map(|i| paths.swap_remove(i)) {
                Some(held) if held.in_place() => std::fs::remove_file(&self.0),
                _ => Ok(()),
            },
        );
    }
}
