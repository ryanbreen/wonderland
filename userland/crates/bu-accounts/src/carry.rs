//! Move a home to another file system: a copy, and then a removal.
//!
//! The user can have a process that changes the old home meanwhile. So each file
//! there is addressed from the open directory that has it, no link is followed,
//! and what a file is, whose it is, and what is in it all come from one open
//! file. The new home belongs to root alone until it is complete. Nothing that
//! changes while it is copied counts as copied, and nothing that changed later is
//! removed.
use crate::Result;
use crate::store::{io, owner, sync_dir};
use bu_sys::xattr;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, Metadata};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt, fchown, lchown};
use std::path::{Path, PathBuf};

type Io<T> = std::io::Result<T>;
/// A file, whatever name leads to it.
type Id = (u64, u64);
/// What tells whether the text of a file has changed.
type Stamp = (u64, i64, i64);

fn id(m: &Metadata) -> Id {
    (m.dev(), m.ino())
}
fn stamp(m: &Metadata) -> Stamp {
    (m.size(), m.mtime(), m.mtime_nsec())
}
fn changed() -> std::io::Error {
    std::io::Error::other("it changed while it was copied")
}

/// A home that has been copied, and is still in its old place.
pub(crate) struct Copied {
    from: PathBuf,
    /// Each file of the copy that is no directory, and its first name there.
    seen: HashMap<Id, (Stamp, PathBuf)>,
}
struct Level {
    old: File,
    was: Metadata,
    /// Below the home.
    name: PathBuf,
    names: Vec<OsString>,
}

impl Copied {
    /// Copy a home to a directory that was just made, and that only root can
    /// reach. Both places are ones that `home_path` gave.
    pub fn new(from: &Path, to: &Path) -> Result<Self> {
        if let Some(inner) = mounted_in(from)? {
            return Err(format!("{} is a mount point", inner.display()));
        }
        io(without_acls(to))?;
        let mut copied = Self {
            from: from.to_owned(),
            seen: HashMap::new(),
        };
        let top = bu_sys::Entry {
            parent: None,
            name: from,
        };
        let shown = |name: &Path, why| {
            format!(
                "cannot copy {}: {}",
                from.join(name).display(),
                bu_sys::errno::reason(&why)
            )
        };
        let mut open = vec![];
        open.push(level(&top, PathBuf::new()).map_err(|why| shown(Path::new(""), why))?);
        while let Some(outer) = open.last_mut() {
            let Some(name) = outer.names.pop() else {
                copied
                    .leave(outer, to)
                    .map_err(|why| shown(&outer.name, why))?;
                open.pop();
                continue;
            };
            let place = outer.name.join(&name);
            let entry = bu_sys::Entry {
                parent: Some(&outer.old),
                name: Path::new(&name),
            };
            let inner = copied.entry(&entry, &place, to);
            open.extend(inner.map_err(|why| shown(&place, why))?);
        }
        let new = io(File::open(to))?;
        io(bu_sys::sync_filesystem(std::os::fd::AsFd::as_fd(&new)))?;
        sync_dir(to.parent().ok_or("home has no parent")?)?;
        Ok(copied)
    }

    /// Copy one entry, or make a directory and say what is to be in it.
    fn entry(&mut self, old: &bu_sys::Entry, name: &Path, to: &Path) -> Io<Option<Level>> {
        let new = to.join(name);
        let status = old.status()?;
        if status.is_dir() {
            let inner = level(old, name.to_owned())?;
            if inner.was.dev() != fs::symlink_metadata(&self.from)?.dev() {
                return Err(std::io::Error::other("it is on another file system"));
            }
            fs::DirBuilder::new().create(&new)?;
            fs::set_permissions(&new, fs::Permissions::from_mode(0o700))?;
            return Ok(Some(inner));
        }
        let old_id = (status.st_dev, status.st_ino);
        if let Some((_, first)) = self.seen.get(&old_id) {
            // Another name of a file that is there already.
            fs::hard_link(to.join(first), &new)?;
            return Ok(None);
        }
        let entry = bu_sys::Entry {
            parent: None,
            name: &new,
        };
        let m = if status.is_file() {
            let mut from = old.open_read_nofollow()?;
            let was = from.metadata()?;
            if !was.is_file() {
                return Err(changed());
            }
            let mut file = entry.create_new(0o600)?;
            copy_text(&mut from, &mut file)?;
            attributes(&from, &self.from.join(name), &new, &was)?;
            unchanged(&from, &was)?;
            was
        } else {
            // It has no text, so what it is comes from the open directory twice.
            if status.is_symlink() {
                let target = old.read_link(1 << 16)?;
                entry.symlink(OsStr::from_bytes(&target))?;
            } else {
                entry.make_node(status.st_mode, status.st_rdev)?;
            }
            lchown(&new, Some(status.st_uid), Some(status.st_gid))?;
            if !status.is_symlink() {
                fs::set_permissions(&new, fs::Permissions::from_mode(status.st_mode & 0o7777))?;
            }
            let accessed = (status.st_atime, status.st_atime_nsec);
            let modified = (status.st_mtime, status.st_mtime_nsec);
            bu_sys::set_file_times(&new, accessed, modified, true)?;
            let now = old.status()?;
            let who = |m: &bu_sys::Status| (m.st_ino, m.st_mode, m.st_ctime, m.st_ctime_nsec);
            if who(&now) != who(&status) {
                return Err(changed());
            }
            let stamp = (status.st_size as u64, status.st_mtime, status.st_mtime_nsec);
            self.seen.insert(old_id, (stamp, name.to_owned()));
            return Ok(None);
        };
        self.seen.insert(id(&m), (stamp(&m), name.to_owned()));
        Ok(None)
    }

    /// A directory whose entries are all there gets its attributes.
    fn leave(&self, level: &Level, to: &Path) -> Io<()> {
        let new = to.join(&level.name);
        attributes(&level.old, &self.from.join(&level.name), &new, &level.was)?;
        unchanged(&level.old, &level.was)
    }

    /// Remove the old home. What is new there, or has changed since the copy,
    /// stays, and the answer is its names.
    pub fn remove(self) -> Vec<String> {
        let mut kept = vec![];
        if let Err(why) = self.clear(&mut kept) {
            kept.push(format!(
                "{}: {}",
                self.from.display(),
                bu_sys::errno::reason(&why)
            ));
        }
        kept
    }
    fn clear(&self, kept: &mut Vec<String>) -> Io<()> {
        let top = bu_sys::Entry {
            parent: None,
            name: &self.from,
        };
        let dir = top.open_directory()?;
        let was = dir.metadata()?;
        // Nobody else comes in by name from here on.
        fchown(&dir, Some(owner()), None)?;
        dir.set_permissions(fs::Permissions::from_mode(0o700))?;
        let mut note = |name: &Path, why: &str| {
            kept.push(format!("{}: {why}", self.from.join(name).display()));
        };
        let mut open = vec![level(&top, PathBuf::new())?];
        while let Some(outer) = open.last_mut() {
            let next = outer.names.pop();
            let Some(name) = next else {
                let Some(done) = open.pop() else { break };
                let (Some(above), Some(name)) = (open.last(), done.name.file_name()) else {
                    continue;
                };
                let entry = bu_sys::Entry {
                    parent: Some(&above.old),
                    name: Path::new(name),
                };
                match entry.remove(true) {
                    // What is in it has been named.
                    Err(why) if why.kind() != ErrorKind::DirectoryNotEmpty => {
                        note(&done.name, &bu_sys::errno::reason(&why));
                    }
                    _ => {}
                }
                continue;
            };
            let place = outer.name.join(&name);
            let entry = bu_sys::Entry {
                parent: Some(&outer.old),
                name: Path::new(&name),
            };
            let inner = || {
                let m = entry.status()?;
                if m.is_dir() {
                    let inner = level(&entry, place.clone())?;
                    if inner.was.mode() & 0o300 != 0o300 {
                        // Only root could empty it otherwise.
                        inner
                            .old
                            .set_permissions(fs::Permissions::from_mode(0o700))?;
                    }
                    return Ok(Some(inner));
                }
                let now = (m.st_size as u64, m.st_mtime, m.st_mtime_nsec);
                let copied = self.seen.get(&(m.st_dev, m.st_ino));
                if copied.is_none_or(|(then, _)| *then != now) {
                    return Err(std::io::Error::other("it is newer than the copy"));
                }
                entry.remove(false).map(|()| None)
            };
            match inner() {
                Ok(inner) => open.extend(inner),
                Err(why) => note(&place, &bu_sys::errno::reason(&why)),
            }
        }
        let left = top.remove(true);
        if left.is_err() {
            dir.set_permissions(fs::Permissions::from_mode(was.mode() & 0o7777))?;
            fchown(&dir, Some(was.uid()), Some(was.gid()))?;
        }
        match left {
            Err(why) if kept.is_empty() => Err(why),
            _ => Ok(()),
        }
    }
}

fn level(entry: &bu_sys::Entry, name: PathBuf) -> Io<Level> {
    let old = entry.open_directory()?;
    let was = old.metadata()?;
    let names = bu_sys::directory_names(&old)?;
    Ok(Level {
        old,
        was,
        name,
        names,
    })
}

/// Whether a file is as it was when its copy began.
fn unchanged(file: &File, was: &Metadata) -> Io<()> {
    let now = file.metadata()?;
    let ctime = |m: &Metadata| (m.ctime(), m.ctime_nsec());
    match (stamp(&now), ctime(&now)) == (stamp(was), ctime(was)) {
        true => Ok(()),
        false => Err(changed()),
    }
}

/// Where the next hole or the next data begins, if the system tells.
fn extent(_file: &File, _at: u64, _hole: bool) -> Io<Option<u64>> {
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    return bu_sys::seek_extent(_file, _at, _hole);
    #[cfg(not(any(target_os = "linux", target_os = "breenix")))]
    Err(ErrorKind::Unsupported.into())
}
/// Copy the text. Holes stay holes, so a sparse file does not fill the disk.
fn copy_text(from: &mut File, to: &mut File) -> Io<()> {
    let mut buffer = vec![0; 1 << 17];
    let (mut at, mut data_end) = (0, 0);
    loop {
        if at == data_end {
            match extent(from, at, false) {
                Ok(Some(start)) => {
                    at = start;
                    data_end = extent(from, at, true)?.unwrap_or(u64::MAX);
                }
                Ok(None) => break,
                Err(_) => data_end = u64::MAX,
            }
            from.seek(SeekFrom::Start(at))?;
            to.seek(SeekFrom::Start(at))?;
        }
        let most = (data_end - at).min(buffer.len() as u64) as usize;
        let count = from.read(&mut buffer[..most])?;
        if count == 0 {
            break;
        }
        to.write_all(&buffer[..count])?;
        at += count as u64;
    }
    // The end can be a hole.
    to.set_len(from.metadata()?.len())
}

/// Give a copy the owner, the extended attributes, the mode, and the times of an
/// open file or directory. A new owner takes away some of the others.
fn attributes(from: &File, path: &Path, to: &Path, m: &Metadata) -> Io<()> {
    lchown(to, Some(m.uid()), Some(m.gid()))?;
    for name in attribute_names(path)? {
        let value = whole(|buffer| xattr::get(from, &name, buffer))?;
        if let Err(why) = xattr::path::set(to, true, &name, &value) {
            // The system keeps this one itself.
            if name.starts_with(b"security.") && why.kind() == ErrorKind::PermissionDenied {
                continue;
            }
            let (name, why) = (String::from_utf8_lossy(&name), bu_sys::errno::reason(&why));
            return Err(std::io::Error::other(format!(
                "extended attribute {name}: {why}"
            )));
        }
    }
    fs::set_permissions(to, fs::Permissions::from_mode(m.mode() & 0o7777))?;
    let accessed = (m.atime(), m.atime_nsec());
    bu_sys::set_file_times(to, accessed, (m.mtime(), m.mtime_nsec()), true)
}
/// A directory can give what is made in it an ACL. Without one here, nothing in
/// the copy gets any but those of the old home.
fn without_acls(new: &Path) -> Io<()> {
    for name in attribute_names(new)? {
        if name.starts_with(b"system.posix_acl_") {
            xattr::path::remove(new, true, &name)?;
        }
    }
    Ok(())
}
fn attribute_names(path: &Path) -> Io<Vec<Vec<u8>>> {
    let names = match whole(|buffer| xattr::path::list(path, true, buffer)) {
        Err(why) if why.kind() == ErrorKind::Unsupported => return Ok(vec![]),
        names => names?,
    };
    let names = names.split(|&b| b == 0).filter(|name| !name.is_empty());
    // The kernel makes this one for each file.
    let names = names.filter(|name| *name != b"security.evm");
    Ok(names.map(<[u8]>::to_vec).collect())
}
/// A buffer is too short. The number is the same everywhere.
const ERANGE: i32 = 34;
/// All that a call has to say. A buffer that is too short is ERANGE, or on
/// FreeBSD one of the errors that bu-sys gives.
fn whole(read: impl Fn(&mut [u8]) -> Io<usize>) -> Io<Vec<u8>> {
    let mut buffer = vec![0; 1 << 12];
    loop {
        match read(&mut buffer) {
            Ok(count) => {
                buffer.truncate(count);
                return Ok(buffer);
            }
            Err(why)
                if buffer.len() < 1 << 24
                    && (why.raw_os_error() == Some(ERANGE)
                        || matches!(why.kind(), ErrorKind::InvalidData | ErrorKind::WriteZero)) =>
            {
                buffer.resize(buffer.len() * 8, 0);
            }
            Err(why) => return Err(why),
        }
    }
}

/// The mounts that this process sees, as proc_pid_mountinfo(5) has them.
fn table() -> Result<Vec<u8>> {
    const TABLE: &str = "/proc/self/mountinfo";
    let table = fs::read(TABLE).and_then(|table| match table.is_empty() {
        true => Err(ErrorKind::UnexpectedEof.into()),
        false => Ok(table),
    });
    table.map_err(|why| format!("{TABLE}: {}", bu_sys::errno::reason(&why)))
}
/// The place of each mount, and the kind of its file system.
pub fn mounted() -> Result<Vec<(PathBuf, Vec<u8>)>> {
    if !cfg!(any(target_os = "linux", target_os = "breenix")) {
        return Ok(vec![]);
    }
    let table = table().map_err(|why| format!("cannot tell what is mounted: {why}"))?;
    let mount = |line: &[u8]| {
        let mut fields = line.split(|&b| b == b' ');
        let place = PathBuf::from(OsString::from_vec(unescaped(fields.nth(4)?)));
        // The fields after the sixth end with a dash.
        fields.find(|field| *field == b"-")?;
        Some((place, fields.next()?.to_vec()))
    };
    Ok(table.split(|&b| b == b'\n').filter_map(mount).collect())
}

/// A mount point below a directory, or the directory itself if what is mounted there
/// is not a file system of its own: a part of one, or one that is mounted in another
/// place too. That has another name then, and is not part of the home. A bind mount
/// shows only in this list, which Linux and Breenix have. Without the list nobody
/// knows, so nothing may be removed there.
///
/// In another root directory, as after chroot(1), the list has only the mounts below
/// that root. The one of the first process can have the others. Where that does not
/// tell either, a file system of its own counts as one that is mounted elsewhere.
pub fn mounted_in(dir: &Path) -> Result<Option<PathBuf>> {
    if !cfg!(any(target_os = "linux", target_os = "breenix")) {
        return Ok(None);
    }
    let dir = io(fs::canonicalize(dir))?;
    let table = table().map_err(|why| format!("cannot tell what is mounted in {}: {why}", dir.display()))?;
    let wide = fs::read("/proc/1/mountinfo").unwrap_or_default();
    let same = |one: Metadata| fs::metadata("/").is_ok_and(|own| id(&own) == id(&one));
    let whole = fs::metadata("/proc/1/root").is_ok_and(same);
    let space = |of: &str| fs::read_link(format!("/proc/{of}/ns/mnt")).ok();
    let shared = space("self").is_some_and(|own| space("1") == Some(own));
    let (own, wide) = (mounts(&table), mounts(&wide));
    let whole = whole && !(shared && other_root(&own, &wide));
    Ok(foreign(&own, &wide, whole, &dir))
}
/// Whether the root directory of this process is another mount than that of the first
/// one, in the same space of mounts. It can be the same directory all the same: a bind
/// mount of the root, whose own mounts are elsewhere.
fn other_root(own: &[Mount], wide: &[Mount]) -> bool {
    let root = |list: &[Mount]| {
        let last = list.iter().rfind(|mount| mount.place == Path::new("/"));
        last.map(|mount| mount.number.clone())
    };
    root(own) != root(wide)
}
struct Mount {
    /// It is the same for every process that has this mount.
    number: Vec<u8>,
    device: Vec<u8>,
    /// Whether it is only a part of its file system.
    part: bool,
    place: PathBuf,
}
/// proc_pid_mountinfo(5): the number, that of the mount above it, the device, the
/// part of its file system, and the place of each mount.
fn mounts(table: &[u8]) -> Vec<Mount> {
    let mount = |line: &[u8]| {
        let mut fields = line.split(|&b| b == b' ');
        Some(Mount {
            number: fields.next()?.to_vec(),
            device: fields.nth(1)?.to_vec(),
            part: fields.next()? != b"/",
            place: PathBuf::from(OsString::from_vec(unescaped(fields.next()?))),
        })
    };
    table.split(|&b| b == b'\n').filter_map(mount).collect()
}
/// The answer of `mounted_in` from the list of this process and that of the first
/// one. This one's is `whole` if both have the same root directory.
fn foreign(own: &[Mount], wide: &[Mount], whole: bool, dir: &Path) -> Option<PathBuf> {
    let elsewhere = |mount: &Mount| {
        let mut others = own.iter().filter(|other| other.device == mount.device);
        if others.any(|other| other.place != dir) {
            return true;
        }
        if whole {
            return false;
        }
        // Without this very mount, the first process has other ones altogether.
        let mut same = wide.iter().filter(|other| other.device == mount.device);
        !wide.iter().any(|other| other.number == mount.number)
            || same.any(|other| other.number != mount.number)
    };
    let found = own.iter().find(|mount| {
        mount.place.starts_with(dir) && (mount.place != dir || mount.part || elsewhere(mount))
    });
    found.map(|mount| mount.place.clone())
}
/// proc(5): a blank, a line break, or a backslash is a backslash and three octal
/// digits there.
fn unescaped(field: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    let mut rest = field;
    while let Some((&byte, tail)) = rest.split_first() {
        rest = tail;
        let digits = tail.get(..3).filter(|_| byte == b'\\');
        let number = digits.and_then(|d| u8::from_str_radix(std::str::from_utf8(d).ok()?, 8).ok());
        out.push(number.unwrap_or(byte));
        if number.is_some() {
            rest = &tail[3..];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{FileExt, symlink};

    #[test]
    fn a_home_is_copied_and_only_the_copied_part_goes() {
        let top = std::env::temp_dir().join(format!("bu-accounts-carry-{}", std::process::id()));
        let (old, new) = (top.join("old"), top.join("new"));
        fs::create_dir_all(old.join("dir/inner")).unwrap();
        fs::write(old.join("dir/one"), "text").unwrap();
        fs::hard_link(old.join("dir/one"), old.join("two")).unwrap();
        symlink("/etc/passwd", old.join("link")).unwrap();
        fs::hard_link(old.join("link"), old.join("link2")).unwrap();
        fs::write(old.join("changes"), "before").unwrap();
        let sparse = File::create(old.join("sparse")).unwrap();
        sparse.write_all_at(b"end", 40 << 20).unwrap();
        sparse.set_len(80 << 20).unwrap();
        let fifo = old.join("fifo");
        let pipe = bu_sys::Entry {
            parent: None,
            name: &fifo,
        };
        pipe.make_node(0o010640, 0).unwrap();
        for (name, mode) in [("dir/one", 0o4711), ("dir/inner", 0o1777), ("dir", 0o500)] {
            bu_sys::set_file_times(&old.join(name), (5, 6), (7, 8000), true).unwrap();
            fs::set_permissions(old.join(name), fs::Permissions::from_mode(mode)).unwrap();
        }
        bu_sys::set_file_times(&old.join("link"), (1, 2), (3, 4000), true).unwrap();
        fs::create_dir(&new).unwrap();
        let copied = Copied::new(&old, &new).unwrap();
        for name in [
            "",
            "dir",
            "dir/one",
            "dir/inner",
            "two",
            "link",
            "link2",
            "sparse",
            "fifo",
            "changes",
        ] {
            let [was, now] = [&old, &new].map(|top| fs::symlink_metadata(top.join(name)).unwrap());
            let all = |m: &Metadata| (m.mode(), m.uid(), m.gid(), m.mtime(), m.mtime_nsec());
            assert_eq!(all(&was), all(&now), "{name}");
            assert!(
                was.is_dir() || (was.nlink(), was.len()) == (now.nlink(), now.len()),
                "{name}"
            );
        }
        assert_eq!(
            fs::read_link(new.join("link")).unwrap(),
            Path::new("/etc/passwd")
        );
        assert_eq!(
            fs::read(old.join("sparse")).unwrap(),
            fs::read(new.join("sparse")).unwrap()
        );

        // What the copy does not have stays.
        fs::set_permissions(old.join("dir"), fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(old.join("changes"), "afterwards").unwrap();
        fs::write(old.join("dir/late"), "text").unwrap();
        let mut kept = copied.remove();
        kept.sort();
        let said = ["changes", "dir/late"]
            .map(|name| format!("{}: it is newer than the copy", old.join(name).display()));
        assert_eq!(kept, said);
        assert_eq!(fs::read(old.join("changes")).unwrap(), b"afterwards");
        let names = |dir: &Path| fs::read_dir(dir).unwrap().count();
        assert_eq!((names(&old), names(&old.join("dir"))), (2, 1));
        fs::remove_dir_all(&old).unwrap();
        // And without such things nothing does.
        fs::create_dir(&old).unwrap();
        assert!(Copied::new(&new, &old).unwrap().remove().is_empty());
        assert!(!new.exists() && old.join("dir/one").exists());
        fs::set_permissions(old.join("dir"), fs::Permissions::from_mode(0o700)).unwrap();
        fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn mount_points_have_escapes() {
        assert_eq!(unescaped(b"/a\\040b\\134c\\09"), b"/a b\\c\\09");
    }

    /// A whole file system in a home shows no part, whether or not it has another place.
    #[test]
    fn a_file_system_of_two_places_is_not_the_home() {
        let table = b"20 1 8:1 / / rw - ext4 /dev/sda1 rw\n21 20 8:2 / /srv/data rw - ext4 /dev/sdb1 rw\n\
            22 20 8:2 / /home/ann rw - ext4 /dev/sdb1 rw\n23 20 8:3 / /home/bob rw - ext4 /dev/sdc1 rw\n\
            24 20 8:1 /srv/part /home/cat rw - ext4 /dev/sda1 rw\n25 20 0:9 / /home/dan/in rw - tmpfs none rw\n";
        let all = mounts(table);
        let of = |home: &str| foreign(&all, &[], true, Path::new(home));
        for home in ["/home/ann", "/home/cat"] {
            assert_eq!(of(home), Some(home.into()));
        }
        assert_eq!(of("/home/dan"), Some("/home/dan/in".into()));
        assert_eq!([of("/home/bob"), of("/home/eve")], [None, None]);

        // In another root directory, /home/ann and /home/bob are all there is.
        let inside = b"22 20 8:2 / /home/ann rw - ext4 /dev/sdb1 rw\n23 20 8:3 / /home/bob rw - ext4 /dev/sdc1 rw\n";
        let inside = mounts(inside);
        let of = |wide, home: &str| foreign(&inside, wide, false, Path::new(home));
        assert_eq!(of(&all, "/home/ann"), Some("/home/ann".into()));
        assert_eq!(of(&all, "/home/bob"), None);
        // A bind mount of the root is that directory, and another mount.
        let bound = mounts(b"30 20 8:1 / / rw - ext4 /dev/sda1 rw\n23 30 8:3 / /home/bob rw - ext4 /dev/sdc1 rw\n");
        assert_eq!([&bound, &all].map(|own| other_root(own, &all)), [true, false]);
        // The first process has a list of its own, or nobody may read it.
        let other = mounts(b"9 1 8:3 / /home/bob rw - ext4 /dev/sdc1 rw\n");
        for wide in [&other[..], &[]] {
            assert_eq!(of(wide, "/home/bob"), Some("/home/bob".into()));
        }
    }
}
