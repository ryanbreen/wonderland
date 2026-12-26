//! The mounts that a process sees, to tell what file system a file is on without a look at
//! the file.
use super::{patience::Patience, File, Id, Place};
use bu_mount::Mount;
use bu_proc::Proc;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fs, io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    rc::Rc,
};

/// Whether another process answers for the files of a mount, by FUSE.
fn fuse(mount: &Mount) -> bool {
    let kind = mount.kind.to_str();
    kind.is_some_and(|kind| kind.starts_with("fuse.") || matches!(kind, "fuse" | "fuseblk"))
}
/// Whether a mount is a server's, which the kernel may ask even for what it knows.
#[cfg(target_os = "linux")]
pub(crate) fn served(mount: &Mount) -> bool {
    remote(mount) && !fuse(mount)
}
/// Whether a path is there and leads through no symbolic link, so that nothing on the way is
/// elsewhere than it says. The names that proc(5) gives have no links in them.
pub(crate) fn plain(path: &Path) -> bool {
    let mut parts: Vec<_> = path.ancestors().collect();
    parts.reverse();
    parts
        .iter()
        .all(|part| part.symlink_metadata().is_ok_and(|m| !m.is_symlink()))
}
/// Whether a server or another process answers for the files of a mount. One that does not
/// leaves every question about them waiting.
pub fn remote(mount: &Mount) -> bool {
    let Some(kind) = mount.kind.to_str() else {
        return false;
    };
    fuse(mount)
        || matches!(
            kind,
            "9p" | "acfs"
                | "afpfs"
                | "afs"
                | "beegfs"
                | "ceph"
                | "cifs"
                | "coda"
                | "davfs"
                | "gfs"
                | "gfs2"
                | "glusterfs"
                | "gpfs"
                | "lustre"
                | "macfuse"
                | "ncpfs"
                | "nfs"
                | "nfs4"
                | "ocfs2"
                | "orangefs"
                | "osxfuse"
                | "panfs"
                | "prl_fs"
                | "pvfs2"
                | "smb3"
                | "smbfs"
                | "vboxsf"
                | "virtiofs"
                | "vmhgfs"
                | "webdav"
        )
}

const CONNECTIONS: &str = "/sys/fs/fuse/connections";

#[derive(Default)]
pub struct Mounts(pub Vec<Mount>);
impl Mounts {
    /// What a process sees, or this one. Without proc_pid_mountinfo(5) there are only names.
    pub fn read(p: &Proc, pid: Option<u32>) -> Self {
        if p.native() {
            // There all processes see the same.
            let mounts = pid.is_none().then(bu_mount::mounts);
            return Self(mounts.and_then(Result::ok).unwrap_or_default());
        }
        let own = p.procfs().join("self/mountinfo");
        let file = pid.map_or(own, |pid| p.process(pid).join("mountinfo"));
        let rows = |file: &Path, numbers| bu_mount::parse(&fs::read(file).ok()?, numbers).ok();
        let names = || rows(&p.procfs().join("mounts"), false).filter(|_| pid.is_none());
        Self(rows(&file, true).or_else(names).unwrap_or_default())
    }
    /// The devices of the file systems of some types.
    pub fn devices(&self, types: &[&str]) -> HashSet<(u64, u64)> {
        let wanted = self.0.iter().filter(|m| types.iter().any(|t| m.kind == *t));
        wanted.filter_map(|m| m.device).collect()
    }
    /// The mount that has a path. A later one hides what is below its mount point.
    pub fn over(&self, path: &Path) -> Option<&Mount> {
        let above = || self.0.iter().filter(|m| path.starts_with(&m.target));
        let mut mount = above()
            .filter(|m| {
                !self
                    .0
                    .iter()
                    .any(|other| other.id != m.id && other.id == m.parent)
            })
            .max_by_key(|m| m.target.len())?;
        // The first mount on the way down from the last one. A circle in the table ends.
        for _ in 0..self.0.len() {
            let below = above().filter(|m| m.id.is_some() && m.parent == mount.id);
            match below
                .filter(|m| m.id != mount.id)
                .min_by_key(|m| m.target.len())
            {
                Some(next) => mount = next,
                None => break,
            }
        }
        Some(mount)
    }
    /// The device number that the files on a mount have, which on btrfs is not that of the
    /// mount. None if the mount point leads to another file system now, such as one that was
    /// mounted over it.
    pub fn files_on(&self, mount: &Mount, patience: &Patience) -> Option<(u64, u64)> {
        if remote(mount) {
            return mount.device;
        }
        let Some(id) = mount.id else {
            // Without numbers there is only the order in which they were mounted.
            let at = self.0.iter().position(|m| std::ptr::eq(m, mount))?;
            let hidden = |m: &Mount| Path::new(&mount.target).starts_with(&m.target);
            let meta = || {
                let target = Path::new(&mount.target);
                patience.name(fs::metadata, target, self).ok()
            };
            return (!self.0[at + 1..].iter().any(hidden))
                .then(meta)?
                .map(|m| Id::of(&m).device);
        };
        let target = Path::new(&mount.target);
        // What covers it can be a server, which has nothing to say here.
        if self.over(target).is_none_or(|top| top.id != Some(id)) {
            return None;
        }
        let (held, file) = patience.name(held, target, self).ok()?;
        (held == Some(id)).then(|| Id::of(&file).device)
    }
    /// Whether the kernel has a file system of NFS or FUSE that is not in this table, such as
    /// one that was detached while in use. /proc/fs/nfsfs/volumes has the device number in its
    /// fourth column, and the name of a connection of FUSE is the device number of the kernel,
    /// where the minor number has 20 bits. The two are apart, NFS first.
    pub fn strays(&self, p: &Proc) -> [bool; 2] {
        let known = |n: u64| {
            let device = Some((n >> 20, n & 0xf_ffff));
            self.0.iter().any(|m| m.device == device)
        };
        let volumes = p.read("fs/nfsfs/volumes").unwrap_or_default();
        let volumes = String::from_utf8_lossy(&volumes);
        let mut nfs = volumes.lines().filter_map(|line| {
            let device = line.split_whitespace().nth(3)?;
            device.strip_prefix("0:")?.parse().ok()
        });
        let live = p.procfs() == Path::new("/proc");
        let list = live.then(|| fs::read_dir(CONNECTIONS).ok());
        let mut fuse = list.flatten().into_iter().flatten();
        let fuse = fuse.any(|entry| {
            let name = entry.ok().map(|entry| entry.file_name());
            let minor = name.and_then(|name| name.to_str()?.parse().ok());
            minor.is_some_and(|minor| !known(minor))
        });
        [nfs.any(|minor| !known(minor)), fuse]
    }
    /// Whether the kernel has FUSE, but does not say here which file systems of it there are. In
    /// many a container the directory for them is there, and nothing is mounted on it.
    pub fn untold(&self, p: &Proc) -> bool {
        let directory = Path::new(CONNECTIONS);
        p.procfs() == Path::new("/proc") && self.on(directory).is_none() && directory.is_dir()
    }
    fn at(&self, place: &Place) -> Option<&Mount> {
        match place {
            Place { mount: Some(_), .. } => self.0.iter().find(|m| m.id == place.mount),
            Place {
                device: Some(_), ..
            } => self.0.iter().find(|m| m.device == place.device),
            Place { path, .. } => self.over(path),
        }
    }
    /// Whether something is mounted on what a full path leads to. A mount below one that was
    /// covered since is still in the table, and the path leads past it.
    pub fn top(&self, path: &Path) -> bool {
        self.over(path)
            .is_some_and(|m| path == Path::new(&m.target))
    }
    /// Whether something is mounted on a file, by the number of its mount and its name, as
    /// `placed` has them. Without numbers in the table the name has to do.
    pub fn point(&self, number: Option<u64>, name: &Path) -> bool {
        if number.is_none() || self.0.iter().all(|m| m.id.is_none()) {
            return self.top(name);
        }
        let mut on = self.0.iter().filter(|m| name == Path::new(&m.target));
        on.any(|m| m.id == number)
    }
    /// The mount on a directory. A later one hides those before it.
    pub fn on(&self, path: &Path) -> Option<&Mount> {
        self.0.iter().rev().find(|m| path == Path::new(&m.target))
    }
    /// Whether `wanted` picks one of the mounts.
    pub fn any(&self, wanted: &dyn Fn(&Mount) -> bool) -> bool {
        self.0.iter().any(wanted)
    }
    /// Whether a path is on one of the mounts that `wanted` picks.
    pub fn has(&self, path: &Path, wanted: &dyn Fn(&Mount) -> bool) -> bool {
        // They are few, and most paths are below none of them.
        self.0
            .iter()
            .any(|m| path.starts_with(&m.target) && wanted(m))
            && self.over(path).is_some_and(wanted)
    }
}

/// The mount namespaces that processes are in, each with its table, which is read once.
pub struct Spaces {
    /// That of this process.
    own: Option<PathBuf>,
    others: RefCell<HashMap<PathBuf, Rc<Mounts>>>,
}
impl Spaces {
    pub fn new(p: &Proc) -> Self {
        Self {
            own: Self::of(p, "self"),
            others: RefCell::default(),
        }
    }
    /// The namespace of a process, or of "self", if this one may look into it.
    fn of(p: &Proc, id: &str) -> Option<PathBuf> {
        p.read_link(format!("{id}/ns/mnt")).ok()
    }
}
/// The number of the mount that a path leads to, and the attributes of the same file.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub(crate) fn held(path: PathBuf) -> io::Result<(Option<u64>, fs::Metadata)> {
    let (number, file) = opened(&path)?;
    Ok((number, file.metadata()?))
}
/// The same number alone. A file system of FUSE is not asked about it, and none about the
/// working directory.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn number(path: PathBuf) -> io::Result<Option<u64>> {
    Ok(opened(&path)?.0)
}
/// The same number, the name that the kernel has for where the path leads, and the attributes,
/// all of one file, whatever becomes of the path meanwhile. The name goes by the way there, and
/// not by what was mounted over a part of it since.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn placed(path: PathBuf) -> io::Result<(Option<u64>, PathBuf, fs::Metadata)> {
    use std::os::fd::AsRawFd;
    let (number, file) = opened(&path)?;
    let name = fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
    Ok((number, name, file.metadata()?))
}
#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn opened(path: &Path) -> io::Result<(Option<u64>, fs::File)> {
    use std::os::fd::AsRawFd;
    let file = bu_sys::pin(path)?;
    let info = fs::read(format!("/proc/self/fdinfo/{}", file.as_raw_fd()))?;
    Ok((super::mount(&info), file))
}
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub(crate) fn held(path: PathBuf) -> io::Result<(Option<u64>, fs::Metadata)> {
    Ok((None, fs::metadata(path)?))
}
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn number(_path: PathBuf) -> io::Result<Option<u64>> {
    Ok(None)
}
/// Nothing here holds a file without opening it, so the name has to lead to the same file.
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn placed(path: PathBuf) -> io::Result<(Option<u64>, PathBuf, fs::Metadata)> {
    let file = fs::metadata(&path)?;
    let name = fs::canonicalize(path)?;
    if Id::of(&fs::metadata(&name)?) != Id::of(&file) {
        return Err(io::Error::other("the path changed during lookup"));
    }
    Ok((None, name, file))
}

/// The tables of a process and of this one. The process can have mounts of its own, and one
/// with another root can hold files from outside of it.
pub struct Both<'a> {
    pub theirs: Rc<Mounts>,
    pub own: &'a Mounts,
    /// Whether these are the mounts of macOS or FreeBSD, which hide none that is in use.
    pub native: bool,
}
impl<'a> Both<'a> {
    /// The tables for the files of a process or a thread. Most see what this one does. One
    /// that this process may not look into has no table of its own here, unless `whole`.
    pub fn of(p: &Proc, id: u32, own: &'a Mounts, spaces: &Spaces, whole: bool) -> Self {
        let read = || Rc::new(Mounts::read(p, Some(id)));
        let theirs = match Spaces::of(p, &id.to_string()) {
            theirs if theirs.is_some() && theirs == spaces.own => None,
            Some(theirs) => {
                let mut others = spaces.others.borrow_mut();
                Some(others.entry(theirs).or_insert_with(read).clone())
            }
            None => whole.then(read),
        };
        Self {
            theirs: theirs.unwrap_or_default(),
            own,
            native: p.native(),
        }
    }
    fn tables(&self) -> [&Mounts; 2] {
        [&self.theirs, self.own]
    }
    /// Whether `wanted` picks a mount that this process or the other one sees.
    pub fn any(&self, wanted: &dyn Fn(&Mount) -> bool) -> bool {
        self.tables().iter().any(|table| table.any(wanted))
    }
    /// Whether the process has mounts of its own.
    pub fn apart(&self) -> bool {
        !self.theirs.0.is_empty()
    }
    /// The mount that has a file, if `wanted` picks it.
    pub fn find(&self, place: &Place, wanted: &dyn Fn(&Mount) -> bool) -> Option<&Mount> {
        let mut mounts = self
            .tables()
            .into_iter()
            .filter_map(|table| table.at(place));
        mounts.find(|m| wanted(m))
    }
    /// Whether a file is on a mount that is in neither table: one that was detached, or that
    /// a third process sees. memfd_create(2) has one that the kernel keeps to itself, and
    /// devices are open in many a container from outside.
    pub fn foreign(&self, place: &Place) -> bool {
        let path = place.path.as_os_str().as_bytes();
        let kept = path.starts_with(b"/memfd:") || path.starts_with(b"/dev/");
        place.mount.is_some()
            && !self.own.0.is_empty()
            // One that is out of reach has "(unreachable)" before its name.
            && path.contains(&b'/')
            && !kept
            && self.find(place, &|_| true).is_none()
    }
    /// The device of the devpts(5) that a pseudoterminal is from. Each instance counts from
    /// 0. /dev/ptmx opens a terminal of the one on "pts" beside it, and an instance has a
    /// ptmx of its own too.
    pub fn terminals(&self, file: &File) -> Option<(u64, u64)> {
        if self.own.0.is_empty() {
            return None;
        }
        let place = file.place();
        if !matches!(file.rdev, Some((5, _))) {
            return place.device;
        }
        let beside = file.path.parent()?.join("pts");
        let table = self.tables().into_iter().find(|table| {
            let number = |m: &Mount| m.id.is_some() && m.id == place.mount;
            table.0.iter().any(number)
        });
        let mount = table.and_then(|table| table.over(&beside));
        let instance = mount.filter(|m| m.kind == "devpts" && beside.as_os_str() == m.target);
        instance.and_then(|m| m.device).or(place.device)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mount_over_a_path() {
        let table = |text: &str| Mounts(bu_mount::parse(text.as_bytes(), true).unwrap());
        // 4 hides 3, and 6 was moved below a mount that is younger.
        let mounts = table(
            "1 1 0:1 / / rw - ext4 a rw\n3 1 0:3 / /a/b rw - ext4 b rw\n\
             4 1 0:4 / /a rw - nfs4 s:/ rw\n6 7 0:6 / /m/n rw - nfs4 s:/ rw\n\
             7 1 0:7 / /m rw - ext4 c rw\n8 7 0:8 / /m/n/o rw - ext4 d rw\n",
        );
        for (path, id) in [
            ("/", 1),
            ("/ab", 1),
            ("/a/b/c", 4),
            ("/m", 7),
            ("/m/n/x", 6),
        ] {
            let found = mounts.over(Path::new(path));
            assert_eq!(found.and_then(|m| m.id), Some(id), "{path}");
        }
        // 3 is out of reach.
        for (path, expected) in [
            ("/a", true),
            ("/a/b", false),
            ("/m/n", true),
            ("/m/x", false),
        ] {
            assert_eq!(mounts.top(Path::new(path)), expected, "{path}");
        }
        assert!(mounts.has(Path::new("/a/b"), &remote));
        assert!(!mounts.has(Path::new("/m"), &remote));
        // Each is above the other.
        let circle = table("1 2 0:1 / / rw - x x rw\n2 1 0:2 / /b rw - x x rw\n");
        assert!(circle.over(Path::new("/b")).is_none());
    }

    /// A mount point that is covered leads to another file system.
    #[test]
    fn the_files_on_a_covered_mount() {
        let table = "/dev/a / ext4 rw 0 0\n/dev/b / btrfs rw 0 0\n";
        let mounts = Mounts(bu_mount::parse(table.as_bytes(), false).unwrap());
        let patience = Patience::default();
        let there = fs::metadata("/").map(|m| Id::of(&m).device).ok();
        assert_eq!(mounts.files_on(&mounts.0[0], &patience), None);
        assert_eq!(mounts.files_on(&mounts.0[1], &patience), there);
        // Whoever serves the files can call them another's.
        let far = "1 0 0:7 / / rw - fuse.x /dev/a rw\n";
        let far = Mounts(bu_mount::parse(far.as_bytes(), true).unwrap());
        assert_eq!(far.files_on(&far.0[0], &patience), Some((0, 7)));
    }
    /// A link on the way can lead to a server.
    #[test]
    fn a_path_without_links() {
        let folder = std::env::temp_dir().canonicalize().unwrap();
        let folder = folder.join(format!("bu-holds-plain-{}", std::process::id()));
        fs::create_dir_all(folder.join("there")).unwrap();
        std::os::unix::fs::symlink("there", folder.join("link")).unwrap();
        fs::write(folder.join("there/file"), "").unwrap();
        for (name, expected) in [
            ("there/file", true),
            ("link/file", false),
            ("link", false),
            ("gone", false),
        ] {
            assert_eq!(plain(&folder.join(name)), expected, "{name}");
        }
        fs::remove_dir_all(folder).unwrap();
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn a_mount_by_its_number() {
        let mut mounts = Mounts::read(&Proc::new("/"), None);
        let proc = mounts.on(Path::new("/proc")).unwrap().clone();
        let there = fs::metadata("/proc").map(|m| Id::of(&m).device).ok();
        assert_eq!(mounts.files_on(&proc, &Patience::default()), there);
        mounts.0.clear();
        let other = Mount {
            id: proc.id.map(|id| id + 1_000_000),
            ..proc
        };
        assert_eq!(mounts.files_on(&other, &Patience::default()), None);
    }
}
