//! What a file has besides its content: its status, its access control lists, and its extended attributes.
use crate::ids;
use bu_rsync::{
    attrs::{Acl, Named},
    list,
};
use std::{
    fs::{File, Metadata},
    io,
    os::{
        fd::AsRawFd,
        unix::{ffi::OsStringExt, fs::MetadataExt},
    },
    path::{Path, PathBuf},
    sync::LazyLock,
};

/// The status of a file.
#[derive(Clone, Copy, Debug, Default)]
pub struct Look {
    pub dev: u64,
    pub inode: u64,
    pub mode: u32,
    pub links: u64,
    pub uid: u32,
    pub gid: u32,
    pub device: (u32, u32),
    pub size: i64,
    pub time: i64,
    pub nanos: u32,
    pub atime: i64,
}
impl Look {
    pub fn kind(&self) -> u32 {
        self.mode & list::KIND
    }
    pub fn is_folder(&self) -> bool {
        self.kind() == list::FOLDER
    }
    pub fn is_file(&self) -> bool {
        self.kind() == list::FILE
    }
    pub fn is_link(&self) -> bool {
        self.kind() == list::LINK
    }
    pub fn is_same(&self, other: &Self) -> bool {
        (self.dev, self.inode) == (other.dev, other.inode)
    }
}
/// The major and the minor number of a device, and the number that the system makes of them.
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
fn device(n: u64) -> (u32, u32) {
    (bu_sys::device::major(n) as u32, bu_sys::device::minor(n) as u32)
}
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
pub fn device_number((major, minor): (u32, u32)) -> u64 {
    bu_sys::device::encode(major.into(), minor.into())
}
// makedev(3)
#[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
fn device(n: u64) -> (u32, u32) {
    ((n >> 8 & 0xfff | n >> 32 & 0xffff_f000) as u32, (n & 0xff | n >> 12 & 0xffff_ff00) as u32)
}
#[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
pub fn device_number((major, minor): (u32, u32)) -> u64 {
    let (major, minor) = (u64::from(major), u64::from(minor));
    minor & 0xff | (major & 0xfff) << 8 | (minor & !0xff) << 12 | (major & !0xfff) << 32
}
/// The file system does not have such a thing.
fn is_unsupported(e: &io::Error) -> bool {
    #[cfg(target_os = "macos")]
    if e.raw_os_error() == Some(bu_sys::errno::ENOTSUP) {
        return true;
    }
    e.kind() == io::ErrorKind::Unsupported
}
impl From<bu_sys::Status> for Look {
    fn from(s: bu_sys::Status) -> Self {
        Self {
            dev: s.st_dev as _,
            inode: s.st_ino,
            mode: s.st_mode as _,
            links: s.st_nlink as _,
            uid: s.st_uid,
            gid: s.st_gid,
            device: device(s.st_rdev as _),
            size: s.st_size as _,
            time: s.st_mtime as _,
            nanos: s.st_mtime_nsec as _,
            atime: s.st_atime as _,
        }
    }
}
impl From<Metadata> for Look {
    fn from(m: Metadata) -> Self {
        Self {
            dev: m.dev(),
            inode: m.ino(),
            mode: m.mode(),
            links: m.nlink(),
            uid: m.uid(),
            gid: m.gid(),
            device: device(m.rdev()),
            size: m.size() as i64,
            time: m.mtime(),
            nanos: m.mtime_nsec() as u32,
            atime: m.atime(),
        }
    }
}

/// A path for the calls that take only a path. It begins at the open folder DIR where the system can say
/// that, so that nobody can lead it elsewhere, and is FULL otherwise.
pub fn reach(dir: &File, base: &[u8], full: impl FnOnce() -> Vec<u8>) -> PathBuf {
    static CAN: LazyLock<bool> = LazyLock::new(|| cfg!(target_os = "linux") && Path::new("/proc/self/fd").exists());
    if *CAN {
        let mut held = format!("/proc/self/fd/{}/", dir.as_raw_fd()).into_bytes();
        held.extend_from_slice(base);
        return PathBuf::from(std::ffi::OsString::from_vec(held));
    }
    PathBuf::from(bu_sys::os_str(&full()))
}

/// The same path, or where it leads if it is a link that stands for what it leads to.
pub fn through(o: &crate::options::Options, at: PathBuf) -> PathBuf {
    match o.copy_links || o.copy_unsafe || o.copy_dirlinks {
        true => std::fs::canonicalize(&at).unwrap_or(at),
        false => at,
    }
}

/// The access list of a file, or the one that a folder hands down. What the mode says is left out of the first.
pub fn acl(path: &Path, default: bool) -> io::Result<Acl> {
    let bytes = match bu_sys::acl::get(path, default, false) {
        Err(e) if !is_unsupported(&e) => return Err(e),
        found => found.ok().flatten().unwrap_or_default(),
    };
    let mut acl = Acl::default();
    for entry in bu_acl::Acl::decode(&bytes).map(|acl| acl.0).unwrap_or_default() {
        let access = entry.perm as u8 & 7;
        match entry.tag {
            bu_acl::USER_OBJ => acl.user = Some(access),
            bu_acl::GROUP_OBJ => acl.group = Some(access),
            bu_acl::MASK => acl.mask = Some(access),
            bu_acl::OTHER => acl.other = Some(access),
            tag => acl.named.push(Named { id: entry.id, is_user: tag == bu_acl::USER, access, name: None }),
        }
    }
    if !default {
        if acl.named.is_empty() && acl.mask.is_none() {
            return Ok(Acl::default());
        }
        (acl.user, acl.other) = (None, None);
        if !acl.named.is_empty() {
            acl.mask = None;
        }
    }
    Ok(acl)
}
/// The same as the system wants it, for a file with MODE. `None` if the mode says it all.
fn acl_bytes(acl: &Acl, mode: u32, default: bool) -> Option<Vec<u8>> {
    if *acl == Acl::default() {
        return None;
    }
    let bits = |shift: u32| (mode >> shift & 7) as u8;
    let group = acl.group.unwrap_or(bits(3));
    let mut out = bu_acl::Acl(Vec::new());
    let mut add = |tag: u16, id: u32, access: u8| out.0.push(bu_acl::Entry::new(tag, id, access.into()));
    add(bu_acl::USER_OBJ, 0, acl.user.unwrap_or(bits(6)));
    add(bu_acl::GROUP_OBJ, 0, group);
    for one in &acl.named {
        add(if one.is_user { bu_acl::USER } else { bu_acl::GROUP }, one.id, one.access);
    }
    let mask = match (acl.mask, default) {
        (None, false) => Some(bits(3)),
        // The names need a mask, and this one lets all through that they have.
        (None, true) if !acl.named.is_empty() => Some(acl.named.iter().fold(group, |all, one| all | one.access)),
        (mask, _) => mask,
    };
    if let Some(mask) = mask {
        add(bu_acl::MASK, 0, mask);
    }
    add(bu_acl::OTHER, 0, acl.other.unwrap_or(bits(0)));
    out.sort();
    Some(out.encode())
}
/// Give a file the list, or take away the one it has.
pub fn set_acl(path: &Path, acl: &Acl, mode: u32, default: bool) -> io::Result<()> {
    match acl_bytes(acl, mode, default) {
        Some(bytes) => bu_sys::acl::set(path, default, false, &bytes),
        None => bu_sys::acl::remove(path, default, false).or_else(|e| if is_unsupported(&e) { Ok(()) } else { Err(e) }),
    }
}
/// Put the numbers of this computer in the place of the sender's.
pub fn here(acl: &Acl, users: &mut ids::Map, groups: &mut ids::Map) -> Acl {
    let mut acl = acl.clone();
    for one in &mut acl.named {
        let map = if one.is_user { &mut *users } else { &mut *groups };
        one.id = match one.name.take() {
            Some(name) => map.learn(one.id, Some(&name)),
            None => map.of(one.id),
        };
    }
    acl.named.sort_by_key(|one| (!one.is_user, one.id));
    acl
}

const ERANGE: i32 = 34;
/// What a system answers if a file does not have an attribute.
const MISSING: i32 = if cfg!(target_os = "macos") {
    93
} else if cfg!(target_os = "freebsd") {
    87
} else {
    61
};
/// What a call writes in a buffer whose size it can ask for.
fn whole(call: impl Fn(&mut [u8]) -> io::Result<usize>) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; 256];
    loop {
        match call(&mut bytes) {
            Ok(n) if n <= bytes.len() => {
                bytes.truncate(n);
                return Ok(bytes);
            }
            Ok(n) => bytes.resize(n, 0),
            Err(e) if e.raw_os_error() == Some(ERANGE) && bytes.len() < 1 << 24 => {
                bytes.resize(bytes.len() * 4, 0);
            }
            Err(e) => return Err(e),
        }
    }
}
pub fn xattr(path: &Path, name: &[u8]) -> io::Result<Vec<u8>> {
    whole(|buf| bu_sys::xattr::path::get(path, true, name, buf))
}
/// The names and values of a file's attributes, sorted by name. ALL has those that rsync keeps for itself too.
pub fn xattrs(path: &Path, all: bool, takes: impl Fn(&[u8]) -> bool) -> io::Result<Vec<(Vec<u8>, Vec<u8>)>> {
    let names = match whole(|buf| bu_sys::xattr::path::list(path, true, buf)) {
        Ok(names) => names,
        Err(e) if is_unsupported(&e) => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let root = bu_sys::user_ids().1 == 0;
    let mut out = Vec::new();
    for name in names.split(|b| *b == 0).filter(|name| !name.is_empty()) {
        let ours = name.starts_with(b"user.rsync.");
        let seen = if root { !name.starts_with(b"system.") } else { !cfg!(target_os = "linux") || name.starts_with(b"user.") };
        if !seen || ours && !all || !takes(name) {
            continue;
        }
        match xattr(path, name) {
            Ok(value) => out.push((name.to_vec(), value)),
            Err(e) if e.raw_os_error() == Some(MISSING) => {}
            Err(e) => return Err(e),
        }
    }
    out.sort();
    Ok(out)
}
pub fn set_xattr(path: &Path, name: &[u8], value: &[u8]) -> io::Result<()> {
    bu_sys::xattr::path::set(path, true, name, value)
}
pub fn remove_xattr(path: &Path, name: &[u8]) -> io::Result<()> {
    bu_sys::xattr::path::remove(path, true, name)
}
