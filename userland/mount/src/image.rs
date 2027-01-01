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
    io::{self, ErrorKind},
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt},
    },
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

/// What the superblock on a source says of writing there.
pub enum Look {
    /// Nothing that is known to keep Breenix from it.
    Fine,
    /// Why Breenix does not, and what to do about it, in lines to go below what is said of it.
    Reason(String),
    Unread(io::Error),
}

impl Look {
    pub fn lines(&self) -> String {
        match self {
            Self::Fine => String::new(),
            Self::Reason(why) => why.clone(),
            Self::Unread(e) => {
                let e = bu_diag::file_error(e);
                format!("\n       What keeps it from being written could not be read: {e}.")
            }
        }
    }
}

/// Read the superblock of an ext2, ext3, or ext4. `mounted` is the device that a mount has, for a
/// name that can lead to another one by now.
pub fn look(source: &OsStr, kind: &OsStr, mounted: Option<(u64, u64)>) -> Look {
    if !["ext2", "ext3", "ext4"].iter().any(|name| kind == *name) {
        return Look::Fine;
    }
    let read = || {
        let file = fs::File::open(source)?;
        let meta = file.metadata()?;
        // A mount without a device of its own has the major number 0.
        let other = |id: (u64, u64)| id.0 != 0 && id != bu_mount::device(meta.rdev());
        if meta.file_type().is_block_device() && mounted.is_some_and(other) {
            return Err(io::Error::other("its name leads to another device now"));
        }
        let file = match bu_ext2::writable(file) {
            // A device that takes no writes needs no other reason.
            Err(e) if e.kind() == ErrorKind::PermissionDenied => return Ok(Default::default()),
            file => file?,
        };
        bu_ext2::unwritten(&file)
    };
    let (features, elsewhere, unfinished) = match read() {
        Ok(found) => found,
        Err(e) => return Look::Unread(e),
    };
    let shown = source.to_string_lossy();
    // What tune2fs(8) takes away from a disk that has files.
    let goes =
        |name: &String| ["fast_commit", "mmp", "quota", "read-only", "project"].contains(&&**name);
    Look::Reason(if !features.is_empty() && features.iter().all(goes) {
        format!(
            "\n       This system reads {shown}, but does not write a file system with: {}.\
             \n       To write there, take that away while it is not mounted: tune2fs -O ^{} {shown}",
            features.join(", "),
            features.join(",^")
        )
    } else if !features.is_empty() {
        format!(
            "\n       This system reads {shown}, but does not write a file system with: {}.\
             \n       To write there, make a new one with mkfs.ext4 or mkfs.breenfs, which erases what is on it.",
            features.join(", ")
        )
    } else if elsewhere && unfinished {
        format!(
            "\n       {shown} has its journal on another device, with changes that are not in their \
             place yet. e2fsck {shown} puts them there, when it finds that device."
        )
    } else if elsewhere {
        format!(
            "\n       {shown} has its journal on another device, which this system does not use.\
             \n       To write there, take the journal away while it is not mounted: tune2fs -O ^has_journal {shown}"
        )
    } else if unfinished {
        format!(
            "\n       The journal on {shown} has changes that are not in their place yet. While it is \
             not mounted, e2fsck(8) can write them there, and it says whether it did."
        )
    } else {
        return Look::Fine;
    })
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

/// Those of the types above whose source is a folder of a server.
const SERVERS: &str = "9p afs cifs fuse.curlftpfs fuse.sshfs glusterfs ncpfs smb3 smbfs";

/// Whether the source of a type is a path, where a slash too many changes nothing, as Debian's
/// mount showed for each.
pub fn is_named_by_path(kind: &OsStr) -> bool {
    follows_links(kind)
        || kind.as_bytes().starts_with(b"nfs")
        || SERVERS.split(' ').any(|name| kind == name)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_keeps_an_ext4_from_being_written_is_named() {
        let path = std::env::temp_dir().join(format!("mount-unwritten-{}", std::process::id()));
        let image = |old: u32, needed: u32, written: u32, journal: u8| {
            let mut image = vec![0; 2048];
            image[1024 + 56..][..2].copy_from_slice(&[0x53, 0xef]);
            image[1024 + 76] = 1;
            image[1024 + 92..][..4].copy_from_slice(&old.to_le_bytes());
            image[1024 + 96..][..4].copy_from_slice(&needed.to_le_bytes());
            image[1024 + 100..][..4].copy_from_slice(&written.to_le_bytes());
            image[1024 + 0xe0] = journal;
            fs::write(&path, image).unwrap();
        };
        let as_kind = |kind: &str| look(path.as_os_str(), OsStr::new(kind), None).lines();
        let why = |old: u32, needed: u32, written: u32| {
            image(old, needed, written, 8);
            as_kind("ext4")
        };
        assert_eq!(why(0x3c, 2, 3), "", "an ext3 that was unmounted");
        assert!(why(0x3c, 6, 3).contains("e2fsck(8)"), "an ext3 that was not");
        // What mkfs.ext4 of e2fsprogs 1.47.2 makes, without options, and while orphans wait.
        assert_eq!(why(0x103c, 0x22c2, 0x46b), "");
        assert_eq!(why(0x103c, 0x22c2, 0x1046b), "");
        // uninit_bg, meta_bg, and sparse_super2.
        assert_eq!(why(0x22c, 0x52, 0x7b), "");
        let words = why(0x143c, 0x22c2, 0x256b);
        assert!(words.contains("with: fast_commit, quota, project."), "{words}");
        assert!(words.contains("tune2fs -O ^fast_commit,^quota,^project /"), "{words}");
        // mmp, ea_inode, large_dir, inline_data, verity, and shared_blocks.
        let words = why(0x103c, 0xe7c2, 0xc46b);
        assert!(
            words.contains("with: mmp, ea_inode, large_dir, inline_data, shared_blocks, verity.")
                && words.contains("mkfs.breenfs"),
            "{words}"
        );
        // The same bytes can be left over below a file system of another type.
        assert_eq!(as_kind("vfat"), "");
        assert!(why(0, 0, 0).contains("^filetype"));
        // The checker finds that device by the UUID that the superblock names.
        image(0x3c, 6, 3, 0);
        let words = as_kind("ext3");
        assert!(words.contains("another device") && words.contains("e2fsck /"), "{words}");
        image(0x3c, 0x2c2, 3, 0);
        assert!(as_kind("ext4").contains("tune2fs -O ^has_journal"));
        fs::remove_file(&path).unwrap();
        assert!(matches!(look(path.as_os_str(), OsStr::new("ext4"), None), Look::Unread(_)));
    }
}
