//! Files that hold a filesystem, which a loop device shows as a block device.
use crate::{
    options::{Options, BIND, MOVE, READ_ONLY, REMOUNT},
    request::{canonical, refused, Failure},
};
use bu_loop::{Held, Loops, NoDevice, System};
use bu_mount::Mount;
use bu_sys::loopdev::{self, Setup};
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::ErrorKind,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

/// The options that set up a loop device. The first of each counts.
#[derive(Default)]
pub struct Words {
    asked: bool,
    device: Option<OsString>,
    offset: Option<OsString>,
    size_limit: Option<OsString>,
    refused: bool,
}

impl Words {
    /// Take no file for an image: X-mount.noloop.
    pub fn refuse(&mut self) {
        self.refused = true;
    }

    /// Take the word if it is one of these options.
    pub fn take(&mut self, word: &[u8]) -> bool {
        let (name, value) = match word.iter().position(|&b| b == b'=') {
            Some(i) => (&word[..i], &word[i + 1..]),
            None => (word, &b""[..]),
        };
        let first = match name {
            b"loop" => &mut self.device,
            b"offset" => &mut self.offset,
            b"sizelimit" => &mut self.size_limit,
            _ => return false,
        };
        self.asked = true;
        first.get_or_insert_with(|| OsStr::from_bytes(value).into());
        true
    }
}

/// The part of a file to mount.
pub struct Image<'a> {
    file: &'a Path,
    device: Option<PathBuf>,
    offset: u64,
    size_limit: u64,
    read_only: bool,
}

/// Filesystems that no device holds. The kernel lists more of them.
const WITHOUT_DEVICE: &[&str] = &[
    "none", "tmpfs", "ramfs", "devtmpfs", "proc", "sysfs", "devpts", "mqueue", "cgroup", "cgroup2",
    "overlay", "autofs", "nfs", "nfs4", "cifs", "smb3", "smb", "ceph", "fuse", "9p", "virtiofs",
];

pub fn has_device(kind: &OsStr) -> bool {
    let nodev = |line: &str| {
        line.strip_prefix("nodev\t")
            .is_some_and(|name| kind == name)
    };
    let known = fs::read_to_string("/proc/filesystems").unwrap_or_default();
    !WITHOUT_DEVICE.iter().any(|name| kind == *name)
        && !kind.as_bytes().starts_with(b"fuse.")
        && !known.lines().any(nodev)
}

/// Types whose source in fstab counts only as it is written there, as Debian's mount showed for
/// each. Any other type has a path there that can lead through a symbolic link, also one that is
/// unknown, and also most of those after fuse. in a type such as fuse.bindfs.
const LITERAL_SOURCE: &str = "\
    9p afs anon_inodefs apparmorfs autofs bdev binder binfmt_misc bpf cgroup cgroup2 cifs \
    configfs cpuset debugfs devfs devpts devtmpfs dlmfs dmabuf drm efivarfs fuse \
    fuse.archivemount fuse.curlftpfs fuse.dumpfs fuse.encfs fuse.gvfs-fuse-daemon \
    fuse.gvfsd-fuse fuse.lxcfs fuse.portal fuse.sshfs fuse.vmware-vmblock fusectl glusterfs \
    hugetlbfs mqueue ncpfs none nsfs overlay pidfs pipefs proc pstore ramfs resctrl rootfs \
    rpc_pipefs securityfs selinuxfs smackfs smb3 smbfs sockfs spufs sysfs tmpfs tracefs vboxsf \
    virtiofs";

/// Whether a symbolic link can lead from the source given to that of a line of this type.
pub fn follows_links(kind: &OsStr) -> bool {
    !kind.as_bytes().starts_with(b"nfs") && !LITERAL_SOURCE.split(' ').any(|name| kind == name)
}

impl<'a> Image<'a> {
    /// The image that these options ask for, or None for any other source. An
    /// option that is no number is the error.
    pub fn of(
        source: &'a OsStr,
        kind: &OsStr,
        opts: &'a Options,
    ) -> Result<Option<Self>, OsString> {
        let words = &opts.image;
        let file = Path::new(source);
        let whole = || fs::metadata(file).is_ok_and(|node| node.is_file() && node.len() > 1024);
        if opts.flags & (BIND | MOVE | REMOUNT) != 0
            || !has_device(kind)
            || words.refused
            || !words.asked && !whole()
        {
            return Ok(None);
        }
        let number = |name: &str, value: &Option<OsString>| match value {
            Some(text) if !text.is_empty() => bu_intarg::size(text).map_err(|_| {
                let mut word = OsString::from(name);
                word.push(text);
                word
            }),
            _ => Ok(0),
        };
        let device = words.device.as_ref().filter(|name| !name.is_empty());
        Ok(Some(Self {
            file,
            device: device.map(|name| bu_loop::path(name)),
            offset: number("offset=", &words.offset)?,
            size_limit: number("sizelimit=", &words.size_limit)?,
            read_only: opts.flags & READ_ONLY != 0,
        }))
    }

    /// Whether the image is mounted on `target`.
    pub fn is_on(&self, target: &OsStr, active: &[Mount]) -> bool {
        let there = active.iter().filter(|m| m.target == target);
        let there: Vec<_> = there.filter_map(|m| m.device).collect();
        if there.is_empty() {
            return false;
        }
        let mut kernel = System;
        let mut loops = Loops {
            root: Path::new("/"),
            kernel: &mut kernel,
        };
        let part = (self.offset, self.size_limit);
        let shown = loops.overlapping(self.file, part.0, part.1);
        let mut same = shown.iter().filter(|device| device.part() == part);
        same.any(|device| device.id().is_some_and(|id| there.contains(&id)))
    }

    /// Set up the device to mount on `named`. The kernel detaches it again
    /// when nothing uses it any more.
    pub fn set_up(&self, shown: &OsStr, named: &OsStr) -> Result<Held, Failure> {
        let real = canonical(self.file.as_os_str());
        let setup = Setup {
            offset: self.offset,
            size_limit: self.size_limit,
            flags: loopdev::AUTOCLEAR
                | if self.read_only {
                    loopdev::READ_ONLY
                } else {
                    0
                },
            sector_size: 0,
            reference: real.as_bytes().to_vec(),
        };
        let mounted = || {
            let active = bu_mount::mounts()?;
            Ok(active.iter().filter_map(|m| m.device).collect())
        };
        let mut kernel = System;
        let mut loops = Loops {
            root: Path::new("/"),
            kernel: &mut kernel,
        };
        let reason = match loops.share(self.device.as_deref(), self.file, &setup, &mounted) {
            Ok(held) => return Ok(held),
            Err(NoDevice::Overlap) => ": overlapping loop device exists for ",
            Err(NoDevice::Failed(e))
                if e.kind() == ErrorKind::PermissionDenied
                    && bu_sys::user_ids().1 != 0
                    && self.file.is_file() =>
            {
                return Err(refused(
                    &canonical(named),
                    "must be superuser to use mount.",
                ));
            }
            Err(NoDevice::Failed(_)) => ": failed to setup loop device for ",
        };
        let text = [named.as_bytes(), reason.as_bytes(), shown.as_bytes(), b"."];
        let text = text.concat();
        Err(Failure::Said(32, text))
    }
}

/// The file to list in place of a loop device that mount set up.
pub fn listed(source: &OsStr) -> Option<OsString> {
    let source = Path::new(source);
    bu_loop::standard(source)?;
    let mut kernel = System;
    let mut loops = Loops {
        root: Path::new("/"),
        kernel: &mut kernel,
    };
    let device = loops.device(source.into());
    let file = device
        .file()
        .filter(|_| device.flag("loop/autoclear", loopdev::AUTOCLEAR))?;
    Some(OsStr::from_bytes(&file).to_owned())
}
