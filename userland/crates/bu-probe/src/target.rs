//! Open the image file or block device that a file system or partitioning
//! command works on, and tell whether it is in use.
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, FileType, Metadata, OpenOptions},
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

/// Whether block devices are accepted. Elsewhere the kernel gives no way to
/// refuse one that is mounted, so only image files are.
const DEVICES: bool = cfg!(any(target_os = "linux", target_os = "breenix"));

/// What a command says of a real disk where only image files are accepted.
const NO_DEVICES: &str = "a real disk cannot be used on this system, only an image file";
/// Fail for a disk, or a list of all disks, where only image files are accepted.
pub fn need_devices() -> io::Result<()> {
    match DEVICES {
        true => Ok(()),
        false => Err(io::Error::new(io::ErrorKind::Unsupported, NO_DEVICES)),
    }
}

/// Linux and Breenix give it the same number, and nothing else has loop
/// devices.
const EBUSY: i32 = 16;

fn is_device(kind: FileType) -> bool {
    DEVICES && kind.is_block_device()
}

/// Open an image file or a block device. A device opened for writing is
/// claimed: open(2) with O_EXCL and without O_CREAT fails with EBUSY while the
/// device, or a partition on it, is mounted, swapped on, or claimed by
/// another program, and keeps others from claiming it until it is closed. An
/// image file fails the same way while a loop device over it is in use, which
/// the kernel itself does not check.
pub fn image(path: &Path, write: bool) -> io::Result<File> {
    open(path, write, write, is_device)
}

/// Open an image file or a block device for writing although it may be in
/// use, for a user who asked for that by name.
pub fn image_shared(path: &Path) -> io::Result<File> {
    open(path, true, false, is_device)
}

/// Open an image file, and refuse everything else, for an output that is
/// truncated or given a length. One behind a loop device in use is busy.
pub fn image_file(path: &Path, write: bool) -> io::Result<File> {
    open(path, write, write, |_| false)
}

fn open(
    path: &Path,
    write: bool,
    claim: bool,
    device: impl Fn(FileType) -> bool,
) -> io::Result<File> {
    let accepted = |meta: &Metadata| meta.is_file() || device(meta.file_type());
    let reject = |meta: &Metadata| {
        let disk = meta.file_type().is_block_device() || meta.file_type().is_char_device();
        let text = if !DEVICES && disk {
            NO_DEVICES
        } else {
            "expected a device or an image file"
        };
        io::Error::new(io::ErrorKind::InvalidInput, text)
    };
    let before = fs::metadata(path)?;
    if !accepted(&before) {
        return Err(reject(&before));
    }
    let mut options = OpenOptions::new();
    options.read(true).write(write);
    if claim && !before.is_file() {
        options.custom_flags(bu_sys::OpenFlags::EXCL as i32);
    }
    let file = options.open(path)?;
    let after = file.metadata()?;
    // The flags were chosen for the file that was there a moment ago.
    if !accepted(&after) || after.is_file() != before.is_file() {
        return Err(reject(&after));
    }
    if claim && after.is_file() && behind_loop(&after).is_some() {
        return Err(io::Error::from_raw_os_error(EBUSY));
    }
    Ok(file)
}

/// The bytes that an image file or a block device holds.
pub fn size(file: &File) -> io::Result<u64> {
    let meta = file.metadata()?;
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    if meta.file_type().is_block_device() {
        use std::os::fd::AsFd;
        return bu_sys::disk::Block::Size.apply(file.as_fd());
    }
    Ok(meta.len())
}

/// The logical sector size of a block device, and 512 for an image file.
pub fn sector(file: &File) -> io::Result<u64> {
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    if file.metadata()?.file_type().is_block_device() {
        use std::os::fd::AsFd;
        return Ok(bu_sys::disk::Block::Sector.apply(file.as_fd())? & 0xffff_ffff);
    }
    let _ = file;
    Ok(512)
}

/// Have the kernel read a device's partition table again. `None` for an image
/// file, which the kernel keeps no table of.
pub fn reread(file: &File) -> io::Result<Option<io::Result<()>>> {
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    if file.metadata()?.file_type().is_block_device() {
        use std::os::fd::AsFd;
        return Ok(Some(
            bu_sys::disk::Block::Reread.apply(file.as_fd()).map(drop),
        ));
    }
    let _ = file;
    Ok(None)
}

/// What the kernel did not do with a partition of this number, and why.
pub type Refused = (bu_sys::storage::Partition, u32, io::Error);

/// Give the kernel the partitions of a disk one by one, each a number with a start and a
/// size in bytes, for a disk that it does not read again: one with a partition in use, or
/// a loop device without a scan. A partition that is as it was stays untouched, and one in
/// use can only get another size. The result says what the kernel refused to do.
pub fn update(file: &File, wanted: &[(u32, [u64; 2])]) -> io::Result<Vec<Refused>> {
    use bu_sys::storage::{partition, Partition};
    const ENXIO: i32 = 6;
    let (major, minor) = bu_mount::device(file.metadata()?.rdev());
    let known = crate::entry::partitions(Path::new("/"), major, minor);
    let last = |all: &[(u32, [u64; 2])]| all.iter().map(|&(n, _)| n).max().unwrap_or(0);
    // Without a list, the kernel is asked about every number.
    let last = last(wanted).max(known.as_deref().map_or(128, last));
    let find = |all: &[(u32, [u64; 2])], n| all.iter().find(|p| p.0 == n).map(|p| p.1);
    let mut refused = Vec::new();
    let mut changed = Vec::new();
    // All that goes makes room first.
    for n in 1..=last {
        let new = find(wanted, n);
        let old = known.as_deref().map(|all| find(all, n));
        if old == Some(new) {
            continue;
        }
        let gone = match old {
            Some(None) => Ok(()),
            _ => partition(file, Partition::Delete, n as i32, 0, 0),
        };
        match gone {
            Err(e) if e.raw_os_error() == Some(EBUSY) => match new {
                Some(new) if old.flatten().is_none_or(|old| old[0] == new[0]) => {
                    changed.push((n, new, Partition::Resize))
                }
                _ => refused.push((Partition::Delete, n, e)),
            },
            Err(e) if e.raw_os_error() != Some(ENXIO) => refused.push((Partition::Delete, n, e)),
            _ => changed.extend(new.map(|new| (n, new, Partition::Add))),
        }
    }
    for (n, [start, size], how) in changed {
        if let Err(e) = partition(file, how, n as i32, start as i64, size as i64) {
            refused.push((how, n, e))
        }
    }
    Ok(refused)
}

/// Whether this is a block device with partitions or mappings on it, which a
/// file system over the whole of it would destroy.
pub fn is_divided(file: &File) -> io::Result<bool> {
    let meta = file.metadata()?;
    let (major, minor) = bu_mount::device(meta.rdev());
    Ok(is_device(meta.file_type()) && crate::entry::is_divided(Path::new("/"), major, minor))
}

/// How a device, or an image file behind a loop device, is in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    /// Mounted, or swapped on.
    Mounted,
    /// Claimed by another program, or holding a partition that is in use.
    Busy,
}

/// How `path` is in use. This only words a message or keeps a command from
/// starting: `image` is what keeps a busy device from being written.
pub fn in_use(path: &Path) -> io::Result<Option<Use>> {
    let meta = fs::metadata(path)?;
    if meta.is_file() {
        return Ok(behind_loop(&meta));
    }
    if !is_device(meta.file_type()) {
        return Ok(None);
    }
    let number = bu_mount::device(meta.rdev());
    if mounted(number) || swapped(number) {
        return Ok(Some(Use::Mounted));
    }
    Ok(claimed(path).then_some(Use::Busy))
}

/// How an image file that is already open is in use, whatever its name leads to by
/// now. A device that was opened for writing stays claimed, so it is not in use.
pub fn image_in_use(file: &File) -> io::Result<Option<Use>> {
    let meta = file.metadata()?;
    Ok(behind_loop(&meta).filter(|_| meta.is_file()))
}

/// The range of a disk that is in use as a whole.
pub const WHOLE: [u64; 2] = [0, u64::MAX];

/// The parts of the disk at PATH that are in use, each from its first byte to its end: the
/// partitions that the kernel has of it, or `WHOLE`. FILE is the same disk, open, and
/// nobody here may have claimed it. `None` means that the system does not tell. An image
/// behind a loop device in use counts as a whole.
pub fn held(path: &Path, file: &File) -> Option<Vec<[u64; 2]>> {
    let Some(used) = in_use(path).ok()? else {
        return Some(Vec::new());
    };
    let meta = file.metadata().ok()?;
    if meta.is_file() || used == Use::Mounted {
        return Some(vec![WHOLE]);
    }
    let (major, minor) = bu_mount::device(meta.rdev());
    let mut found = Vec::new();
    for entry in fs::read_dir(crate::entry::sysfs(Path::new("/"), major, minor)).ok()? {
        let dir = entry.ok()?.path();
        if !dir.join("partition").exists() {
            continue;
        }
        let device = number(&dir)?;
        let node = Path::new("/dev").join(dir.file_name()?);
        // Without its node nobody can ask, so it counts.
        let known = fs::metadata(&node).is_ok_and(|m| {
            m.file_type().is_block_device() && bu_mount::device(m.rdev()) == device
        });
        if !known || mounted(device) || swapped(device) || claimed(&node) {
            let bytes = |name| Some(crate::entry::number(&dir, name)? * 512);
            let start = bytes("start")?;
            found.push([start, start + bytes("size")?]);
        }
    }
    if found.is_empty() {
        found.push(WHOLE);
    }
    Some(found)
}

/// Whether this open file is behind a loop device, in use or not.
pub fn is_behind_loop(file: &File) -> io::Result<bool> {
    let meta = file.metadata()?;
    Ok(meta.is_file() && !loops_over(&meta).is_empty())
}

/// Whether the kernel refuses a claim on this device.
fn claimed(path: &Path) -> bool {
    OpenOptions::new()
        .read(true)
        .custom_flags(bu_sys::OpenFlags::EXCL as i32)
        .open(path)
        .is_err_and(|e| e.kind() == io::ErrorKind::ResourceBusy)
}

impl Use {
    /// How the reference words it, after the device's name.
    pub fn text(self) -> &'static str {
        match self {
            Self::Mounted => "is mounted",
            Self::Busy => "is apparently in use by the system",
        }
    }
}

/// Print `[PROG: ]PATH is mounted; REFUSAL` on standard error if `path` is in
/// use, and tell whether it is.
pub fn refuse_in_use(prog: Option<&str>, path: &Path, refusal: &str) -> io::Result<bool> {
    // A path that cannot be examined is reported when it is opened.
    let Ok(Some(how)) = in_use(path) else {
        return Ok(false);
    };
    let mut line = prog.map_or_else(Vec::new, |p| format!("{p}: ").into_bytes());
    line.extend_from_slice(path.as_os_str().as_bytes());
    line.extend_from_slice(format!(" {}; {refusal}\n", how.text()).as_bytes());
    bu_sys::messages().write_all(&line)?;
    Ok(true)
}

/// A device's major and minor numbers.
type Number = (u64, u64);

fn is_same_device(name: &OsStr, dev: Number) -> bool {
    name.as_bytes().starts_with(b"/")
        && fs::metadata(name)
            .is_ok_and(|m| m.file_type().is_block_device() && bu_mount::device(m.rdev()) == dev)
}

fn mounted(dev: Number) -> bool {
    !mounted_on(dev).is_empty()
}
fn mounted_on(dev: Number) -> Vec<OsString> {
    let rows = bu_mount::mounts().unwrap_or_default().into_iter();
    rows.filter(|m| m.device == Some(dev) || is_same_device(&m.source, dev))
        .map(|m| m.target)
        .collect()
}
/// A name that a device is mounted on, and the directory. Another file system can
/// be mounted over it, and then the name leads there instead.
fn reached(dev: Number) -> Option<(OsString, io::Result<File>)> {
    let mut first = None;
    for name in mounted_on(dev) {
        let dir = File::open(&name).and_then(|dir| {
            if bu_mount::device(dir.metadata()?.dev()) == dev {
                return Ok(dir);
            }
            Err(io::Error::other("Another filesystem is mounted over it"))
        });
        if dir.is_ok() {
            return Some((name, dir));
        }
        first.get_or_insert((name, dir));
    }
    first
}

/// Where a device, or the loop device over an image file, is mounted.
pub fn mount_point(path: &Path) -> Option<(OsString, io::Result<File>)> {
    let meta = fs::metadata(path).ok()?;
    if is_device(meta.file_type()) {
        return reached(bu_mount::device(meta.rdev()));
    }
    let over = if meta.is_file() {
        loops_over(&meta)
    } else {
        Vec::new()
    };
    over.into_iter().find_map(|over| reached(over.whole))
}

fn swapped(dev: Number) -> bool {
    fs::read("/proc/swaps").is_ok_and(|table| {
        table.split(|&b| b == b'\n').skip(1).any(|row| {
            let name = row
                .split(u8::is_ascii_whitespace)
                .next()
                .unwrap_or_default();
            is_same_device(&bu_mount::unescape(name), dev)
        })
    })
}

/// A loop device over a file.
struct Loop {
    /// What sysfs has of it.
    dir: PathBuf,
    /// The device, if it is there.
    node: Option<PathBuf>,
    whole: Number,
}
/// The loop devices over a file. sysfs lists every one, and /dev has them where
/// sysfs is not mounted.
fn loops_over(file: &Metadata) -> Vec<Loop> {
    let mut found = Vec::new();
    if !DEVICES {
        return found;
    }
    let all = fs::read_dir("/sys/block").or_else(|_| fs::read_dir("/dev"));
    let all = all.into_iter().flatten().flatten();
    for name in all.map(|entry| entry.file_name()) {
        if !name.as_bytes().starts_with(b"loop") {
            continue;
        }
        let dir = Path::new("/sys/block").join(&name);
        let node = Path::new("/dev").join(&name);
        let known = fs::metadata(&node)
            .ok()
            .filter(|m| m.file_type().is_block_device())
            .map(|m| bu_mount::device(m.rdev()));
        let Some(whole) = number(&dir).or(known) else {
            continue;
        };
        let known = known == Some(whole);
        let status = File::open(&node).and_then(|f| bu_sys::loopdev::status(&f));
        let same = match status.ok().filter(|_| known) {
            // The device itself knows its file, whatever became of the name.
            Some(s) => (s.device, s.inode) == (file.dev(), file.ino()),
            // sysfs tells the name to those who may not open the device.
            None => fs::read(dir.join("loop/backing_file")).is_ok_and(|name| {
                let name = name.strip_suffix(b"\n").unwrap_or(&name);
                fs::metadata(OsStr::from_bytes(name))
                    .is_ok_and(|m| (m.dev(), m.ino()) == (file.dev(), file.ino()))
            }),
        };
        if same {
            found.push(Loop {
                dir,
                node: known.then_some(node),
                whole,
            });
        }
    }
    found
}
/// How a loop device over this file is in use, or a partition of one, which sysfs
/// has below it. Where sysfs is not mounted, a claim on the device covers them.
fn behind_loop(file: &Metadata) -> Option<Use> {
    let mut busy = None;
    for Loop { dir, node, whole } in loops_over(file) {
        let parts = fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.join("partition").exists())
            .filter_map(|p| number(&p));
        if std::iter::once(whole)
            .chain(parts)
            .any(|n| mounted(n) || swapped(n))
        {
            return Some(Use::Mounted);
        }
        if node.is_some_and(|node| claimed(&node)) {
            busy = Some(Use::Busy);
        }
    }
    busy
}

/// The number that sysfs gives a device.
fn number(dir: &Path) -> Option<Number> {
    let text = fs::read_to_string(dir.join("dev")).ok()?;
    let (major, minor) = text.trim().split_once(':')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

#[test]
fn images_are_opened_and_other_files_refused() {
    let path = std::env::temp_dir().join(format!("bu-probe-target-{}", std::process::id()));
    fs::write(&path, [0; 700]).unwrap();
    let file = image(&path, true).unwrap();
    assert_eq!((size(&file).unwrap(), sector(&file).unwrap()), (700, 512));
    assert_eq!(in_use(&path).unwrap(), None);
    fs::remove_file(&path).unwrap();
    assert_eq!(
        image(&path, true).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    for name in ["/", "/dev/null"] {
        assert_eq!(
            image(Path::new(name), false).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}
