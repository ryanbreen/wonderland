//! The mounts that a process sees, to tell what file system a file is on without a look at
//! the file.
use bu_holds::{File, Place};
use bu_mount::Mount;
use bu_proc::Proc;
use std::{collections::HashSet, fs, os::unix::ffi::OsStrExt, path::Path};

/// Types whose files a server or another process answers for. One that does not leaves every
/// question about its files waiting.
const REMOTE: &str = "9p acfs afpfs afs beegfs ceph cifs coda davfs fuse fuseblk gfs gfs2 \
    glusterfs gpfs lustre macfuse ncpfs nfs nfs4 ocfs2 orangefs osxfuse panfs prl_fs pvfs2 \
    smb3 smbfs vboxsf virtiofs vmhgfs webdav";

pub fn remote(mount: &Mount) -> bool {
    mount.kind.as_bytes().starts_with(b"fuse.")
        || REMOTE.split_whitespace().any(|name| mount.kind == name)
}

#[derive(Default)]
pub struct Mounts(Vec<Mount>);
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
    /// Every mount point, with the number of its device.
    pub fn list(&self) -> impl Iterator<Item = (&[u8], u64)> {
        let packed = crate::output::packed;
        let rows = self.0.iter();
        rows.filter_map(move |m| Some((m.target.as_bytes(), packed(m.device?))))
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
    fn at(&self, place: &Place) -> Option<&Mount> {
        match place {
            Place { mount: Some(_), .. } => self.0.iter().find(|m| m.id == place.mount),
            Place {
                device: Some(_), ..
            } => self.0.iter().find(|m| m.device == place.device),
            Place { path, .. } => self.over(path),
        }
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

/// The tables of a process and of this one. The process can have mounts of its own, and one
/// with another root can hold files from outside of it.
pub struct Both<'a> {
    pub theirs: Mounts,
    pub own: &'a Mounts,
}
impl Both<'_> {
    fn tables(&self) -> [&Mounts; 2] {
        [&self.theirs, self.own]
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
            && path.starts_with(b"/")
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
        assert!(mounts.has(Path::new("/a/b"), &remote));
        assert!(!mounts.has(Path::new("/m"), &remote));
        // Each is above the other.
        let circle = table("1 2 0:1 / / rw - x x rw\n2 1 0:2 / /b rw - x x rw\n");
        assert!(circle.over(Path::new("/b")).is_none());
    }
}
