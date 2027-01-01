//! What the kernel says of each block device: /proc/partitions and sysfs, the
//! properties udev has stored, the file system on it, and where it is mounted.
use bu_probe::{
    devices,
    entry::{self, Entry},
};
use bu_sys::disk::Block;
use std::{
    cell::OnceCell,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io,
    os::fd::AsFd,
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
    file: OnceCell<Properties>,
    udev: OnceCell<Properties>,
    contents: OnceCell<Contents>,
    entry: OnceCell<Option<Entry>>,
}

/// The file system and the partition table found on a device.
#[derive(Default, Clone, PartialEq)]
pub struct Contents {
    pub kind: Vec<u8>,
    pub version: Vec<u8>,
    pub label: Vec<u8>,
    pub uuid: Vec<u8>,
    pub table: Vec<u8>,
    pub table_uuid: Vec<u8>,
}

/// What udev has stored for a device, or a copied system has in its place.
#[derive(Default)]
struct Properties {
    values: Vec<(Vec<u8>, Vec<u8>)>,
    /// The other names of the device, below /dev.
    links: Vec<Vec<u8>>,
}

/// Where the properties of a device come from.
#[derive(Clone, Copy, PartialEq)]
pub enum Method {
    /// The device's own file in a copied system, which holds them as text.
    File,
    Udev,
    /// The contents of the device itself.
    Blkid,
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

fn properties(path: &Path) -> Properties {
    let mut found = Properties::default();
    let data = devices::read(path, 1 << 20).unwrap_or_default();
    for line in data.split(|&b| b == b'\n') {
        if let Some(link) = line.strip_prefix(b"S:") {
            found.links.push(link.to_vec());
            continue;
        }
        let line = line.strip_prefix(b"E:").unwrap_or(line);
        if let Some(at) = line.iter().position(|&b| b == b'=') {
            let value = (line[..at].to_vec(), line[at + 1..].to_vec());
            found.values.push(value)
        }
    }
    found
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
    /// What a device says of itself, with the blanks that fill it up.
    pub fn padded(&self, name: &str) -> Vec<u8> {
        let mut bytes = devices::read(&self.dir.join(name), 4096).unwrap_or_default();
        bytes.pop_if(|last| *last == b'\n');
        bytes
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
    /// How many queues the kernel lists for the disk, if it does.
    pub fn queues(&self) -> Option<usize> {
        let queues = fs::read_dir(self.disk.join("mq")).ok()?;
        Some(queues.count().max(1))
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
        if self.partition || entry::is_mapped(&self.dir) {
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
        // Breenix keeps the disks in one place, and what each is attached to only in `device`.
        // On Linux that is one of the directories above already.
        // A disk without it has no more, and an empty path would be the working directory.
        let attached = start.join("device").canonicalize().ok();
        let attached = attached.iter().flat_map(|dir| dir.ancestors());
        let mut found: Vec<String> = Vec::new();
        for dir in start.ancestors().chain(attached) {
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
    /// Whether the disk or what it is attached to can be taken away: the
    /// nearest of them that says so decides.
    pub fn hot_plugged(&self) -> bool {
        let Ok(place) = self.disk.canonicalize() else {
            return false;
        };
        let said = |dir: &Path| {
            let text = devices::read(&dir.join("removable"), 64).ok()?;
            match text.trim_ascii() {
                b"removable" => Some(true),
                b"fixed" => Some(false),
                _ => None,
            }
        };
        place.ancestors().find_map(said).unwrap_or(false)
    }
    pub fn transport(&self) -> String {
        let place = self.disk.canonicalize().unwrap_or_default();
        // The SCSI host that a disk is attached to has a class for its kind.
        let address = self.scsi_address();
        let host = address.split(|&b| b == b':').next().unwrap_or_default();
        let classes = place.ancestors().find(|dir| dir.ends_with("sys"));
        let classes = classes.map(|dir| dir.join("class"));
        let attached = |class: &str, name: &str| {
            let host = [b"host", host].concat();
            let dir = classes.as_ref()?.join(class).join(OsStr::from_bytes(&host));
            dir.join(name).exists().then_some(dir)
        };
        for kind in ["spi", "sas", "fc", "iscsi"] {
            if !host.is_empty() && attached(&format!("{kind}_host"), "").is_some() {
                return kind.into();
            }
        }
        let chain = self.subsystems();
        let on = |name: &str| chain.iter().any(|s| s == name);
        let part = |start: &str| {
            place.components().any(|c| {
                let name = c.as_os_str().as_bytes();
                name.strip_prefix(start.as_bytes())
                    .is_some_and(|rest| rest.first().is_some_and(u8::is_ascii_digit))
            })
        };
        let kind = if on("nvme") || self.name.as_bytes().starts_with(b"nvme") {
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
        } else if part("ata") || on("ata") {
            let driver = attached("scsi_host", "proc_name");
            let driver = driver.and_then(|dir| devices::read(&dir.join("proc_name"), 64).ok());
            let driver = driver.unwrap_or_default();
            if driver.starts_with(b"ata") || driver.starts_with(b"pata") {
                "ata"
            } else {
                "sata"
            }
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
    /// Where to look for properties, the first place first.
    methods: Vec<Method>,
}

impl System {
    pub fn read(root: &Path, copy: bool, methods: Vec<Method>) -> io::Result<Self> {
        // A copy may have the files of sysfs alone.
        let absent = |e: &io::Error| copy && e.kind() == io::ErrorKind::NotFound;
        let mounts = if copy {
            match bu_mount::read(root.join("proc/self/mountinfo").as_os_str(), true) {
                Err(e) if absent(&e) => Vec::new(),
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
                file: OnceCell::new(),
                udev: OnceCell::new(),
                contents: OnceCell::new(),
                entry: OnceCell::new(),
            });
        };
        let listed = match devices::list(root) {
            Err(e) if absent(&e) => Vec::new(),
            v => v?,
        };
        for d in listed {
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
            methods,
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

    fn properties<'a>(&self, d: &'a Device, method: Method) -> Option<&'a Properties> {
        match method {
            Method::File if self.copy => Some(d.file.get_or_init(|| properties(&self.node(d)))),
            Method::Udev => Some(d.udev.get_or_init(|| {
                let name = format!("run/udev/data/b{}:{}", d.major, d.minor);
                properties(&self.root.join(name))
            })),
            _ => None,
        }
    }

    /// The first of these properties that one method has.
    fn stored(&self, d: &Device, method: Method, names: &[&str]) -> Vec<u8> {
        let Some(all) = self.properties(d, method) else {
            return Vec::new();
        };
        for name in names {
            if let Some((_, value)) = all.values.iter().find(|(k, _)| k == name.as_bytes()) {
                // Disks pad their names with spaces. Those of a label are its
                // own.
                let padded = matches!(*name, "ID_MODEL_ENC" | "ID_VENDOR_ENC");
                return match name.ends_with("_ENC") {
                    true if padded => decode(value).trim_ascii().to_vec(),
                    true => decode(value),
                    false => value.clone(),
                };
            }
        }
        Vec::new()
    }

    /// The first of these properties that the device has.
    pub fn property(&self, d: &Device, names: &[&str]) -> Vec<u8> {
        let mut found = self.methods.iter().map(|&m| self.stored(d, m, names));
        found.find(|value| !value.is_empty()).unwrap_or_default()
    }

    /// The shortest of the names that udev gives a device for good.
    pub fn id_link(&self, d: &Device) -> Vec<u8> {
        let all = self.methods.iter().filter_map(|&m| self.properties(d, m));
        all.flat_map(|p| &p.links)
            .filter_map(|link| link.strip_prefix(b"disk/by-id/"))
            .min_by_key(|link| link.len())
            .unwrap_or_default()
            .to_vec()
    }

    pub fn node(&self, d: &Device) -> PathBuf {
        let path = d.path();
        self.root.join(path.strip_prefix("/").unwrap_or(&path))
    }

    /// The device's file system and partition table, from udev or by reading
    /// the device, which needs its permission.
    pub fn contents<'a>(&self, d: &'a Device) -> &'a Contents {
        d.contents.get_or_init(|| {
            for &method in &self.methods {
                let found = match method {
                    Method::Blkid => self.probed(d),
                    _ => self.recorded(d, method),
                };
                if found != Contents::default() {
                    return found;
                }
            }
            Contents::default()
        })
    }
    fn recorded(&self, d: &Device, method: Method) -> Contents {
        let from = |names: &[&str]| self.stored(d, method, names);
        Contents {
            kind: from(&["ID_FS_TYPE"]),
            version: from(&["ID_FS_VERSION"]),
            label: from(&["ID_FS_LABEL_ENC", "ID_FS_LABEL"]),
            uuid: from(&["ID_FS_UUID_ENC", "ID_FS_UUID"]),
            table: from(&["ID_PART_TABLE_TYPE", "ID_PART_ENTRY_SCHEME"]),
            table_uuid: from(&["ID_PART_TABLE_UUID"]),
        }
    }
    /// 1 for a read-only device. The device itself is asked when sysfs does not say.
    pub fn read_only(&self, d: &Device) -> u64 {
        let ask = || {
            if self.copy {
                return None;
            }
            let node = File::open(self.node(d)).ok()?;
            Block::ReadOnly.send(node.as_fd(), 0).ok()
        };
        let known = d.number("ro").or_else(|| d.disk_number("ro"));
        known.unwrap_or_else(|| ask().map_or(0, |flag| u64::from(flag != 0)))
    }
    fn probed(&self, d: &Device) -> Contents {
        let mut found = Contents::default();
        let probed = File::open(self.node(d)).and_then(|mut f| bu_probe::identify(&mut f));
        for s in probed.unwrap_or_default() {
            if s.partition {
                if found.table.is_empty() {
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
    }

    /// A fact from the device's entry in its disk's partition table: the
    /// property that holds it, or the table itself.
    pub fn entry(&self, d: &Device, property: &str, field: fn(&Entry) -> String) -> Vec<u8> {
        let mut found = self.methods.iter().map(|&method| {
            if method != Method::Blkid {
                return self.stored(d, method, &[property]);
            }
            let entry = d
                .entry
                .get_or_init(|| entry::entry(&self.root, d.major, d.minor));
            entry.as_ref().map(field).unwrap_or_default().into_bytes()
        });
        found.find(|value| !value.is_empty()).unwrap_or_default()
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    /// Breenix keeps a disk in a place of its own, and only `device` leads to its bus.
    #[test]
    fn a_disk_has_the_bus_of_what_its_device_link_leads_to() {
        let root = std::env::temp_dir().join(format!("lsblk-bus-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (disk, number, bus, place, transport) in [
            (
                "vda",
                "253:0",
                "virtio",
                "pci0000:00/0000:00:03.0/virtio1",
                "virtio",
            ),
            ("sda", "8:0", "ata", "pci0000:00/0000:00:17.0/ata1", "sata"),
        ] {
            let sys = root.join("sys");
            let (block, device) = (
                sys.join("block").join(disk),
                sys.join("devices").join(place),
            );
            let kind = sys.join("bus").join(bus);
            let numbers = sys.join("dev/block");
            for dir in [&block, &device, &kind, &numbers] {
                fs::create_dir_all(dir).unwrap();
            }
            fs::write(block.join("dev"), number).unwrap();
            symlink(&block, numbers.join(number)).unwrap();
            fs::write(block.join("size"), "2048\n").unwrap();
            symlink(&device, block.join("device")).unwrap();
            symlink(&kind, device.join("subsystem")).unwrap();
            let system = System::read(&root, true, Vec::new()).unwrap();
            let found = system.devices.iter().find(|d| d.name == *disk).unwrap();
            assert_eq!(found.subsystems(), [bus]);
            assert_eq!(found.transport(), transport);
        }
        fs::remove_dir_all(&root).unwrap();
    }
}
