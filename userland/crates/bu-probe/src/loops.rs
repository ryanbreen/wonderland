//! The loop devices of the system. Each one is found by its number, since any name can lead to
//! it, and asked itself what it has behind it: the name that sysfs has of the file can be out
//! of date, or lead to another file from here.
use crate::{
    devices, entry,
    target::{Number, DEVICES},
};
use bu_sys::loopdev::{self, Status};
use std::{
    cell::OnceCell,
    collections::BTreeMap,
    ffi::OsStr,
    fs::{self, File, Metadata},
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt},
    },
    path::{Path, PathBuf},
};

/// The major number of every loop device, as the kernel's own list of devices has it.
const MAJOR: u64 = 7;
/// What a loop device without a file answers.
const ENXIO: i32 = 6;

/// What a loop device can have behind it: a file, by its file system and its inode, or
/// another device, by its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Under {
    File(u64, u64),
    Device(Number),
}
impl Under {
    pub fn of(meta: &Metadata) -> Self {
        match meta.file_type().is_block_device() {
            true => Self::Device(bu_mount::device(meta.rdev())),
            false => Self::File(meta.dev(), meta.ino()),
        }
    }
    pub fn is_behind(self, status: &Status) -> bool {
        match self {
            Self::File(..) if status.rdevice != 0 => false,
            Self::File(device, inode) => (status.device, status.inode) == (device, inode),
            Self::Device(number) => status.rdevice != 0 && bu_mount::device(status.rdevice) == number,
        }
    }
}

/// The names of block devices below /dev, which are read when the usual name of one leads
/// elsewhere.
pub(crate) struct Nodes {
    root: PathBuf,
    all: OnceCell<Vec<(Number, PathBuf)>>,
}
impl Nodes {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.join("dev"),
            all: OnceCell::new(),
        }
    }
    /// A name of this device, NAME if that is one.
    pub fn find(&self, number: Number, name: &OsStr) -> Option<PathBuf> {
        let usual = self.root.join(name);
        if fs::metadata(&usual).is_ok_and(|m| Under::of(&m) == Under::Device(number)) {
            return Some(usual);
        }
        let mut all = self.all().iter();
        all.find(|(n, _)| *n == number).map(|(_, path)| path.clone())
    }
    fn all(&self) -> &[(Number, PathBuf)] {
        self.all.get_or_init(|| {
            let (mut found, mut left) = (Vec::new(), vec![(self.root.clone(), 0)]);
            while let Some((dir, depth)) = left.pop() {
                for path in fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
                    // A link has the name of something that is met itself.
                    let Ok(meta) = fs::symlink_metadata(&path) else {
                        continue;
                    };
                    if meta.is_dir() && depth < 8 {
                        left.push((path, depth + 1));
                    } else if let Under::Device(number) = Under::of(&meta) {
                        found.push((number, path));
                    }
                }
            }
            found
        })
    }
}

pub(crate) struct Loop {
    /// What sysfs has of it.
    pub dir: PathBuf,
    /// A name that leads to it.
    pub node: Option<PathBuf>,
    pub whole: Number,
    /// Its own answer, if it could be asked.
    pub status: Option<Status>,
    /// Its length, if the system tells it.
    bytes: Option<u64>,
}
impl Loop {
    /// Whether sysfs names this as its file, for those who may not open the device.
    fn names(&self, what: Under) -> bool {
        fs::read(self.dir.join("loop/backing_file")).is_ok_and(|name| {
            let name = OsStr::from_bytes(name.strip_suffix(b"\n").unwrap_or(&name));
            fs::metadata(name).is_ok_and(|m| Under::of(&m) == what)
        })
    }
}

pub(crate) struct Loops {
    /// Those that have something behind them.
    pub all: Vec<Loop>,
    /// Whether the system names every one.
    complete: bool,
}
impl Loops {
    pub fn system() -> Self {
        if DEVICES {
            return Self::read(Path::new("/"));
        }
        Self {
            all: Vec::new(),
            complete: true,
        }
    }

    fn read(root: &Path) -> Self {
        let nodes = Nodes::new(root);
        let mut complete = true;
        let mut found = BTreeMap::new();
        if let Ok(all) = fs::read_dir(root.join("sys/dev/block")) {
            for one in all {
                let Ok(one) = one else {
                    complete = false;
                    continue;
                };
                let (name, dir) = (one.file_name(), one.path());
                let number = name.to_str().and_then(|name| name.split_once(':'));
                let Some((Ok(MAJOR), Ok(minor))) = number.map(|(a, b)| (a.parse(), b.parse::<u64>())) else {
                    continue;
                };
                if !dir.join("partition").exists() {
                    found.insert(minor, entry::number(&dir, "size").map(|n| n * 512));
                }
            }
        } else {
            // Without sysfs, a device can be in the kernel's own list, or have a node.
            match devices::list(root) {
                Ok(all) => {
                    let all = all.into_iter().filter(|d| u64::from(d.major) == MAJOR);
                    found.extend(all.map(|d| (d.minor.into(), Some(d.bytes))));
                }
                Err(_) => complete = false,
            }
            for &((major, minor), _) in nodes.all() {
                if major == MAJOR {
                    found.entry(minor).or_insert(None);
                }
            }
        }
        let one = |(minor, bytes): (u64, Option<u64>)| {
            let node = nodes.find((MAJOR, minor), OsStr::new(&format!("loop{minor}")));
            let asked = node.as_ref().map(|node| loopdev::status(&File::open(node)?));
            let status = match asked {
                Some(Ok(status)) => Some(status),
                Some(Err(e)) if e.raw_os_error() == Some(ENXIO) => return None,
                // One of no length has nothing behind it, or nothing that can be lost.
                _ if bytes == Some(0) => return None,
                _ => None,
            };
            let dir = entry::sysfs(root, MAJOR, minor);
            let whole = (MAJOR, minor);
            Some(Loop { dir, node, whole, status, bytes })
        };
        Self {
            all: found.into_iter().filter_map(one).collect(),
            complete,
        }
    }

    /// The loop devices over a file or a device that has this many bytes, and whether there is
    /// surely no other.
    pub fn over(&self, what: Under, bytes: u64) -> (Vec<&Loop>, bool) {
        let mut sure = self.complete;
        let mut found = Vec::new();
        for one in &self.all {
            match &one.status {
                Some(status) if what.is_behind(status) => found.push(one),
                Some(_) => {}
                None if one.names(what) => found.push(one),
                // One that is longer is over something else, or its end is lost already.
                None => sure &= one.bytes.is_some_and(|n| n > bytes),
            }
        }
        (found, sure)
    }
}

#[test]
fn a_loop_device_that_cannot_be_asked_leaves_it_open() {
    let root = std::env::temp_dir().join(format!("loops-{}", std::process::id()));
    fs::create_dir_all(root.join("proc")).unwrap();
    fs::create_dir(root.join("dev")).unwrap();
    let what = Under::File(1, 2);
    let sure = |bytes| {
        let loops = Loops::read(&root);
        let (found, sure) = loops.over(what, bytes);
        assert!(found.is_empty());
        sure
    };
    // Nothing lists them at all.
    assert!(!sure(0));
    // The kernel has one of 64 KiB, whatever its name is, and no node leads to it.
    let list = "major minor  #blocks  name\n\n   8  0  64 sda\n   7  3  64 data\n";
    fs::write(root.join("proc/partitions"), list).unwrap();
    assert_eq!((sure(65535), sure(65536)), (true, false));
    // sysfs has one without a file.
    let dir = root.join("sys/dev/block/7:3");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("size"), "0\n").unwrap();
    assert!(sure(65536));
    // One that answers counts by its answer alone.
    let status = |rdevice| Status {
        device: 1,
        inode: 2,
        rdevice,
        ..Status::default()
    };
    let one = |rdevice| Loop {
        dir: dir.clone(),
        node: None,
        whole: (MAJOR, 3),
        status: Some(status(rdevice)),
        bytes: None,
    };
    let loops = Loops {
        all: vec![one(0), one(5)],
        complete: true,
    };
    let count = |what| (loops.over(what, 0).0.len(), loops.over(what, 0).1);
    assert_eq!(count(what), (1, true));
    assert_eq!(count(Under::Device(bu_mount::device(5))), (1, true));
    assert_eq!(count(Under::File(1, 3)), (0, true));
    fs::remove_dir_all(&root).unwrap();
}
