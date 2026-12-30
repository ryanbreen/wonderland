//! The exclusive flock(2) that wipefs, fdisk, sfdisk, and cfdisk take on a disk with --lock,
//! as sfdisk(8) describes it, so that others that take it too, such as udev, wait.
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Write},
    os::{
        fd::AsRawFd,
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    time::{Duration, Instant},
};

// As flock(1) passes them.
const EXCLUSIVE: i32 = 2;
const NONBLOCK: i32 = 4;
const UNLOCK: i32 = 8;

/// Lock FILE, which the user called NAME. OPTION is what --lock was given, if it was: its
/// mode, or none. Without the option, $LOCK_BLOCK_DEVICE has the mode. PROG tells on
/// standard error that it waits.
pub fn lock(file: &File, prog: &str, name: &OsStr, option: Option<Option<&OsStr>>) -> io::Result<()> {
    let variable = std::env::var_os("LOCK_BLOCK_DEVICE");
    let mode = match option {
        Some(mode) => mode.unwrap_or(OsStr::new("yes")),
        None => match &variable {
            Some(mode) => mode,
            None => return Ok(()),
        },
    };
    let waits = match mode.as_bytes() {
        b"yes" | b"1" => true,
        b"no" | b"0" => return Ok(()),
        b"nonblock" => false,
        _ => {
            let mode = mode.to_string_lossy();
            return Err(io::Error::other(format!("unsupported lock mode: {mode}")));
        }
    };
    let take = |how| bu_sys::launch::lock_number(file.as_raw_fd(), how);
    let taken = match take(EXCLUSIVE | NONBLOCK) {
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => e,
        done => return done,
    };
    let name = name.to_string_lossy();
    if !waits {
        return Err(io::Error::new(taken.kind(), format!("{name}: device already locked")));
    }
    let mut err = bu_sys::messages();
    write!(err, "{prog}: {name}: device already locked, waiting to get lock ... ")?;
    take(EXCLUSIVE)?;
    writeln!(err, "OK")
}

/// The same lock for as long as this lives.
pub struct Lock(Option<File>);
impl Drop for Lock {
    fn drop(&mut self) {
        if let Some(file) = &self.0 {
            let _ = bu_sys::launch::lock_number(file.as_raw_fd(), UNLOCK);
        }
    }
}

/// Lock FILE for the time of one change, and wait up to this long for whoever has the lock.
/// `None` means that it was not to be had. A system without this lock gives one that does
/// nothing.
pub fn lock_briefly(file: &File, most: Duration) -> io::Result<Option<Lock>> {
    let started = Instant::now();
    loop {
        match bu_sys::launch::lock_number(file.as_raw_fd(), EXCLUSIVE | NONBLOCK) {
            Ok(()) => return Ok(Some(Lock(Some(file.try_clone()?)))),
            Err(e) if e.kind() != io::ErrorKind::WouldBlock => return Ok(Some(Lock(None))),
            Err(_) if is_ours(file) => return Ok(Some(Lock(None))),
            Err(_) if started.elapsed() >= most => return Ok(None),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Whether the lock belongs to a file that this program was started with, as flock(1) does that.
fn is_ours(file: &File) -> bool {
    let Ok(own) = file.metadata() else {
        return false;
    };
    (0..32).filter(|number| *number != file.as_raw_fd()).any(|number| {
        let other = std::fs::metadata(format!("/dev/fd/{number}"));
        other.is_ok_and(|other| (other.dev(), other.ino()) == (own.dev(), own.ino()))
            && bu_sys::launch::lock_number(number, EXCLUSIVE | NONBLOCK).is_ok()
    })
}

#[test]
fn a_lock_is_waited_for_and_ends() {
    let path = std::env::temp_dir().join(format!("bu-probe-lock-{}", std::process::id()));
    std::fs::write(&path, "x").unwrap();
    let [a, b] = [(); 2].map(|()| File::open(&path).unwrap());
    let own = lock_briefly(&a, Duration::ZERO).unwrap();
    assert!(own.is_some());
    // Both are files of this program, so that only the lock itself tells.
    assert!(bu_sys::launch::lock_number(b.as_raw_fd(), EXCLUSIVE | NONBLOCK).is_err());
    drop(own);
    assert!(bu_sys::launch::lock_number(b.as_raw_fd(), EXCLUSIVE | NONBLOCK).is_ok());
    std::fs::remove_file(&path).unwrap();
}
