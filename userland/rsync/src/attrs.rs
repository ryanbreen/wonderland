//! What a file has besides its content: its status, its access control lists, and its extended attributes.
use crate::ids;
use bu_rsync::{
    attrs::{Acl, Named},
    list,
};
use std::{
    cell::{Ref, RefCell},
    fs::{File, Metadata},
    io::{self, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::{ffi::OsStringExt, fs::MetadataExt},
    },
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, PoisonError},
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
    /// When the inode changed, which nobody can set back.
    pub changed: (i64, i64),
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
    pub fn is_device(&self) -> bool {
        matches!(self.kind(), bu_rsync::list::BLOCK | bu_rsync::list::CHAR)
    }
    pub fn is_link(&self) -> bool {
        self.kind() == list::LINK
    }
    pub fn is_same(&self, other: &Self) -> bool {
        (self.dev, self.inode) == (other.dev, other.inode)
    }
    /// Whether nobody has written the file or put another one in its place since it was OTHER.
    pub fn is_unchanged(&self, other: &Self) -> bool {
        self.is_same(other)
            && self.kind() == other.kind()
            && (self.size, self.time, self.nanos) == (other.size, other.time, other.nanos)
            // Taking a further name away counts as a change of the inode as well.
            && (self.changed == other.changed || self.links < other.links)
    }
}
/// The major and the minor number of a device, and the number that the system makes of them.
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
fn device(n: u64) -> (u32, u32) {
    let bits = |n: u64| u32::try_from(n).unwrap_or(u32::MAX);
    (bits(bu_sys::device::major(n).into()), bits(bu_sys::device::minor(n).into()))
}
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
pub fn device_number((major, minor): (u32, u32)) -> u64 {
    bu_sys::device::encode(major.into(), minor.into())
}
// makedev(3)
#[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
fn device(n: u64) -> (u32, u32) {
    let bits = |n: u64| u32::try_from(n).unwrap_or(u32::MAX);
    (bits(n >> 8 & 0xfff | n >> 32 & 0xffff_f000), bits(n & 0xff | n >> 12 & 0xffff_ff00))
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
            changed: (s.st_ctime as _, s.st_ctime_nsec as _),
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
            size: i64::try_from(m.size()).unwrap_or(i64::MAX),
            time: m.mtime(),
            nanos: u32::try_from(m.mtime_nsec()).unwrap_or(0),
            atime: m.atime(),
            changed: (m.ctime(), m.ctime_nsec()),
        }
    }
}

/// A file for the calls that take only a path.
pub struct At {
    path: PathBuf,
    /// The folder that the path begins at, if it has to stay open for that.
    dir: Option<File>,
    /// The system has no path for that folder, so the process goes there.
    goes: bool,
    /// The names of its attributes, once somebody asked, until one of them changes.
    names: RefCell<Option<Vec<u8>>>,
}
/// Whether the system has a path for an open folder.
static NAMES: LazyLock<bool> = LazyLock::new(|| cfg!(target_os = "linux") && Path::new("/proc/self/fd").exists());
impl At {
    fn new(dir: &File, base: &[u8]) -> Self {
        // There is one for each file, so its path is written at once.
        let mut path = Vec::with_capacity(28 + base.len());
        if *NAMES {
            let _ = write!(path, "/proc/self/fd/{}/", dir.as_raw_fd());
        } else {
            path.extend_from_slice(b"./");
        }
        path.extend_from_slice(base);
        Self { path: PathBuf::from(std::ffi::OsString::from_vec(path)), dir: None, goes: !*NAMES, names: RefCell::default() }
    }
    /// The names of the attributes, each with a NUL behind it.
    fn names(&self) -> io::Result<Ref<'_, [u8]>> {
        if self.names.borrow().is_none() {
            let names = self.with(|path| whole(|buf| bu_sys::xattr::path::list(path, true, buf)))?;
            self.names.replace(Some(names));
        }
        Ok(Ref::map(self.names.borrow(), |names| names.as_deref().unwrap_or_default()))
    }
    /// Linux names an access list among the attributes, which saves a question for each file without one.
    fn lacks_acl(&self, default: bool) -> bool {
        let name = if default { "system.posix_acl_default" } else { "system.posix_acl_access" };
        cfg!(target_os = "linux") && self.names().is_ok_and(|names| !names.split(|b| *b == 0).any(|one| one == name.as_bytes()))
    }
    /// Change something, after which the names can be others.
    fn change(&self, call: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
        self.names.replace(None);
        self.with(call)
    }
    fn with<T>(&self, call: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
        // All threads have one current folder.
        static HERE: Mutex<()> = Mutex::new(());
        let Some(dir) = self.dir.as_ref().filter(|_| self.goes) else { return call(&self.path) };
        let _held = HERE.lock().unwrap_or_else(PoisonError::into_inner);
        bu_sys::change_directory(dir.as_fd())?;
        call(&self.path)
    }
}
/// BASE in the open folder DIR. Its path begins at that folder where the system can say that, so that nobody can lead
/// it elsewhere. In a module of a daemon the process goes to the folder otherwise, and for a user it is FULL.
pub fn reach(dir: &File, base: &[u8], full: impl FnOnce() -> Vec<u8>) -> io::Result<At> {
    if !*NAMES && !crate::wall::stands() {
        return Ok(At { path: PathBuf::from(bu_sys::os_str(&full())), dir: None, goes: false, names: RefCell::default() });
    }
    let at = At::new(dir, base);
    let dir = if at.goes { Some(dir.try_clone()?) } else { None };
    Ok(At { dir, ..at })
}

/// Where the file AT the path FULL leads if it is a link that stands for what it leads to.
pub fn through(o: &crate::options::Options, at: &At, full: impl FnOnce() -> Vec<u8>) -> Option<At> {
    if !(o.copy_links || o.copy_unsafe || o.copy_dirlinks) {
        return None;
    }
    if crate::wall::stands() {
        let (dir, base) = crate::wall::find(&full(), true, false).and_then(crate::wall::Spot::split).ok()?;
        let at = At::new(&dir, &base);
        return Some(At { dir: Some(dir), ..at });
    }
    Some(At { path: std::fs::canonicalize(&at.path).ok()?, dir: None, goes: false, names: RefCell::default() })
}

/// The access list of a file, or the one that a folder hands down. What the mode says is left out of the first.
pub fn acl(at: &At, default: bool) -> io::Result<Acl> {
    if at.lacks_acl(default) {
        return Ok(Acl::default());
    }
    let bytes = match at.with(|path| bu_sys::acl::get(path, default, false)) {
        Err(e) if !is_unsupported(&e) => return Err(e),
        found => found.ok().flatten().unwrap_or_default(),
    };
    let mut acl = Acl::default();
    for entry in bu_acl::Acl::decode(&bytes).map(|acl| acl.0).unwrap_or_default() {
        let [low, ..] = entry.perm.to_le_bytes();
        let access = low & 7;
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
/// The three bits of MODE from SHIFT on.
pub fn bits(mode: u32, shift: u32) -> u8 {
    mode.to_le_bytes()[0] >> shift & 7 | if shift == 6 { mode.to_le_bytes()[1] << 2 & 4 } else { 0 }
}
/// The same as the system wants it, for a file with MODE. `None` if the mode says it all.
fn acl_bytes(acl: &Acl, mode: u32, default: bool) -> Option<Vec<u8>> {
    if *acl == Acl::default() {
        return None;
    }
    let bits = |shift: u32| bits(mode, shift);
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
/// Give a file the list, or take away the one it has. Whether something was to do: a file whose list is right
/// stays as it is, with the time of its last change.
pub fn set_acl(at: &At, acl: &Acl, mode: u32, default: bool) -> io::Result<bool> {
    let wanted = acl_bytes(acl, mode, default);
    let same = match &wanted {
        None => at.lacks_acl(default),
        Some(bytes) => !at.lacks_acl(default) && at.with(|path| bu_sys::acl::get(path, default, false)).is_ok_and(|own| own.as_ref() == Some(bytes)),
    };
    if same {
        return Ok(false);
    }
    at.change(|path| match wanted {
        Some(bytes) => bu_sys::acl::set(path, default, false, &bytes),
        None => bu_sys::acl::remove(path, default, false).or_else(|e| if is_unsupported(&e) { Ok(()) } else { Err(e) }),
    })?;
    Ok(true)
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

/// Whether NAME is an attribute that is copied as such. ALL has those that rsync keeps for itself too.
pub fn is_plain(name: &[u8], all: bool) -> bool {
    !name.starts_with(b"system.") && (all || !name.starts_with(b"user.rsync."))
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
    // Most files have none, and get no room for them.
    let mut few = [0; 256];
    let mut bytes = match call(&mut few) {
        Ok(n) if n <= few.len() => return Ok(few[..n].to_vec()),
        Ok(n) => vec![0; n],
        Err(e) if e.raw_os_error() == Some(ERANGE) => vec![0; 1024],
        Err(e) => return Err(e),
    };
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
pub fn xattr(at: &At, name: &[u8]) -> io::Result<Vec<u8>> {
    at.with(|path| whole(|buf| bu_sys::xattr::path::get(path, true, name, buf)))
}
/// The names and values of a file's attributes, sorted by name. ALL has those that rsync keeps for itself too.
pub fn xattrs(at: &At, all: bool, takes: impl Fn(&[u8]) -> bool) -> io::Result<Vec<(Vec<u8>, Vec<u8>)>> {
    let names = match at.names() {
        Ok(names) => names,
        Err(e) if is_unsupported(&e) => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let root = bu_sys::user_ids().1 == 0;
    let mut out = Vec::new();
    for name in names.split(|b| *b == 0).filter(|name| !name.is_empty()) {
        let seen = root || !cfg!(target_os = "linux") || name.starts_with(b"user.");
        if !seen || !is_plain(name, all) || !takes(name) {
            continue;
        }
        match xattr(at, name) {
            Ok(value) => out.push((name.to_vec(), value)),
            Err(e) if e.raw_os_error() == Some(MISSING) => {}
            Err(e) => return Err(e),
        }
    }
    out.sort();
    Ok(out)
}
pub fn set_xattr(at: &At, name: &[u8], value: &[u8]) -> io::Result<()> {
    at.change(|path| bu_sys::xattr::path::set(path, true, name, value))
}
pub fn remove_xattr(at: &At, name: &[u8]) -> io::Result<()> {
    at.change(|path| bu_sys::xattr::path::remove(path, true, name))
}
