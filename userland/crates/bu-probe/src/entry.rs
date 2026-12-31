//! What a partition's own table says of it: its number, type, UUID, and name.
//! sysfs gives the disk, the number, and the place; the disk's MBR or GPT
//! (UEFI 2.10, chapter 5) gives the rest.
use crate::{devices, u32at, uuid};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

pub struct Entry {
    /// `gpt` or `dos`.
    pub scheme: &'static str,
    /// The GPT entry's GUID, or the disk's MBR identifier and the number.
    pub uuid: String,
    /// The GPT type GUID in lower case, or the MBR type byte as `0x83`.
    pub kind: String,
    pub name: String,
    /// The MBR status byte or the GPT attributes.
    pub flags: u64,
    pub number: u64,
    /// In units of 512 bytes, as sysfs counts.
    pub start: u64,
    pub size: u64,
    /// The disk's `MAJOR:MINOR`.
    pub disk: String,
}

/// The sysfs directory of a block device.
pub fn sysfs(root: &Path, major: u64, minor: u64) -> PathBuf {
    root.join(format!("sys/dev/block/{major}:{minor}"))
}

pub(crate) fn number(dir: &Path, name: &str) -> Option<u64> {
    devices::number(&devices::read(&dir.join(name), 64).ok()?).ok()
}

/// Whether the device is a partition rather than a whole disk: one of the kernel's, or one that
/// device-mapper makes.
pub fn is_partition(root: &Path, major: u64, minor: u64) -> bool {
    let dir = sysfs(root, major, minor);
    dir.join("partition").exists() || is_mapped(&dir)
}

/// Whether the device with this sysfs directory is a partition that device-mapper makes, whose
/// identifier begins with "part".
pub fn is_mapped(dir: &Path) -> bool {
    devices::read(&dir.join("dm/uuid"), 256).is_ok_and(|id| id.get(..4).is_some_and(|word| word.eq_ignore_ascii_case(b"part")))
}

/// Whether the kernel has partitions or mappings (of RAID or LVM) on this
/// device.
pub fn is_divided(root: &Path, major: u64, minor: u64) -> bool {
    let dir = sysfs(root, major, minor);
    let any = |dir: &Path, wanted: &dyn Fn(&Path) -> bool| {
        std::fs::read_dir(dir).is_ok_and(|mut all| all.any(|e| e.is_ok_and(|e| wanted(&e.path()))))
    };
    any(&dir, &|p| p.join("partition").exists()) || any(&dir.join("holders"), &|_| true)
}

/// The partitions that the kernel has of a disk, each with its start and its size in bytes.
pub fn partitions(root: &Path, major: u64, minor: u64) -> Option<Vec<(u32, [u64; 2])>> {
    let all = std::fs::read_dir(sysfs(root, major, minor)).ok()?;
    let one = |dir: &Path| {
        let bytes = |name| Some(number(dir, name)? * 512);
        Some((number(dir, "partition")? as u32, [bytes("start")?, bytes("size")?]))
    };
    Some(all.flatten().filter_map(|e| one(&e.path())).collect())
}

/// The table entry of the partition with this device number, or `None` when
/// it is not a partition or its table cannot be read.
pub fn entry(root: &Path, major: u64, minor: u64) -> Option<Entry> {
    let dir = sysfs(root, major, minor);
    let n = number(&dir, "partition")?;
    let parent = dir.canonicalize().ok()?.parent()?.to_path_buf();
    let text = |name: &str| {
        let bytes = devices::read(&parent.join(name), 64).ok()?;
        Some(String::from_utf8(bytes).ok()?.trim().to_owned())
    };
    let sector = number(&parent, "queue/logical_block_size").unwrap_or(512);
    let mut disk = File::open(root.join("dev").join(parent.file_name()?)).ok()?;
    let mut found = read(&mut disk, n, sector).ok()??;
    found.start = number(&dir, "start")?;
    found.size = number(&dir, "size")?;
    found.disk = text("dev")?;
    Some(found)
}

fn at(disk: &mut (impl Read + Seek), offset: u64, len: usize) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; len];
    disk.seek(SeekFrom::Start(offset))?;
    disk.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn read(disk: &mut (impl Read + Seek), n: u64, sector: u64) -> io::Result<Option<Entry>> {
    let mut found = Entry {
        scheme: "dos",
        uuid: String::new(),
        kind: String::new(),
        name: String::new(),
        flags: 0,
        number: n,
        start: 0,
        size: 0,
        disk: String::new(),
    };
    let header = at(disk, sector, 92)?;
    if &header[..8] == b"EFI PART" {
        let quad = |b: &[u8]| b[..8].try_into().map(u64::from_le_bytes).unwrap_or(0);
        let (table, count, width) = (quad(&header[72..]), u32at(&header, 80), u32at(&header, 84));
        if n > count.into() || !(128..=4096).contains(&width) || table > u64::MAX >> 13 {
            return Ok(None);
        }
        let row = at(disk, table * sector + (n - 1) * u64::from(width), 128)?;
        found.scheme = "gpt";
        found.kind = uuid(&row, true);
        found.uuid = uuid(&row[16..], true);
        found.flags = quad(&row[48..]);
        let units = row[56..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&c| c != 0);
        found.name = char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect();
        return Ok((!found.kind.is_empty()).then_some(found));
    }
    let first = at(disk, 0, 512)?;
    if first[510..] != [85, 170] {
        return Ok(None);
    }
    found.uuid = format!("{:08x}-{n:02x}", u32at(&first, 440));
    let extended = |row: &[u8]| matches!(row[4], 5 | 0xf | 0x85);
    let mut row = Vec::new();
    if (1..=4).contains(&n) {
        row = first[446 + 16 * (n as usize - 1)..][..16].to_vec();
    } else if let Some(outer) = first[446..510].chunks_exact(16).find(|r| extended(r)) {
        // Logical partitions are a chain of boot records, counted from 5.
        let base = u64::from(u32at(outer, 8));
        let mut place = base;
        for i in 5..=n.min(255) {
            let record = at(disk, place * sector, 512)?;
            if record[510..] != [85, 170] {
                break;
            }
            if i == n {
                row = record[446..462].to_vec();
            }
            let link = &record[462..478];
            if !extended(link) {
                break;
            }
            place = base + u64::from(u32at(link, 8));
        }
    }
    if row.is_empty() || row[4] == 0 {
        return Ok(None);
    }
    found.flags = row[0].into();
    found.kind = format!("0x{:x}", row[4]);
    Ok(Some(found))
}

#[test]
fn disks_with_partitions_or_mappings() {
    let root = std::env::temp_dir().join(format!("divided-{}", std::process::id()));
    let dir = |n| sysfs(&root, 8, n);
    for n in 0..3 {
        std::fs::create_dir_all(dir(n).join("holders")).unwrap();
        std::fs::create_dir(dir(n).join("queue")).unwrap();
    }
    std::fs::create_dir(dir(0).join("sda1")).unwrap();
    std::fs::write(dir(0).join("sda1/partition"), "1\n").unwrap();
    std::fs::create_dir(dir(1).join("holders/dm-0")).unwrap();
    let found: Vec<_> = (0..4).map(|n| is_divided(&root, 8, n)).collect();
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(found, [true, true, false, false]);
}
/// A disk, a partition of it, and what device-mapper makes: a partition, a volume, and a device
/// without an identifier.
#[test]
fn partitions_of_the_kernel_and_of_device_mapper() {
    let root = std::env::temp_dir().join(format!("mapped-{}", std::process::id()));
    let files = [(0, "size", "8\n"), (1, "partition", "1\n"), (2, "dm/uuid", "part1-LOOP0\n"), (3, "dm/uuid", "LVM-part\n"), (4, "dm/uuid", "\n")];
    for (n, name, text) in files {
        let path = sysfs(&root, 253, n).join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let found: Vec<_> = (0..6).map(|n| is_partition(&root, 253, n)).collect();
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(found, [false, true, true, false, false, false]);
}
#[test]
fn entries_of_both_tables() {
    let mut disk = vec![0; 40 * 512];
    disk[440..444].copy_from_slice(&0x1234_5678u32.to_le_bytes());
    disk[446] = 0x80;
    disk[450] = 0x83;
    disk[446 + 16 + 4] = 5;
    disk[446 + 16 + 8] = 10;
    disk[510..512].copy_from_slice(&[85, 170]);
    // Two logical partitions: the first record links to the second.
    disk[5120 + 450] = 0x82;
    disk[5120 + 466] = 5;
    disk[5120 + 470] = 4;
    disk[5120 + 510..5120 + 512].copy_from_slice(&[85, 170]);
    disk[14 * 512 + 450] = 0xb;
    disk[14 * 512 + 510..14 * 512 + 512].copy_from_slice(&[85, 170]);
    let mut disk = io::Cursor::new(disk);
    let row = |disk: &mut io::Cursor<Vec<u8>>, n| {
        read(disk, n, 512)
            .unwrap()
            .map(|e| (e.uuid, e.kind, e.flags))
    };
    let expect = |id: &str, kind: &str, flags| Some((id.to_owned(), kind.to_owned(), flags));
    assert_eq!(row(&mut disk, 1), expect("12345678-01", "0x83", 128));
    assert_eq!(row(&mut disk, 3), None);
    assert_eq!(row(&mut disk, 5), expect("12345678-05", "0x82", 0));
    assert_eq!(row(&mut disk, 6), expect("12345678-06", "0xb", 0));
    assert_eq!(row(&mut disk, 7), None);
    let mut disk = disk.into_inner();
    disk[512..520].copy_from_slice(b"EFI PART");
    disk[512 + 72] = 2;
    disk[512 + 80] = 128;
    disk[512 + 84] = 128;
    disk[1024..1040].fill(0x11);
    disk[1040..1056].fill(0x22);
    disk[1080] = b'a';
    let found = read(&mut io::Cursor::new(disk), 1, 512).unwrap().unwrap();
    assert_eq!((found.scheme, found.name.as_str()), ("gpt", "a"));
    assert_eq!(found.uuid, "22222222-2222-2222-2222-222222222222");
}
