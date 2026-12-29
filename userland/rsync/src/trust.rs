//! Paths that the user of this run gave. A symbolic link on such a path is followed only if root or this user
//! made it, so that nobody else can lead the run to another place. --insecure-links turns that off.
use crate::tree::path;
use bu_rsync::list::{FOLDER, LINK, PIPE};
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
    /// A file to write from its start. If there is none, it is made with this mode.
    New(u32),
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
        Want::New(mode) => {
            let mut options = File::options();
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, mode).write(true).create(true).truncate(true).open(path(name))
        }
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

fn top(name: &[u8]) -> io::Result<File> {
    folder(&Entry { parent: None, name: path(name) }, true)
}
/// The parts of a path, the last one first.
fn parts(name: &[u8]) -> Vec<Vec<u8>> {
    name.split(|b| *b == b'/').rev().filter(|part| !part.is_empty() && *part != b".").map(<[u8]>::to_vec).collect()
}
fn kind(status: &bu_sys::Status) -> u32 {
    crate::attrs::Look::from(*status).kind()
}
/// Where the link ENTRY, which was OLD a moment ago, leads to, if it can be followed. LINKS counts those on a path.
fn target(entry: &Entry<'_>, old: &bu_sys::Status, links: &mut usize) -> io::Result<Vec<u8>> {
    let trusted = |uid: u32| uid == 0 || uid == bu_sys::user_ids().1 || INSECURE.load(Relaxed);
    if !trusted(old.st_uid) {
        return Err(refused());
    }
    *links += 1;
    let target = entry.read_link(1 << 16)?;
    // It has to be the same link before and after.
    let new = entry.status()?;
    let same = |a: &bu_sys::Status| (a.st_dev, a.st_ino, a.st_uid, a.st_ctime, a.st_ctime_nsec);
    if *links > LINKS || same(old) != same(&new) {
        return Err(io::Error::from_raw_os_error(too_many()));
    }
    Ok(target)
}

/// Where a folder that the user named is.
pub struct Way {
    /// The last folder on the way that is there, or, if the way does not leave it, the folder that it began at.
    pub from: File,
    /// The parts of the way from there on, without links.
    pub parts: Vec<Vec<u8>>,
    /// Whether FROM is the folder that it began at.
    pub inside: bool,
}
/// Follow NAME from the folder START on, as far as it is there. That is done once, ahead of all that a run
/// changes, so that no link that comes with the files can lead there or away.
pub fn far(start: &File, name: &[u8]) -> io::Result<Way> {
    let of_system = [&b"/dev/"[..], b"/proc/"].iter().any(|top| name.starts_with(top));
    if of_system {
        if let Ok(from) = plain(name, Want::Folder) {
            return Ok(Way { from, parts: Vec::new(), inside: false });
        }
    }
    let same = |a: &File, b: &File| -> io::Result<bool> {
        let look = |file: &File| file.metadata().map(crate::attrs::Look::from);
        Ok(look(a)?.is_same(&look(b)?))
    };
    let mut here = if name.starts_with(b"/") { top(b"/")? } else { start.try_clone()? };
    // The parts behind START, as long as the way is in it.
    let mut inside = same(&here, start)?.then(Vec::new);
    let mut left = parts(name);
    let mut links = 0;
    let mut missing: Vec<Vec<u8>> = Vec::new();
    while let Some(part) = left.pop() {
        if !missing.is_empty() {
            if part == b".." {
                missing.pop();
            } else {
                missing.push(part);
            }
            continue;
        }
        let entry = Entry { parent: Some(&here), name: path(&part) };
        let old = match entry.status() {
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            old => Some(old?),
        };
        match old {
            Some(old) if kind(&old) == LINK => {
                let target = target(&entry, &old, &mut links)?;
                if target.starts_with(b"/") {
                    here = top(b"/")?;
                    inside = same(&here, start)?.then(Vec::new);
                }
                left.extend(parts(&target));
            }
            Some(old) if kind(&old) == FOLDER => {
                here = folder(&entry, false)?;
                if part != b".." {
                    inside.iter_mut().for_each(|inside| inside.push(part.clone()));
                } else if inside.as_mut().is_some_and(|inside| inside.pop().is_none()) {
                    inside = None;
                }
                if same(&here, start)? {
                    inside = Some(Vec::new());
                }
            }
            _ => missing.push(part),
        }
    }
    Ok(match inside {
        Some(mut inside) => {
            inside.append(&mut missing);
            Way { from: start.try_clone()?, parts: inside, inside: true }
        }
        None => Way { from: here, parts: missing, inside: false },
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
    let mut here = match start {
        _ if name.starts_with(b"/") => top(b"/")?,
        Some(start) => start.try_clone()?,
        None => top(b".")?,
    };
    let mut left = parts(name);
    let mut links = 0;
    while let Some(part) = left.pop() {
        let entry = Entry { parent: Some(&here), name: path(&part) };
        let last = left.is_empty();
        let old = match entry.status() {
            Err(e) if e.kind() == ErrorKind::NotFound && last && matches!(want, Want::Log | Want::New(_)) => {
                let mode = if let Want::New(mode) = want { mode } else { 0o666 & !crate::modes::umask() };
                entry.create_new(mode)?;
                entry.status()?
            }
            status => status?,
        };
        if kind(&old) == LINK {
            let target = target(&entry, &old, &mut links)?;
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
                bu_sys::change_status(file.as_fd(), bu_sys::shell::O_APPEND.cast_signed(), 0)?;
                Ok(file)
            }
            // A pipe is waited for.
            Want::New(_) if kind(&old) == PIPE => File::options().write(true).open(path(name)),
            Want::New(_) => {
                let file = entry.open_write_nofollow()?;
                file.set_len(0)?;
                Ok(file)
            }
            _ if kind(&old) == PIPE => File::open(path(name)),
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
