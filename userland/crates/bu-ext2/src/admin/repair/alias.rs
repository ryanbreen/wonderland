//! Whether two files lead to the same bytes under different names: a loop device and
//! the file behind it, or a disk and one of its partitions.
use super::*;
use bu_probe::devices::{self, Device};
use std::{fs::Metadata, ops::Range};

/// The major number of loop devices, from the kernel's list of device numbers
/// (admin-guide/devices.txt).
const LOOP: u64 = 7;

/// What holds bytes.
#[derive(Debug, PartialEq)]
enum Holder {
    /// A file, or the name of a device: its file system, and its inode.
    File(u64, u64),
    Device((u64, u64)),
    /// A disk that nothing tells the name of.
    Unknown,
}
/// Which bytes of a holder a file leads to. Without sysfs, that can be a part of them
/// whose place is not known.
struct Part {
    holder: Holder,
    bytes: Range<u64>,
    sure: bool,
}

/// The disk of a partition, or the device itself if it is not one, by the names that
/// the kernel lists: those of partitions are the name of the disk and a number, with a
/// p between them if the disk's own name ends in a digit. One that is not listed can be
/// either, also when it has the major number of loop devices.
fn disk(all: &[Device], number: (u64, u64)) -> Holder {
    let its = |device: &Device| (u64::from(device.major), u64::from(device.minor));
    let Some(device) = all.iter().find(|&device| its(device) == number) else {
        return Holder::Unknown;
    };
    let mut whole = device.name.as_bytes();
    while let [rest @ .., b'0'..=b'9'] = whole {
        whole = rest;
    }
    if let [rest @ .., b'0'..=b'9', b'p'] = whole {
        whole = &whole[..rest.len() + 1];
    }
    let parent = all.iter().find(|device| device.name.as_bytes() == whole);
    Holder::Device(parent.map_or(number, its))
}

/// All that a part of a file leads to, and which bytes of it.
fn reach(f: &File, part: Range<u64>, mut sure: bool, found: &mut Vec<Part>) -> Result<()> {
    let mut add = |holder: Holder, bytes: &Range<u64>, sure: bool| {
        let bytes = bytes.clone();
        found.push(Part {
            holder,
            bytes,
            sure,
        });
    };
    let meta = f.metadata()?;
    add(Holder::File(meta.dev(), meta.ino()), &part, sure);
    if !meta.file_type().is_block_device() {
        return Ok(());
    }
    let (mut device, mut part) = (bu_mount::device(meta.rdev()), part);
    add(Holder::Device(device), &part, sure);
    let text = |path: PathBuf| fs::read_to_string(path).unwrap_or_default();
    let mut dir = PathBuf::from(format!("/sys/dev/block/{}:{}", device.0, device.1));
    let mut known = dir.exists();
    if dir.join("partition").exists() {
        // Sectors have 512 bytes there, whatever the device has.
        let start = text(dir.join("start")).trim().parse::<u64>().ok();
        dir.push("..");
        let whole = text(dir.join("dev"));
        let numbers = whole.trim().split_once(':');
        let numbers = numbers.and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)));
        if let Some((start, whole)) = start.zip(numbers) {
            part = moved(&part, start.saturating_mul(512));
            device = whole;
            add(Holder::Device(device), &part, sure);
        } else {
            known = false;
        }
    }
    let mut named = true;
    if !known {
        let found = disk(&devices::list(Path::new("/")).unwrap_or_default(), device);
        if found != Holder::Device(device) {
            (part, sure) = (0..u64::MAX, false);
            match found {
                Holder::Device(whole) => device = whole,
                _ => named = false,
            }
            add(found, &part, sure);
        }
    }
    if named && device.0 != LOOP {
        return Ok(());
    }
    // One without a file behind it has no status, and neither has another device. A
    // partition of a loop device has that of the whole.
    if let Ok(status) = bu_sys::loopdev::status(f) {
        part = moved(&part, status.offset);
        // Behind it can be a device again. The name that losetup gave is cut after 63
        // bytes, but does without sysfs.
        let name = text(dir.join("loop/backing_file"));
        let names = [name.trim_end_matches('\n').as_bytes(), &status.reference];
        for name in names.map(OsStr::from_bytes) {
            let same = |meta: Metadata| (meta.dev(), meta.ino()) == (status.device, status.inode);
            if fs::metadata(name).is_ok_and(same) {
                let under = File::open(name)?;
                if same(under.metadata()?) {
                    return reach(&under, part, sure, found);
                }
            }
        }
        add(Holder::File(status.device, status.inode), &part, sure);
        if !known {
            add(Holder::Unknown, &part, false);
        }
    }
    Ok(())
}
fn moved(part: &Range<u64>, by: u64) -> Range<u64> {
    part.start.saturating_add(by)..part.end.saturating_add(by)
}

/// Whether what is written to one file changes the other.
pub(super) fn is_shared(a: &File, b: &File) -> Result<bool> {
    let all = |f: &File| {
        let mut found = Vec::new();
        // A file can get any length.
        let size = match f.metadata()?.file_type().is_block_device() {
            true => bu_probe::size(f)?,
            false => 0,
        };
        let end = if size == 0 { u64::MAX } else { size };
        reach(f, 0..end, true, &mut found)?;
        Ok::<_, Error>(found)
    };
    let (a, b) = (all(a)?, all(b)?);
    let mut unclear = false;
    for (one, other) in a
        .iter()
        .flat_map(|one| b.iter().map(move |other| (one, other)))
    {
        let meet = one.bytes.start < other.bytes.end && other.bytes.start < one.bytes.end;
        if one.holder == other.holder && meet && one.holder != Holder::Unknown {
            if one.sure && other.sure {
                return Ok(true);
            }
            unclear = true;
        }
        // It could be any disk.
        let is_disk = |part: &Part| !matches!(part.holder, Holder::File(..));
        let unknown = |part: &Part| part.holder == Holder::Unknown;
        unclear |= unknown(one) && is_disk(other) || unknown(other) && is_disk(one);
    }
    if unclear {
        return Err(Error::other(
            "without /sys, it is not known whether input and output are on one disk",
        ));
    }
    Ok(false)
}

#[test]
fn a_partition_has_the_disk_of_its_name() {
    let names = [
        "sda",
        "sda1",
        "sda12",
        "sdp",
        "sdp1",
        "nvme0n1",
        "nvme0n1p2",
        "nvme0n2",
        "loop1",
        "loop1p3",
        "loop11",
        "dm-0",
        "xvda1",
    ];
    let all = (0..).zip(names).map(|(minor, name)| Device {
        major: 259,
        minor,
        bytes: 0,
        name: name.into(),
    });
    let all: Vec<_> = all.collect();
    let of = |name: &str| {
        let device = all.iter().find(|device| device.name == name).unwrap();
        match disk(&all, (259, u64::from(device.minor))) {
            Holder::Device((_, minor)) => names[minor as usize],
            other => panic!("{other:?}"),
        }
    };
    for (name, whole) in [
        ("sda1", "sda"),
        ("sda12", "sda"),
        ("sdp1", "sdp"),
        ("nvme0n1p2", "nvme0n1"),
        ("loop1p3", "loop1"),
    ] {
        assert_eq!((of(name), of(whole)), (whole, whole));
    }
    for name in ["nvme0n2", "loop11", "dm-0", "xvda1"] {
        assert_eq!(of(name), name);
    }
    for unlisted in [(8, 0), (LOOP, 1)] {
        assert_eq!(disk(&all, unlisted), Holder::Unknown);
    }
}
