//! Open the image file or block device that a file system or partitioning
//! command works on, and tell whether it is in use.
use std::{
    ffi::OsStr,
    fs::{self, File, FileType, Metadata, OpenOptions},
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    path::Path,
};

/// Whether block devices are accepted. Elsewhere the kernel gives no way to
/// refuse one that is mounted, so only image files are.
const DEVICES: bool = cfg!(any(target_os = "linux", target_os = "breenix"));

fn is_device(kind: FileType) -> bool {
    DEVICES && kind.is_block_device()
}

/// Open an image file or a block device. A device opened for writing is
/// claimed: open(2) with O_EXCL and without O_CREAT fails with EBUSY while the
/// device, or a partition on it, is mounted, swapped on, or claimed by
/// another program, and keeps others from claiming it until it is closed.
pub fn image(path: &Path, write: bool) -> io::Result<File> {
    open(path, write, write, is_device)
}

/// Open an image file or a block device for writing although it may be in
/// use, for a user who asked for that by name.
pub fn image_shared(path: &Path) -> io::Result<File> {
    open(path, true, false, is_device)
}

/// Open an image file, and refuse everything else, for an output that is
/// truncated or given a length.
pub fn image_file(path: &Path, write: bool) -> io::Result<File> {
    open(path, write, false, |_| false)
}

fn open(
    path: &Path,
    write: bool,
    claim: bool,
    device: impl Fn(FileType) -> bool,
) -> io::Result<File> {
    let accepted = |meta: &Metadata| meta.is_file() || device(meta.file_type());
    let reject = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a device or an image file",
        )
    };
    let before = fs::metadata(path)?;
    if !accepted(&before) {
        return Err(reject());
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
        return Err(reject());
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
        return Ok(loop_mounted(path, &meta).then_some(Use::Mounted));
    }
    if !is_device(meta.file_type()) {
        return Ok(None);
    }
    if mounted(meta.rdev()) || swapped(meta.rdev()) {
        return Ok(Some(Use::Mounted));
    }
    let claim = OpenOptions::new()
        .read(true)
        .custom_flags(bu_sys::OpenFlags::EXCL as i32)
        .open(path);
    Ok(claim
        .is_err_and(|e| e.kind() == io::ErrorKind::ResourceBusy)
        .then_some(Use::Busy))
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
    io::stderr().write_all(&line)?;
    Ok(true)
}

fn is_same_device(name: &OsStr, dev: u64) -> bool {
    name.as_bytes().starts_with(b"/")
        && fs::metadata(name).is_ok_and(|m| m.file_type().is_block_device() && m.rdev() == dev)
}

fn mounted(dev: u64) -> bool {
    let number = bu_mount::device(dev);
    bu_mount::mounts().is_ok_and(|rows| {
        rows.iter()
            .any(|m| m.device == Some(number) || is_same_device(&m.source, dev))
    })
}

fn swapped(dev: u64) -> bool {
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

/// Whether a loop device over this file is mounted. sysfs gives each loop
/// device's number and its file's name.
fn loop_mounted(path: &Path, file: &Metadata) -> bool {
    if !DEVICES {
        return false;
    }
    let (Ok(full), Ok(entries)) = (fs::canonicalize(path), fs::read_dir("/sys/block")) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let dir = entry.path();
        let Ok(mut backing) = fs::read(dir.join("loop/backing_file")) else {
            return false;
        };
        if backing.last() == Some(&b'\n') {
            backing.pop();
        }
        let same = OsStr::from_bytes(&backing) == full
            && fs::metadata(OsStr::from_bytes(&backing))
                .is_ok_and(|m| (m.dev(), m.ino()) == (file.dev(), file.ino()));
        same && fs::read_to_string(dir.join("dev"))
            .ok()
            .and_then(|text| {
                let (major, minor) = text.trim().split_once(':')?;
                Some((major.parse().ok()?, minor.parse().ok()?))
            })
            .is_some_and(|number| {
                bu_mount::mounts().is_ok_and(|rows| rows.iter().any(|m| m.device == Some(number)))
            })
    })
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
