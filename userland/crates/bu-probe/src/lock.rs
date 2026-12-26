//! The exclusive flock(2) that wipefs, fdisk, sfdisk, and cfdisk take on a disk with --lock,
//! as sfdisk(8) describes it, so that others that take it too, such as udev, wait.
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Write},
    os::{fd::AsRawFd, unix::ffi::OsStrExt},
};

// As flock(1) passes them.
const EXCLUSIVE: i32 = 2;
const NONBLOCK: i32 = 4;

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
