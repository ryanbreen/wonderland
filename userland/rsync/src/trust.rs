//! Paths that the user of this run gave. A symbolic link on such a path is followed only if root or this user
//! made it, so that nobody else can lead the run to another place. --insecure-links turns that off.
use crate::tree::path;
use bu_sys::Entry;
use std::{
    fs::File,
    io::{self, ErrorKind, Read},
    os::fd::AsFd,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

/// Set from the options before the first path is opened.
pub static INSECURE: AtomicBool = AtomicBool::new(false);
/// So many links can be on a path.
const LINKS: usize = 40;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Want {
    Folder,
    /// A file to read.
    File,
    /// A file to write behind its end. It is made if there is none.
    Log,
}

fn refused() -> io::Error {
    crate::say::direct(
        b"refusing to follow a symlink owned by an untrusted user; use --insecure-links locally or \"insecure links = yes\" in a daemon module ONLY if every path component is trusted\n",
    );
    io::Error::from_raw_os_error(too_many())
}
/// The system's number for too many links.
fn too_many() -> i32 {
    bu_sys::errno::ELOOP
}
fn plain(name: &[u8], want: Want) -> io::Result<File> {
    match want {
        Want::Folder => folder(&Entry { parent: None, name: path(name) }, true),
        Want::File => File::open(path(name)),
        Want::Log => File::options().append(true).create(true).open(path(name)),
    }
}
/// One that cannot be read can still lead further.
fn folder(entry: &Entry<'_>, follow: bool) -> io::Result<File> {
    entry.open_read(follow, true).or_else(|e| match e.kind() {
        ErrorKind::PermissionDenied if follow => entry.pin_directory(),
        ErrorKind::PermissionDenied => entry.pin_directory_nofollow(),
        _ => Err(e),
    })
}

/// Open what the user named.
pub fn open(name: &[u8], want: Want) -> io::Result<File> {
    walk(None, name, want)
}
/// The same for a path that begins at the folder START.
pub fn walk(start: Option<&File>, name: &[u8], want: Want) -> io::Result<File> {
    // Only the system puts something there, and its links to open files are no paths.
    let of_system = [&b"/dev/"[..], b"/proc/"].iter().any(|top| name.starts_with(top));
    if INSECURE.load(Relaxed) || of_system {
        return plain(name, want);
    }
    if name.is_empty() {
        return Err(ErrorKind::NotFound.into());
    }
    let top = |name: &[u8]| folder(&Entry { parent: None, name: path(name) }, true);
    let mut here = match start {
        _ if name.starts_with(b"/") => top(b"/")?,
        Some(start) => start.try_clone()?,
        None => top(b".")?,
    };
    let parts = |name: &[u8]| -> Vec<Vec<u8>> {
        name.split(|b| *b == b'/').rev().filter(|part| !part.is_empty() && *part != b".").map(<[u8]>::to_vec).collect()
    };
    let mut left = parts(name);
    let mut links = 0;
    while let Some(part) = left.pop() {
        let entry = Entry { parent: Some(&here), name: path(&part) };
        let last = left.is_empty();
        let old = match entry.status() {
            Err(e) if e.kind() == ErrorKind::NotFound && last && want == Want::Log => {
                entry.create_new(0o666 & !crate::modes::umask())?;
                entry.status()?
            }
            status => status?,
        };
        if old.st_mode as u32 & bu_rsync::list::KIND == bu_rsync::list::LINK {
            let trusted = |uid: u32| uid == 0 || uid == bu_sys::user_ids().1;
            if !trusted(old.st_uid) {
                return Err(refused());
            }
            links += 1;
            let target = entry.read_link(1 << 16)?;
            // It has to be the same link before and after.
            let new = entry.status()?;
            let same = |a: &bu_sys::Status| (a.st_dev, a.st_ino, a.st_uid, a.st_ctime, a.st_ctime_nsec);
            if links > LINKS || same(&old) != same(&new) {
                return Err(io::Error::from_raw_os_error(too_many()));
            }
            if target.starts_with(b"/") {
                here = top(b"/")?;
            }
            left.extend(parts(&target));
            continue;
        }
        if !last || want == Want::Folder {
            here = folder(&entry, false)?;
            continue;
        }
        return match want {
            Want::Log => {
                let file = entry.open_write_nofollow()?;
                bu_sys::change_status(file.as_fd(), bu_sys::shell::O_APPEND as i32, 0)?;
                Ok(file)
            }
            // A pipe is waited for.
            _ if old.st_mode as u32 & bu_rsync::list::KIND == bu_rsync::list::PIPE => File::open(path(name)),
            _ => entry.open_read_nofollow(),
        };
    }
    match want {
        Want::Folder => Ok(here),
        _ => Err(io::Error::from_raw_os_error(21)),
    }
}
/// Whether nothing on the way to NAME is refused, as far as it is there.
pub fn way(name: &[u8]) -> io::Result<()> {
    match open(name, Want::Folder) {
        Err(e) if e.raw_os_error() == Some(too_many()) => Err(e),
        _ => Ok(()),
    }
}
pub fn read(name: &[u8]) -> io::Result<Vec<u8>> {
    let mut text = Vec::new();
    open(name, Want::File)?.read_to_end(&mut text)?;
    Ok(text)
}
