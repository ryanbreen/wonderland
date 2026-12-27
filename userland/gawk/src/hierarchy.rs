//! The functions of the module filefuncs that tell of files: stat(), statvfs(), and fts().
use super::{modules::reason, table::Table, value::Value, OsStr, OsStrExt, OsStringExt};
use std::{
    cell::RefCell,
    fs::{self, Metadata},
    io,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
    rc::Rc,
};
use Value::{Arr, Num};

#[cfg(any(target_os = "macos", target_os = "freebsd"))]
use bu_sys::device::{major, minor};
#[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
fn major(dev: u64) -> u64 {
    dev >> 8 & 0xfff | dev >> 32 & 0xffff_f000
}
#[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
fn minor(dev: u64) -> u64 {
    dev & 0xff | dev >> 12 & 0xffff_ff00
}

/// The flags of fts(), as the module names them.
pub(super) const FLAGS: [(&str, i32); 7] = [
    ("FTS_COMFOLLOW", COMFOLLOW),
    ("FTS_LOGICAL", LOGICAL),
    ("FTS_NOCHDIR", 4),
    ("FTS_PHYSICAL", PHYSICAL),
    ("FTS_SEEDOT", SEEDOT),
    ("FTS_XDEV", XDEV),
    ("FTS_SKIP", SKIP),
];
const COMFOLLOW: i32 = 1;
const LOGICAL: i32 = 2;
const PHYSICAL: i32 = 16;
const SEEDOT: i32 = 32;
const XDEV: i32 = 64;
const SKIP: i32 = 512;

fn file(path: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(path))
}
fn array(items: Table) -> Value {
    Arr(Rc::new(RefCell::new(items)))
}

/// What stat() puts into its array.
pub(super) fn status(path: &[u8], follow: bool) -> io::Result<Table> {
    let data = if follow {
        fs::metadata(file(path))?
    } else {
        fs::symlink_metadata(file(path))?
    };
    describe(path, path, &data)
}

/// What DATA says of the file at PATH, which is called NAME.
fn describe(name: &[u8], path: &[u8], data: &Metadata) -> io::Result<Table> {
    let kind = data.file_type();
    let mut items = Table::default();
    let mut add = |name: &str, value| items.set(name.as_bytes(), value);
    for (name, value) in [
        ("dev", data.dev() as f64),
        ("ino", data.ino() as f64),
        ("mode", f64::from(data.mode())),
        ("nlink", data.nlink() as f64),
        ("uid", f64::from(data.uid())),
        ("gid", f64::from(data.gid())),
        ("size", data.size() as f64),
        ("blocks", data.blocks() as f64),
        ("atime", data.atime() as f64),
        ("mtime", data.mtime() as f64),
        ("ctime", data.ctime() as f64),
        ("blksize", data.blksize() as f64),
        ("devbsize", 512.),
    ] {
        add(name, Num(value));
    }
    add("name", Value::text(name));
    add(
        "pmode",
        Value::text(bu_sys::mode_string(data.mode()).to_string().as_bytes()),
    );
    let word = match letter(kind) {
        'f' => "file",
        'd' => "directory",
        'l' => "symlink",
        'p' => "fifo",
        's' => "socket",
        'c' => "chardev",
        'b' => "blockdev",
        _ => "unknown",
    };
    add("type", Value::text(word.as_bytes()));
    if kind.is_symlink() {
        let target = fs::read_link(file(path))?.into_os_string().into_vec();
        add("linkval", Value::text(&target));
    }
    if kind.is_char_device() || kind.is_block_device() {
        add("rdev", Num(data.rdev() as f64));
        add("major", Num(major(data.rdev()) as f64));
        add("minor", Num(minor(data.rdev()) as f64));
    }
    Ok(items)
}

pub(super) fn letter(kind: fs::FileType) -> char {
    match kind {
        k if k.is_file() => 'f',
        k if k.is_dir() => 'd',
        k if k.is_symlink() => 'l',
        k if k.is_fifo() => 'p',
        k if k.is_socket() => 's',
        k if k.is_char_device() => 'c',
        k if k.is_block_device() => 'b',
        _ => 'u',
    }
}

/// What Linux adds to the flags of a file system, to say that there are any.
const VALID: i64 = if cfg!(target_os = "linux") { 0x20 } else { 0 };

/// What statvfs() puts into its array.
pub(super) fn volume(path: &[u8]) -> io::Result<Table> {
    let data = bu_sys::statfs(file(path))?;
    let [low, high] = data.f_fsid.map(|n| u64::from(n as u32));
    let mut items = Table::default();
    for (name, value) in [
        ("bsize", data.f_bsize as f64),
        ("frsize", data.f_frsize as f64),
        ("blocks", data.f_blocks as f64),
        ("bfree", data.f_bfree as f64),
        ("bavail", data.f_bavail as f64),
        ("files", data.f_files as f64),
        ("ffree", data.f_ffree as f64),
        // The free ones that a user without privileges can have. No system keeps some back.
        ("favail", data.f_ffree as f64),
        ("fsid", (high << 32 | low) as f64),
        ("flag", (data.f_flags & !VALID) as f64),
        ("namemax", data.f_namelen as f64),
    ] {
        items.set(name.as_bytes(), Num(value));
    }
    Ok(items)
}

/// What fts() finds from each of PATHS on, with the last part of its name. An error if one is
/// empty, or if FLAGS ask for both ways to read links, or for neither.
pub(super) fn walk(paths: &[Vec<u8>], flags: i32) -> Result<Vec<(&[u8], Value)>, &'static str> {
    if (flags & LOGICAL != 0) == (flags & PHYSICAL != 0) {
        return Err("Invalid argument");
    }
    if paths.iter().any(Vec::is_empty) {
        return Err("No such file or directory");
    }
    let each = paths.iter().filter_map(|path| {
        let name = match path.iter().rposition(|b| *b == b'/') {
            Some(_) if path.iter().all(|b| *b == b'/') => &path[..1],
            Some(at) => &path[at + 1..],
            None => path,
        };
        let mut walk = Walk {
            flags,
            above: Vec::new(),
        };
        Some((name, walk.visit(path, name)?))
    });
    Ok(each.collect())
}

struct Walk {
    flags: i32,
    /// The device and the number of each folder above, from the first on.
    above: Vec<(u64, u64)>,
}

/// What there is to say of the file at PATH, or of ERROR if it has none.
fn entry(name: &[u8], path: &[u8], data: io::Result<&Metadata>) -> Table {
    let mut items = Table::default();
    items.set(b"path", Value::text(path));
    match data.and_then(|data| describe(name, path, data)) {
        Ok(data) => items.set(b"stat", array(data)),
        Err(e) => items.set(b"error", Value::text(reason(&e).as_bytes())),
    }
    items
}

impl Walk {
    fn on(&self, flag: i32) -> bool {
        self.flags & flag != 0
    }
    /// The array for the file at PATH, which is called NAME, with all that is below it.
    /// As in the original, there is none for a device, a pipe, or a socket.
    fn visit(&mut self, path: &[u8], name: &[u8]) -> Option<Value> {
        let top = self.above.is_empty();
        let follow = self.on(LOGICAL) || top && self.on(COMFOLLOW);
        let followed = follow.then(|| fs::metadata(file(path)).ok()).flatten();
        // A link that leads nowhere stands for itself.
        let data = followed.map_or_else(|| fs::symlink_metadata(file(path)), Ok);
        let data = match data {
            Ok(data) => data,
            Err(e) => return Some(array(entry(name, path, Err(e)))),
        };
        if !data.is_dir() {
            let told = data.is_file() || data.is_symlink();
            return told.then(|| array(entry(name, path, Ok(&data))));
        }
        let own = (data.dev(), data.ino());
        if self.above.contains(&own) {
            // A link leads back to a folder above. The original has no other word for it.
            let mut items = Table::default();
            items.set(b"path", Value::text(path));
            items.set(b"error", Value::text(b"Success"));
            return Some(array(items));
        }
        let mut items = Table::default();
        let mut itself = entry(name, path, Ok(&data));
        let mut start = path.to_vec();
        if !path.ends_with(b"/") {
            start.push(b'/');
        }
        let alone = top && self.on(SKIP);
        if self.on(SEEDOT) && !alone {
            let path = [&start[..], b".."].concat();
            let data = fs::metadata(file(&path));
            items.set(
                b"..",
                array(entry(b"..", &path, data.as_ref().map_err(again))),
            );
        }
        let other = self.on(XDEV) && self.above.first().is_some_and(|first| first.0 != own.0);
        if !(other || alone) {
            self.above.push(own);
            if let Err(e) = self.each(&start, &mut items) {
                itself.set(b"error", Value::text(reason(&e).as_bytes()));
            }
            self.above.pop();
        }
        items.set(b".", array(itself));
        Some(array(items))
    }
    /// Visit all that is in the folder START, which ends in a slash.
    fn each(&mut self, start: &[u8], items: &mut Table) -> io::Result<()> {
        // The folder is closed again before the ones below it are read.
        let names: Vec<_> = fs::read_dir(file(start))?
            .map(|entry| Ok(entry?.file_name()))
            .collect::<io::Result<_>>()?;
        for name in names {
            let name = name.as_bytes();
            if let Some(value) = self.visit(&[start, name].concat(), name) {
                items.set(name, value);
            }
        }
        Ok(())
    }
}

/// The same error once more.
fn again(e: &io::Error) -> io::Error {
    e.raw_os_error()
        .map_or_else(|| e.kind().into(), io::Error::from_raw_os_error)
}
