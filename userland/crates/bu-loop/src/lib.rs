//! Loop devices as sysfs and the driver show them, for the commands that set
//! them up: losetup and mount.
//!
//! sysfs gives the values of a device under `/sys/block/loopN`, and the device
//! itself gives the rest to a user who may open it (loop(4)).
#![forbid(unsafe_code)]
use bu_sys::loopdev::{self, Setup, Status};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

/// Why a device could not be set up.
pub enum Refused {
    /// The device or the backing file did not open.
    Open(io::Error),
    /// The kernel refused the pair.
    Attach(io::Error),
}

/// What the command asks of the kernel. Paths are the system's own.
pub trait Kernel {
    fn status(&mut self, device: &Path) -> io::Result<Status>;
    /// Attach the file, and give the open device. One with AUTOCLEAR detaches
    /// when its last user closes it, so the caller holds it until then.
    fn attach(&mut self, device: &Path, file: &Path, setup: &Setup) -> Result<File, Refused>;
    /// Open a device to hold it.
    fn open(&mut self, device: &Path) -> io::Result<File>;
    fn detach(&mut self, device: &Path) -> io::Result<()>;
    fn refresh_size(&mut self, device: &Path) -> io::Result<()>;
    fn set_sector_size(&mut self, device: &Path, bytes: u64) -> io::Result<()>;
    fn set_direct_io(&mut self, device: &Path, on: bool) -> io::Result<()>;
    /// The number of an unused device.
    fn free_device(&mut self) -> io::Result<u32>;
    /// Make the device with this number, unless it exists.
    fn add_device(&mut self, number: u32) -> io::Result<()>;
}

pub struct System;

fn control() -> io::Result<File> {
    OpenOptions::new().read(true).write(true).open("/dev/loop-control")
}

impl Kernel for System {
    fn status(&mut self, device: &Path) -> io::Result<Status> {
        loopdev::status(&File::open(device)?)
    }
    fn attach(&mut self, device: &Path, file: &Path, setup: &Setup) -> Result<File, Refused> {
        let mut setup = setup.clone();
        let mut open = OpenOptions::new();
        open.read(true);
        if setup.flags & loopdev::DIRECT_IO != 0 {
            open.custom_flags(loopdev::OPEN_DIRECT);
        }
        let writable = setup.flags & loopdev::READ_ONLY == 0;
        let file = match open.clone().write(writable).open(file) {
            // A file that takes no writes makes a read-only device.
            Err(e)
                if writable
                    && matches!(e.kind(), io::ErrorKind::ReadOnlyFilesystem | io::ErrorKind::PermissionDenied) =>
            {
                setup.flags |= loopdev::READ_ONLY;
                open.open(file)
            }
            opened => opened,
        }
        .map_err(Refused::Open)?;
        let device = OpenOptions::new().read(true).write(true).open(device).map_err(Refused::Open)?;
        loopdev::attach(&device, &file, &setup).map_err(Refused::Attach)?;
        Ok(device)
    }
    fn open(&mut self, device: &Path) -> io::Result<File> {
        File::open(device)
    }
    fn detach(&mut self, device: &Path) -> io::Result<()> {
        loopdev::detach(&File::open(device)?)
    }
    fn refresh_size(&mut self, device: &Path) -> io::Result<()> {
        loopdev::refresh_size(&File::open(device)?)
    }
    fn set_sector_size(&mut self, device: &Path, bytes: u64) -> io::Result<()> {
        loopdev::set_sector_size(&File::open(device)?, bytes)
    }
    fn set_direct_io(&mut self, device: &Path, on: bool) -> io::Result<()> {
        loopdev::set_direct_io(&File::open(device)?, on)
    }
    fn free_device(&mut self) -> io::Result<u32> {
        loopdev::free_device(&control()?)
    }
    fn add_device(&mut self, number: u32) -> io::Result<()> {
        loopdev::add_device(&control()?, number)
    }
}

/// The `loopN` in a device's name, and its number.
pub fn number(device: &Path) -> Option<(&str, u32)> {
    let name = device.file_name()?.to_str()?;
    let digits = name.strip_prefix("loop")?;
    let plain = digits.bytes().all(|b| b.is_ascii_digit()) && (digits == "0" || !digits.starts_with('0'));
    Some((name, digits.parse().ok().filter(|_| plain)?))
}

/// The same for a device in /dev alone. A path that ends in `loop0` elsewhere
/// can lead to any device.
pub fn standard(device: &Path) -> Option<(&str, u32)> {
    number(device).filter(|_| device.parent() == Some(Path::new("/dev")))
}

/// A device name on the command line: `loop0` is /dev/loop0, and a path is
/// itself.
pub fn path(name: &OsStr) -> PathBuf {
    if name.as_bytes().contains(&b'/') { name.into() } else { Path::new("/dev").join(name) }
}

/// The system whose `/sys` and `/dev` are under `root`.
pub struct Loops<'a> {
    pub root: &'a Path,
    pub kernel: &'a mut dyn Kernel,
}

/// One device with the values read so far.
pub struct Device {
    pub path: PathBuf,
    /// Its directory under /sys/block, when there is one.
    sys: Option<PathBuf>,
    /// The kernel has the device, but /dev does not.
    pub lost: bool,
    pub status: Option<Status>,
}

impl Loops<'_> {
    fn under(&self, path: &Path) -> PathBuf {
        path.strip_prefix("/").map_or_else(|_| path.into(), |path| self.root.join(path))
    }

    pub fn device(&mut self, path: PathBuf) -> Device {
        let node = fs::metadata(self.under(&path)).ok();
        let sys = match standard(&path) {
            Some((name, _)) => self.root.join("sys/block").join(name),
            // A device node with another name or in another place.
            None => {
                let id = node.as_ref().filter(|node| node.file_type().is_block_device()).map(MetadataExt::rdev);
                let (major, minor) = bu_mount::device(id.unwrap_or(0));
                self.root.join(format!("sys/dev/block/{major}:{minor}"))
            }
        };
        let sys = Some(sys).filter(|sys| sys.join("dev").exists());
        let status = self.kernel.status(&path).ok();
        Device { lost: node.is_none() && sys.is_some(), path, sys, status }
    }

    /// The devices in use, in order of their numbers.
    pub fn used(&mut self) -> Vec<Device> {
        let mut numbers: Vec<u32> = ["sys/block", "dev"]
            .iter()
            .filter_map(|dir| fs::read_dir(self.root.join(dir)).ok())
            .flatten()
            .filter_map(|entry| Some(number(Path::new(&entry.ok()?.file_name()))?.1))
            .collect();
        numbers.sort_unstable();
        numbers.dedup();
        let mut found = Vec::new();
        for n in numbers {
            let device = self.device(format!("/dev/loop{n}").into());
            if device.file().is_some() {
                found.push(device);
            }
        }
        found
    }

    /// The first device not in use.
    pub fn free(&mut self) -> io::Result<PathBuf> {
        let number = match self.kernel.free_device() {
            // Without a control device, look for a gap in the devices in use.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let used = self.used();
                (0..)
                    .find(|n| !used.iter().any(|device| number(&device.path).is_some_and(|(_, m)| m == *n)))
                    .unwrap_or(0)
            }
            found => found?,
        };
        Ok(format!("/dev/loop{number}").into())
    }

    /// The devices whose backing file is `file`.
    pub fn of_file(&mut self, file: &Path) -> Vec<Device> {
        let real = fs::canonicalize(file).ok();
        let node = fs::metadata(file).ok();
        let mut found = self.used();
        found.retain(|device| match (&device.status, &node) {
            (Some(status), Some(node)) => (status.device, status.inode) == (node.dev(), node.ino()),
            _ => device.file().is_some_and(|name| {
                let name = Path::new(OsStr::from_bytes(&name)).to_owned();
                name == file || Some(&name) == real.as_ref()
            }),
        });
        found
    }

    /// The devices that show bytes of this part of `file`. A size limit of 0
    /// is none. Two devices that write the same bytes corrupt them, since
    /// neither knows what the other has cached.
    pub fn overlapping(&mut self, file: &Path, offset: u64, size_limit: u64) -> Vec<Device> {
        let end = |start: u64, limit: u64| if limit == 0 { u64::MAX } else { start.saturating_add(limit) };
        let mut found = self.of_file(file);
        found.retain(|device| {
            let (other, its_limit) = device.part();
            offset < end(other, its_limit) && other < end(offset, size_limit)
        });
        found
    }

    /// A device for this part of `file`, to mount: `device`, or the one that
    /// shows it already, or an unused one. Among several that show it, one of
    /// `mounted` comes first, since a filesystem must not be mounted from two.
    pub fn share(
        &mut self,
        device: Option<&Path>,
        file: &Path,
        setup: &Setup,
        mounted: &[(u64, u64)],
    ) -> Result<Held, NoDevice> {
        let part = (setup.offset, setup.size_limit);
        // Another process can take the free device first, attach the file
        // meanwhile, or let go of the device that shows it.
        for pause in 0..16 {
            if pause > 0 {
                let millis = pause * (1 + u64::from(std::process::id() % 7));
                std::thread::sleep(std::time::Duration::from_millis(millis));
            }
            let mut shown = self.overlapping(file, part.0, part.1);
            if !shown.is_empty() {
                if device.is_some() || shown.iter().any(|other| other.part() != part) {
                    return Err(NoDevice::Overlap);
                }
                let first = shown.iter().position(|other| other.id().is_some_and(|id| mounted.contains(&id)));
                let other = shown.swap_remove(first.unwrap_or(0));
                let open = self.kernel.open(&other.path).map_err(NoDevice::Failed)?;
                if self.overlapping(file, part.0, part.1).iter().any(|now| now.path == other.path && now.part() == part)
                {
                    return Ok(Held { device: other.path, _open: open });
                }
                continue;
            }
            let path = match device {
                Some(device) => {
                    // A failure shows when the device does not open.
                    if let Some((_, n)) = standard(device) {
                        let _ = self.kernel.add_device(n);
                    }
                    device.to_owned()
                }
                None => self.free().map_err(NoDevice::Failed)?,
            };
            match self.kernel.attach(&path, file, setup) {
                Ok(open) => {
                    if self.overlapping(file, part.0, part.1).iter().all(|other| other.path == path) {
                        return Ok(Held { device: path, _open: open });
                    }
                }
                Err(Refused::Attach(e)) if device.is_none() && e.kind() == io::ErrorKind::ResourceBusy => {}
                Err(Refused::Open(e) | Refused::Attach(e)) => return Err(NoDevice::Failed(e)),
            }
        }
        Err(NoDevice::Failed(io::ErrorKind::ResourceBusy.into()))
    }
}

/// A device that shows a file, open so that it stays until it is mounted.
pub struct Held {
    pub device: PathBuf,
    _open: File,
}

/// Why no device shows a file.
#[derive(Debug)]
pub enum NoDevice {
    /// A device shows some of the same bytes.
    Overlap,
    Failed(io::Error),
}

impl Device {
    /// Its offset and size limit.
    pub fn part(&self) -> (u64, u64) {
        (self.offset().unwrap_or(0), self.size_limit().unwrap_or(0))
    }

    /// Its own device number.
    pub fn id(&self) -> Option<(u64, u64)> {
        let text = String::from_utf8(self.attribute("dev")?).ok()?;
        let (major, minor) = text.trim().split_once(':')?;
        Some((major.parse().ok()?, minor.parse().ok()?))
    }

    pub fn attribute(&self, name: &str) -> Option<Vec<u8>> {
        let mut text = fs::read(self.sys.as_ref()?.join(name)).ok()?;
        if text.ends_with(b"\n") {
            text.pop();
        }
        Some(text)
    }

    fn number(&self, name: &str, from_status: impl Fn(&Status) -> u64) -> Option<u64> {
        let text = self.attribute(name).and_then(|text| String::from_utf8(text).ok()?.trim().parse().ok());
        text.or_else(|| self.status.as_ref().map(from_status))
    }

    /// The backing file. A device without one is not in use.
    pub fn file(&self) -> Option<Vec<u8>> {
        // Without sysfs, the reference string holds the start of the name.
        self.attribute("loop/backing_file").or_else(|| self.status.as_ref().map(|status| status.reference.clone()))
    }
    pub fn offset(&self) -> Option<u64> {
        self.number("loop/offset", |status| status.offset)
    }
    pub fn size_limit(&self) -> Option<u64> {
        self.number("loop/sizelimit", |status| status.size_limit)
    }

    pub fn flag(&self, name: &str, flag: u32) -> bool {
        self.number(name, |status| (status.flags & flag).into()).is_some_and(|value| value != 0)
    }

    pub fn name(&self) -> Vec<u8> {
        let mut name = self.path.as_os_str().as_bytes().to_vec();
        if self.lost {
            name.extend(b" (lost)");
        }
        name
    }
}

#[cfg(test)]
mod tests;
