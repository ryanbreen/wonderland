//! Files that an error, or a signal that ends the program, removes again.
use super::{
    set_disposition,
    signal::{self, sigaction, Sigaction, SIG_DFL, SIG_IGN},
    Handler,
};
use std::cell::UnsafeCell;
use std::ffi::{c_char, CStr, CString};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::{
    ffi::{OsStrExt, OsStringExt},
    fs::{MetadataExt, OpenOptionsExt},
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

extern "C" {
    fn link(old: *const c_char, new: *const c_char) -> i32;
    fn rename(old: *const c_char, new: *const c_char) -> i32;
    fn unlink(path: *const c_char) -> i32;
    fn unlinkat(folder: i32, path: *const c_char, flags: i32) -> i32;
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
    /// A name beside it that nobody else uses.
    aside: CString,
    /// The device and inode.
    id: (u64, u64),
    /// The time of the last change and the length, once no descriptor holds the
    /// file. From then on a new file can get the same inode.
    settled: Option<(i64, i64, i64)>,
    /// Where the file was made, if it goes only from there.
    place: Option<Place>,
}
/// A folder that stays the same one, whatever this process gets mounted at its path.
struct Place {
    folder: File,
    name: CString,
    /// The file. No other one gets its inode while it is open.
    _file: File,
}
impl Held {
    fn is_at(&self, path: &CStr) -> bool {
        crate::Entry::status_of(path).is_ok_and(|now| {
            (now.st_dev, now.st_ino) == self.id
                && self.settled.is_none_or(|settled| settled == state(&now))
        })
    }

    /// Remove the file if it is still ours. The signal handler calls this, so it
    /// allocates nothing.
    fn remove(&self) -> io::Result<()> {
        if let Some(Place { folder, name, .. }) = &self.place {
            let now = crate::Entry::status_in(folder, name);
            if now.is_ok_and(|now| (now.st_dev, now.st_ino) == self.id) {
                // SAFETY: unlinkat(2) only reads the terminated string that self owns, and self holds
                // the folder open.
                return checked(unsafe { unlinkat(folder.as_raw_fd(), name.as_ptr(), 0) });
            }
            return Ok(());
        }
        if self.is_at(&self.path) {
            return self.withdraw();
        }
        Ok(())
    }

    /// No call removes a file only if it is a certain one. So give it the name that
    /// nobody else uses, look again, and put it back if another program has just
    /// replaced ours.
    fn withdraw(&self) -> io::Result<()> {
        let (path, aside) = (self.path.as_ptr(), self.aside.as_ptr());
        // SAFETY: rename(2), and link(2) and unlink(2) below, only read the terminated strings
        // that self owns.
        checked(unsafe { rename(path, aside) })?;
        if self.is_at(&self.aside) {
            // SAFETY: as above.
            return checked(unsafe { unlink(aside) });
        }
        // Do not replace what came to the path since. link(2) can follow a symbolic
        // link, and some file systems have no hard links.
        let plain = crate::Entry::status_of(&self.aside).is_ok_and(|now| now.is_file());
        if plain {
            // SAFETY: as above.
            match checked(unsafe { link(aside, path) }) {
                // SAFETY: as above.
                Ok(()) => return checked(unsafe { unlink(aside) }),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(e),
                Err(_) => {}
            }
        }
        // SAFETY: as above.
        checked(unsafe { rename(aside, path) })
    }
}
fn checked(status: i32) -> io::Result<()> {
    match status {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}
fn state(status: &crate::Status) -> (i64, i64, i64) {
    (status.st_mtime, status.st_mtime_nsec, status.st_size)
}
fn identity(file: &File) -> io::Result<(u64, u64)> {
    file.metadata().map(|m| (m.dev(), m.ino()))
}

struct Paths(UnsafeCell<Vec<Held>>);
// SAFETY: writers serialize with INSTALLED and hold EDITING throughout mutation. Only the
// handler that takes IDLE can read the vector, so no access overlaps a write.
unsafe impl Sync for Paths {}
static PATHS: Paths = Paths(UnsafeCell::new(Vec::new()));

extern "C" fn terminate(sig: i32) {
    if STATE.swap(sig, Ordering::AcqRel) != IDLE {
        if FAULTS.contains(&sig) {
            // The instruction would fail again, for ever.
            let _ = set_disposition(sig, SIG_DFL);
        }
        return;
    }
    // A compressor between fork and exec inherits the handler, but must not
    // remove its parent's runs.
    if std::process::id() == OWNER.load(Ordering::Relaxed) {
        // SAFETY: taking IDLE excludes an active editor. While STATE is
        // positive, edit returns Interrupted before touching PATHS.
        // A std lock is not documented as async-signal-safe.
        for held in unsafe { &*PATHS.0.get() } {
            let _ = held.remove();
        }
    }
    let _ = set_disposition(sig, SIG_DFL);
    // raise(3) is async-signal-safe.
    crate::numbers::raise(sig);
    // The signal is normally masked until this handler returns.
}

/// The signals of an instruction that fails.
const FAULTS: [i32; 5] = [
    signal::SIGSEGV,
    signal::SIGBUS,
    signal::SIGILL,
    signal::SIGFPE,
    signal::SIGTRAP,
];
/// Those that do not end a program that says nothing about them, or that nobody can catch.
const HARMLESS: &[i32] = &[
    signal::SIGKILL,
    signal::SIGSTOP,
    signal::SIGCHLD,
    signal::SIGCONT,
    signal::SIGTSTP,
    signal::SIGTTIN,
    signal::SIGTTOU,
    signal::SIGURG,
    signal::SIGWINCH,
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    signal::SIGINFO,
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    signal::SIGIO,
];
/// Have each other signal that would end this process clean up first, too.
fn guard_to_the_end() {
    let more = signal::real_time();
    // The C library keeps those between the two ranges for itself.
    for sig in (1..32).chain(more) {
        let mut old = Sigaction::default();
        if HARMLESS.contains(&sig) || sigaction(sig, None, Some(&mut old)).is_err() {
            continue;
        }
        // Rust's own handlers of two faults only tell of a stack that is too small.
        if old.handler == SIG_DFL || FAULTS.contains(&sig) && old.handler != SIG_IGN {
            let next = Sigaction {
                handler: Handler::call(terminate),
                // A stack for signals stays in use.
                flags: old.flags | signal::SA_RESTART,
                ..Sigaction::default()
            };
            let _ = sigaction(sig, Some(&next), None);
        }
    }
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

/// Write a file under a name that nobody can guess, and then put it at `path`, so that no
/// half of it is ever there.
pub fn replace_file(
    path: &Path,
    mode: u32,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let mut start = path.file_name().unwrap_or_default().to_owned();
    start.push(".");
    let folder = path.parent().unwrap_or(Path::new(""));
    let (scratch, mut file) = ScratchFile::random(folder, &start, "", mode)?;
    write(&mut file)?;
    std::fs::rename(scratch.path(), path)?;
    // Nothing of ours is at the old name.
    scratch.keep()
}

pub struct ScratchFile(PathBuf);

/// The longest name of a file, in bytes.
const NAME: usize = 255;

impl ScratchFile {
    /// Create a file in `folder` whose name has 16 random digits between `start` and `end`.
    /// Of a long `start`, only the beginning fits.
    pub fn random(
        folder: &Path,
        start: &std::ffi::OsStr,
        end: &str,
        mode: u32,
    ) -> io::Result<(Self, File)> {
        let start = start.as_bytes();
        let mut room = start.len().min(NAME.saturating_sub(16 + end.len()));
        // Some file systems refuse half of a character.
        while start.get(room).is_some_and(|b| b & 0xc0 == 0x80) {
            room -= 1;
        }
        let start = std::ffi::OsStr::from_bytes(&start[..room]);
        loop {
            let mut random = [0; 8];
            crate::random_bytes(&mut random)?;
            let mut name = start.to_owned();
            name.push(format!("{:016x}{end}", u64::from_ne_bytes(random)));
            match Self::create_with_mode(folder.join(name), mode) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                result => return result,
            }
        }
    }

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

    /// Create a file that goes in each way in which this process can end, except SIGKILL. It goes from
    /// the folder in which it was made, whatever is at the path by then. What another program puts in its
    /// place stays.
    pub fn to_the_end(path: PathBuf) -> io::Result<(Self, File)> {
        let parent = path.parent().filter(|parent| *parent != Path::new(""));
        let folder = File::open(parent.unwrap_or(Path::new(".")))?;
        let name = CString::new(path.file_name().unwrap_or_default().as_bytes())?;
        // The usual signals come first, so that this one adds the others.
        edit(|_| Ok(()))?;
        guard_to_the_end();
        let (this, file) = Self::create(path)?;
        let own = file.try_clone()?;
        edit(|paths| {
            if let Some(i) = this.position(paths) {
                paths[i].place = Some(Place { folder, name, _file: own });
            }
            Ok(())
        })?;
        Ok((this, file))
    }

    /// Put the file of `other`, which is in the same folder, in the place of this one. From then on it
    /// is the one that goes.
    pub fn replace_with(&self, other: Self) -> io::Result<()> {
        // One step, so that no signal finds the new file here and the old one on the list.
        edit(|paths| {
            let (Some(i), Some(from)) = (self.position(paths), other.position(paths)) else {
                return Err(io::ErrorKind::NotFound.into());
            };
            let file = File::open(&other.0)?;
            let id = identity(&file)?;
            if let Some(place) = &paths[i].place {
                let status = |file: &File| crate::Entry::status_in(file, c".");
                let made = status(&place.folder)?;
                let parent = self.0.parent().filter(|parent| *parent != Path::new(""));
                let here = std::fs::metadata(parent.unwrap_or(Path::new(".")))?;
                if (here.dev(), here.ino()) != (made.st_dev, made.st_ino) || id != paths[from].id {
                    return Err(io::Error::other("another folder is at the path"));
                }
            }
            std::fs::rename(&other.0, &self.0)?;
            paths[i].id = id;
            if let Some(place) = &mut paths[i].place {
                place._file = file;
            }
            paths.swap_remove(from);
            Ok(())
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
        // To open a FIFO can wait for its reader, and a signal must end that. A plain file is
        // made while a signal waits, so that none is left behind before it is on the list.
        let waits = std::fs::metadata(&path).is_ok_and(|there| !there.is_file());
        let early = waits.then(|| File::create(&path)).transpose()?;
        Self::register(path, |path| {
            let file = early.map_or_else(|| File::create(path), Ok)?;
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
        // The process, the time, and a count make the name its own. Random bytes would
        // need /dev/urandom, which a small root directory may not have.
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let (process, count) = (std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let aside = format!(".removed-{process:x}-{:x}-{count:x}", time.as_nanos());
        let aside = path.with_file_name(aside);
        let aside = CString::new(aside.into_os_string().into_vec())?;
        edit(|paths| {
            let (id, file) = open(&path)?;
            paths.push(Held {
                path: name,
                aside,
                id,
                settled: None,
                place: None,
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
                Some(held) => held.remove(),
                None => Ok(()),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_long_name_has_room_for_the_digits() {
        for name in [
            "a".repeat(NAME),
            format!("{}é", "a".repeat(237)),
            "é".repeat(127),
        ] {
            let path = std::env::temp_dir().join(name);
            replace_file(&path, 0o600, |file| io::Write::write_all(file, b"x")).unwrap();
            assert_eq!(fs::read(&path).unwrap(), b"x");
            fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn a_file_that_replaced_ours_goes_back() {
        let dir = std::env::temp_dir().join(format!("bu-withdraw-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let name = |name: &str| CString::new(dir.join(name).into_os_string().into_vec()).unwrap();
        let ours = File::create(dir.join("ours")).unwrap();
        let held = Held {
            path: name("path"),
            aside: name("aside"),
            id: identity(&ours).unwrap(),
            settled: None,
            place: None,
        };
        let names = || {
            let mut names: Vec<_> = fs::read_dir(&dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        // Another program replaces the file after the first look.
        fs::write(dir.join("path"), "theirs").unwrap();
        held.withdraw().unwrap();
        assert_eq!(fs::read(dir.join("path")).unwrap(), b"theirs");
        fs::remove_file(dir.join("path")).unwrap();
        std::os::unix::fs::symlink("ours", dir.join("path")).unwrap();
        held.withdraw().unwrap();
        assert!(dir.join("path").is_symlink());
        assert_eq!(names(), ["ours", "path"]);
        fs::rename(dir.join("ours"), dir.join("path")).unwrap();
        held.withdraw().unwrap();
        assert!(names().is_empty());
        fs::remove_dir(dir).unwrap();
    }
}
