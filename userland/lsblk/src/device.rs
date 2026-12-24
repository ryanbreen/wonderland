//! What the kernel says of each block device: /proc/partitions and sysfs, the
//! properties udev has stored, the file system on it, and where it is mounted.
use bu_probe::{
    devices,
    entry::{self, Entry},
};
use std::{
    cell::OnceCell,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Path, PathBuf},
};

pub struct Device {
    pub major: u64,
    pub minor: u64,
    /// The kernel's name.
    pub name: OsString,
    bytes: u64,
    /// The sysfs directory, and for a partition its disk's.
    dir: PathBuf,
    disk: PathBuf,
    /// Indexes of the devices this one is made of, and of those made of it.
    pub parents: Vec<usize>,
    pub children: Vec<usize>,
    pub partition: bool,
    properties: OnceCell<Vec<(Vec<u8>, Vec<u8>)>>,
    contents: OnceCell<Contents>,
    entry: OnceCell<Option<Entry>>,
}

/// The file system and the partition table found on a device.
#[derive(Default, Clone)]
pub struct Contents {
    pub kind: Vec<u8>,
    pub version: Vec<u8>,
    pub label: Vec<u8>,
    pub uuid: Vec<u8>,
    pub table: Vec<u8>,
    pub table_uuid: Vec<u8>,
}

/// Decode the `\xNN` that udev writes for unsafe bytes.
fn decode(s: &[u8]) -> Vec<u8> {
    let mut rest = s;
    let mut v = Vec::new();
    while let Some((&c, t)) = rest.split_first() {
        if let [b'\\', b'x', a, b, tail @ ..] = rest {
            if let (Some(x), Some(y)) = ((*a as char).to_digit(16), (*b as char).to_digit(16)) {
                v.push((x * 16 + y) as u8);
                rest = tail;
                continue;
            }
        }
        v.push(c);
        rest = t;
    }
    v
}

fn properties(path: &Path) -> Vec<(Vec<u8>, Vec<u8>)> {
    let Ok(data) = devices::read(path, 1 << 20) else {
        return Vec::new();
    };
    data.split(|&b| b == b'\n')
        .filter_map(|line| {
            let line = line.strip_prefix(b"E:").unwrap_or(line);
            let at = line.iter().position(|&b| b == b'=')?;
            Some((line[..at].to_vec(), line[at + 1..].to_vec()))
        })
        .collect()
}

impl Device {
    /// The number that devices are listed by: the kernel's `dev_t`, whose
    /// minor numbers past 255 come after every major.
    pub fn order(&self) -> u64 {
        self.minor & 0xff | self.major << 8 | (self.minor & !0xff) << 12
    }
    pub fn text(&self, name: &str) -> Vec<u8> {
        let bytes = devices::read(&self.dir.join(name), 4096).unwrap_or_default();
        bytes.trim_ascii().to_vec()
    }
    pub fn number(&self, name: &str) -> Option<u64> {
        devices::number(&self.text(name)).ok()
    }
    /// An attribute of the whole disk, `queue/rotational` for one.
    pub fn disk_text(&self, name: &str) -> Vec<u8> {
        let bytes = devices::read(&self.disk.join(name), 4096).unwrap_or_default();
        bytes.trim_ascii().to_vec()
    }
    pub fn disk_number(&self, name: &str) -> Option<u64> {
        devices::number(&self.disk_text(name)).ok()
    }
    pub fn queues(&self) -> usize {
        fs::read_dir(self.disk.join("mq")).map_or(1, |d| d.count().max(1))
    }
    pub fn bytes(&self) -> u64 {
        let sectors = self.number("size");
        sectors
            .and_then(|n| n.checked_mul(512))
            .unwrap_or(self.bytes)
    }
    /// A device-mapper device goes by the name it was given.
    pub fn shown(&self) -> OsString {
        let given = self.text("dm/name");
        if given.is_empty() {
            self.name.clone()
        } else {
            OsString::from_vec(given)
        }
    }
    pub fn path(&self) -> PathBuf {
        let shown = self.shown();
        let dir = if shown == self.name {
            "/dev"
        } else {
            "/dev/mapper"
        };
        Path::new(dir).join(shown)
    }
    pub fn is_empty_loop(&self) -> bool {
        self.major == 7 && !self.partition && self.bytes() == 0
    }
    pub fn kind(&self) -> String {
        if self.partition {
            return "part".into();
        }
        let lower = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).to_lowercase();
        let name = self.name.as_bytes();
        if name.starts_with(b"loop") {
            return "loop".into();
        }
        if name.starts_with(b"dm-") {
            let uuid = lower(self.text("dm/uuid"));
            let word = uuid.split('-').next().unwrap_or_default();
            return match word {
                "" => "dm".into(),
                word if word.starts_with("part") => "part".into(),
                word => word.into(),
            };
        }
        if name.starts_with(b"md") {
            let level = lower(self.text("md/level"));
            return if level.is_empty() { "md".into() } else { level };
        }
        // The SCSI peripheral device types.
        match self.number("device/type") {
            Some(1) => "tape",
            Some(2) => "printer",
            Some(3) => "processor",
            Some(4) => "worm",
            Some(5) => "rom",
            Some(6) => "scanner",
            Some(7) => "mo-disk",
            Some(8) => "changer",
            Some(9) => "comm",
            Some(12) => "raid",
            Some(13) => "enclosure",
            Some(14) => "rbc",
            Some(17) => "osd",
            _ => "disk",
        }
        .into()
    }
    /// The subsystems of the device and of what it is attached to.
    pub fn subsystems(&self) -> Vec<String> {
        let Ok(start) = self.disk.canonicalize() else {
            return Vec::new();
        };
        let mut found: Vec<String> = Vec::new();
        for dir in start.ancestors() {
            let Ok(link) = fs::read_link(dir.join("subsystem")) else {
                continue;
            };
            let name = link
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            if !found.contains(&name) {
                found.push(name)
            }
        }
        found
    }
    pub fn transport(&self) -> String {
        let place = self.disk.canonicalize().unwrap_or_default();
        let chain = self.subsystems();
        let on = |name: &str| chain.iter().any(|s| s == name);
        let part = |start: &str| {
            place.components().any(|c| {
                let name = c.as_os_str().as_bytes();
                name.strip_prefix(start.as_bytes())
                    .is_some_and(|rest| rest.first().is_some_and(u8::is_ascii_digit))
            })
        };
        let kind = if on("nvme") {
            "nvme"
        } else if on("virtio") {
            "virtio"
        } else if on("usb") {
            "usb"
        } else if part("session") {
            "iscsi"
        } else if part("rport-") {
            "fc"
        } else if part("end_device-") {
            "sas"
        } else if part("ata") {
            "sata"
        } else if on("mmc") {
            "mmc"
        } else {
            ""
        };
        kind.into()
    }
    /// `HOST:CHANNEL:TARGET:LUN` of a SCSI disk.
    pub fn scsi_address(&self) -> Vec<u8> {
        let Ok(device) = self.dir.join("device").canonicalize() else {
            return Vec::new();
        };
        let name = device.file_name().unwrap_or_default().as_bytes();
        let fields: Vec<_> = name.split(|&b| b == b':').collect();
        let numeric = |f: &&[u8]| !f.is_empty() && f.iter().all(u8::is_ascii_digit);
        if fields.len() == 4 && fields.iter().all(numeric) {
            name.to_vec()
        } else {
            Vec::new()
        }
    }
}

/// The devices, and how the caller reads them.
pub struct System {
    pub root: PathBuf,
    /// Whether `root` is a copy of another system's files.
    pub copy: bool,
    pub devices: Vec<Device>,
    pub mounts: Vec<bu_mount::Mount>,
}

impl System {
    pub fn read(root: &Path, copy: bool) -> io::Result<Self> {
        let mounts = if copy {
            match bu_mount::read(root.join("proc/self/mountinfo").as_os_str(), true) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
                v => v?,
            }
        } else {
            bu_mount::mounts()?
        };
        let mut devs = Vec::new();
        let mut add = |major, minor, name: OsString, bytes| {
            if devs.iter().any(|d: &Device| d.name == name) {
                return;
            }
            let dir = entry::sysfs(root, major, minor);
            let partition = dir.join("partition").exists();
            let disk = if partition {
                dir.join("..")
            } else {
                dir.clone()
            };
            devs.push(Device {
                major,
                minor,
                name,
                bytes,
                dir,
                disk,
                parents: Vec::new(),
                children: Vec::new(),
                partition,
                properties: OnceCell::new(),
                contents: OnceCell::new(),
                entry: OnceCell::new(),
            });
        };
        for d in devices::list(root)? {
            add(d.major.into(), d.minor.into(), d.name, d.bytes)
        }
        // /proc/partitions leaves out devices without a size.
        for found in fs::read_dir(root.join("sys/block"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let text = devices::read(&found.path().join("dev"), 64).unwrap_or_default();
            let text = String::from_utf8_lossy(&text);
            if let Some((major, minor)) = text.trim().split_once(':') {
                if let (Ok(major), Ok(minor)) = (major.parse(), minor.parse()) {
                    add(major, minor, found.file_name(), 0)
                }
            }
        }
        devs.sort_by_key(Device::order);
        let mut system = Self {
            root: root.to_path_buf(),
            copy,
            devices: devs,
            mounts,
        };
        for i in 0..system.devices.len() {
            for parent in system.made_of(i) {
                system.devices[i].parents.push(parent);
                system.devices[parent].children.push(i);
            }
        }
        Ok(system)
    }

    /// The devices that this one is part of or built on.
    fn made_of(&self, i: usize) -> Vec<usize> {
        let d = &self.devices[i];
        let find = |name: &OsStr| self.devices.iter().position(|d| d.name == name);
        if d.partition {
            let disk = d.disk.canonicalize().ok();
            return disk
                .and_then(|dir| find(dir.file_name()?))
                .into_iter()
                .collect();
        }
        if d.dir.exists() {
            let slaves = fs::read_dir(d.dir.join("slaves")).into_iter().flatten();
            let mut found: Vec<_> = slaves
                .flatten()
                .filter_map(|e| find(&e.file_name()))
                .filter(|&j| j != i)
                .collect();
            found.sort_unstable();
            return found;
        }
        // Without sysfs, accept a numeric suffix (or pN after a numbered disk).
        let name = d.name.as_bytes();
        let disk = |(j, other): &(usize, &Device)| {
            let base = other.name.as_bytes();
            let Some(mut rest) = name.strip_prefix(base).filter(|_| *j != i) else {
                return false;
            };
            if base.last().is_some_and(u8::is_ascii_digit) {
                let Some(number) = rest.strip_prefix(b"p") else {
                    return false;
                };
                rest = number;
            }
            !rest.is_empty() && rest.iter().all(u8::is_ascii_digit)
        };
        self.devices
            .iter()
            .enumerate()
            .filter(disk)
            .max_by_key(|(_, d)| d.name.len())
            .map(|(j, _)| j)
            .into_iter()
            .collect()
    }

    /// The device that a path names.
    pub fn find(&self, path: &OsStr) -> Option<usize> {
        use std::os::unix::fs::FileTypeExt;
        let input = Path::new(path);
        if !self.copy {
            let meta = fs::metadata(input).ok()?;
            let number = bu_mount::device(meta.rdev());
            return self
                .devices
                .iter()
                .position(|d| (d.major, d.minor) == number)
                .filter(|_| meta.file_type().is_block_device());
        }
        let resolved = input
            .strip_prefix("/")
            .ok()
            .and_then(|rel| fs::canonicalize(self.root.join(rel)).ok())
            .and_then(|p| {
                let inside = p.strip_prefix(fs::canonicalize(&self.root).ok()?).ok()?;
                Some(Path::new("/").join(inside))
            });
        let wanted = resolved.as_deref().unwrap_or(input);
        self.devices.iter().position(|d| d.path() == wanted)
    }

    /// The first of these udev properties that the device has.
    pub fn property(&self, d: &Device, names: &[&str]) -> Vec<u8> {
        let all = d.properties.get_or_init(|| {
            let name = format!("run/udev/data/b{}:{}", d.major, d.minor);
            let mut found = properties(&self.root.join(name));
            // In a copied system the device's own file may hold them.
            if self.copy && found.is_empty() {
                found = properties(&self.node(d));
            }
            found
        });
        for name in names {
            if let Some((_, value)) = all.iter().find(|(k, _)| k == name.as_bytes()) {
                if name.ends_with("_ENC") {
                    return decode(value).trim_ascii().to_vec();
                }
                return value.clone();
            }
        }
        Vec::new()
    }

    pub fn node(&self, d: &Device) -> PathBuf {
        let path = d.path();
        self.root.join(path.strip_prefix("/").unwrap_or(&path))
    }

    /// The device's file system and partition table, from udev or by reading
    /// the device, which needs its permission.
    pub fn contents<'a>(&self, d: &'a Device) -> &'a Contents {
        d.contents.get_or_init(|| {
            let from = |names: &[&str]| self.property(d, names);
            let mut found = Contents {
                kind: from(&["ID_FS_TYPE"]),
                version: from(&["ID_FS_VERSION"]),
                label: from(&["ID_FS_LABEL_ENC", "ID_FS_LABEL"]),
                uuid: from(&["ID_FS_UUID_ENC", "ID_FS_UUID"]),
                table: from(&["ID_PART_TABLE_TYPE", "ID_PART_ENTRY_SCHEME"]),
                table_uuid: from(&["ID_PART_TABLE_UUID"]),
            };
            if !found.kind.is_empty() || !found.table.is_empty() {
                return found;
            }
            let probed = File::open(self.node(d)).and_then(|mut f| bu_probe::probe(&mut f));
            for s in probed.unwrap_or_default() {
                if s.partition {
                    if s.kind != "PMBR" && found.table.is_empty() {
                        found.table = s.kind.into();
                        found.table_uuid = s.uuid.into_bytes();
                    }
                } else if found.kind.is_empty() {
                    found.kind = s.kind.into();
                    found.version = s.version.into_bytes();
                    found.label = s.label;
                    found.uuid = s.uuid.into_bytes();
                }
            }
            found
        })
    }

    /// The device's entry in its disk's partition table.
    pub fn entry<'a>(&self, d: &'a Device) -> Option<&'a Entry> {
        d.entry
            .get_or_init(|| entry::entry(&self.root, d.major, d.minor))
            .as_ref()
    }

    /// Where the device is mounted, and the root of each mount.
    pub fn targets(&self, d: &Device) -> Vec<&bu_mount::Mount> {
        let path = d.path();
        self.mounts
            .iter()
            .rev()
            .filter(|m| m.device == Some((d.major, d.minor)) || m.source == path.as_os_str())
            .collect()
    }

    pub fn swapped(&self, d: &Device) -> bool {
        let table = devices::read(&self.root.join("proc/swaps"), 1 << 20).unwrap_or_default();
        let path = d.path();
        let kernel = Path::new("/dev").join(&d.name);
        table.split(|&b| b == b'\n').skip(1).any(|row| {
            let name = row
                .split(u8::is_ascii_whitespace)
                .next()
                .unwrap_or_default();
            let name = bu_mount::unescape(name);
            name == path.as_os_str() || name == kernel.as_os_str()
        })
    }
}
