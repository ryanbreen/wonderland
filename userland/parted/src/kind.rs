//! The types of partitions, the flags that stand for them, and the file systems.
use crate::words::find;
use bu_part::{foreign, Part, Partition, Scheme, Table};

/// How a table keeps a flag of a partition.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Keeps {
    /// The partition is of the first of these types.
    Type(&'static [&'static str]),
    /// A bit of the attributes of an entry.
    Bit(u32),
    /// The mark of the partition to boot from.
    Active,
    /// Any of these bits of the attributes, of which the second ones are set.
    Any(usize, usize),
    /// The name of a partition of Linux on a Mac.
    Name,
    /// The number of the partition is in this field of an SGI volume header.
    Mark(usize),
    /// The name of the file is in the SGI volume header.
    File,
    /// Nowhere. The label has no flags, but scripts set these.
    Nowhere,
    /// A type for a hidden file system, 0x10 above the usual one.
    Hidden,
    /// A type that says that sectors are counted, and not cylinders.
    Lba,
}
use Keeps::*;

/// The type of a partition without any other meaning.
const LINUX: [&str; 2] = ["83", "0FC63DAF-8483-4772-8E79-3D69D8477DE4"];
const DATA: &str = "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7";
const SWAP: &str = "0657FD6D-A4AB-43C4-84E5-0933C84B4F4F";
const APPLE: &str = "48465300-0000-11AA-AA11-00306543ECAC";
const ESP: &str = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B";

const GPT: [(&str, Keeps); 19] = [
    ("boot", Type(&[ESP])),
    ("swap", Type(&[SWAP])),
    ("hidden", Bit(0)),
    ("raid", Type(&["A19D880F-05FC-4D3B-A006-743F0F84911E"])),
    ("lvm", Type(&["E6D6D379-F507-44C2-A23C-238F2A3DF928"])),
    ("hp-service", Type(&["E2A1E728-32E3-11D6-A682-7B03A0000000"])),
    ("prep", Type(&["9E1A2D38-C612-4316-AA26-8B49521E5A8B"])),
    ("msftres", Type(&["E3C9E316-0B5C-4DB8-817D-F92DF00215AE"])),
    ("bios_grub", Type(&["21686148-6449-6E6F-744E-656564454649"])),
    ("atvrecv", Type(&["5265636F-7665-11AA-AA11-00306543ECAC"])),
    ("diag", Type(&["DE94BBA4-06D1-4D40-A16A-BFD50179D6AC"])),
    ("legacy_boot", Bit(2)),
    ("msftdata", Type(&[DATA])),
    ("irst", Type(&["D3BFE2DE-3DAF-11DF-BA40-E3A556D89593"])),
    ("esp", Type(&[ESP])),
    ("chromeos_kernel", Type(&["FE3A2A5D-4F32-41A7-B725-ACCC3285A309"])),
    ("bls_boot", Type(&["BC13C2FF-59E6-4262-A352-B275FD6F7172"])),
    ("linux-home", Type(&["933AC7E1-2EB4-4F13-B844-0E14E2AEF915"])),
    ("no_automount", Bit(63)),
];

const DOS: [(&str, Keeps); 13] = [
    ("boot", Active),
    ("swap", Type(&["82"])),
    ("hidden", Hidden),
    ("raid", Type(&["fd"])),
    ("lvm", Type(&["8e", "fe"])),
    ("lba", Lba),
    ("palo", Type(&["f0"])),
    ("prep", Type(&["41"])),
    ("msftres", Type(&["27"])),
    ("diag", Type(&["12", "de"])),
    ("irst", Type(&["84"])),
    ("esp", Type(&["ef"])),
    ("bls_boot", Type(&["ea"])),
];

const SUN: [(&str, Keeps); 4] =
    [("boot", Type(&["1"])), ("root", Type(&["2"])), ("raid", Type(&["fd"])), ("lvm", Type(&["8e"]))];
const SGI: [(&str, Keeps); 3] = [("boot", File), ("root", Mark(foreign::ROOT)), ("swap", Mark(foreign::SWAP))];
const BSD: [(&str, Keeps); 3] = [("boot", Nowhere), ("raid", Nowhere), ("lvm", Nowhere)];
const MAC: [(&str, Keeps); 5] = [
    ("boot", Type(&[foreign::BOOTSTRAP])),
    ("root", Name),
    ("swap", Name),
    ("raid", Type(&["Linux_RAID"])),
    ("lvm", Type(&["Linux_LVM"])),
];
const AMIGA: [(&str, Keeps); 4] = [("boot", Bit(0)), ("hidden", Bit(1)), ("raid", Bit(2)), ("lvm", Bit(3))];
const ATARI: [(&str, Keeps); 1] = [("boot", Any(0xfe, foreign::START))];
const PC98: [(&str, Keeps); 2] = [("boot", Active), ("hidden", Bit(0))];
const _: () = assert!(foreign::HIDDEN == 1);

/// The type of a file in the volume header of an SGI disk.
pub const FILE: &str = "file";

/// The types of a DOS table that can be hidden, and what they are then.
const HIDDEN: [(&str, &str); 7] = [
    ("1", "11"),
    ("4", "14"),
    ("6", "16"),
    ("7", "17"),
    ("b", "1b"),
    ("c", "1c"),
    ("e", "1e"),
];
/// The types that count cylinders, and the same ones that count sectors.
const LBA: [(&str, &str); 3] = [("5", "f"), ("6", "e"), ("b", "c")];
/// The other types with the flag "lba". That of a hidden file system stays as it is.
const HIDDEN_LBA: [&str; 4] = ["16", "1b", "1c", "1e"];

fn all(scheme: Scheme) -> &'static [(&'static str, Keeps)] {
    match scheme {
        Scheme::Gpt => &GPT,
        Scheme::Dos => &DOS,
        Scheme::Sun => &SUN,
        Scheme::Sgi => &SGI,
        Scheme::Bsd => &BSD,
        Scheme::Mac => &MAC,
        Scheme::Amiga => &AMIGA,
        Scheme::Atari => &ATARI,
        Scheme::Pc98 => &PC98,
    }
}

/// The type of a partition for Linux.
fn linux(scheme: Scheme) -> &'static str {
    match scheme {
        Scheme::Gpt => LINUX[1],
        Scheme::Dos | Scheme::Sun => LINUX[0],
        Scheme::Sgi => "3",
        Scheme::Bsd => "8",
        Scheme::Mac => "Apple_UNIX_SVR2",
        Scheme::Amiga => "4c4e5800",
        Scheme::Atari => "RAW",
        Scheme::Pc98 => "2062",
    }
}

fn pair(list: &'static [(&str, &str)], kind: &str) -> Option<(&'static str, &'static str)> {
    list.iter().find(|(a, b)| *a == kind || *b == kind).copied()
}

/// The names of the flags that this partition can have.
pub fn flags(table: &Table, i: usize) -> Vec<&'static str> {
    let Some(Some(p)) = table.slots.get(i) else {
        return Vec::new();
    };
    let can = |keeps: &Keeps| match keeps {
        Hidden => pair(&HIDDEN, &p.kind).is_some(),
        Lba => pair(&LBA, &p.kind).is_some() || HIDDEN_LBA.contains(&p.kind.as_str()),
        Type(_) => !table.is_dos() || table.part(i) != Part::Extended,
        _ => true,
    };
    all(table.scheme).iter().filter(|(_, keeps)| can(keeps)).map(|(name, _)| *name).collect()
}

fn has(table: &Table, i: usize, p: &Partition, flag: &str, keeps: Keeps) -> bool {
    match keeps {
        Any(bits, _) => p.attributes & bits != 0,
        Name => p.kind == linux(Scheme::Mac) && p.name == flag,
        Mark(which) => table.own.marks[which] == i,
        File => table.part(i) == Part::Logical && p.attributes & foreign::BOOT_FILE != 0,
        Nowhere => false,
        Type(kinds) => kinds.contains(&p.kind.as_str()),
        Bit(n) => p.attributes >> n & 1 == 1,
        Active => p.boot,
        Hidden => pair(&HIDDEN, &p.kind).is_some_and(|(_, hidden)| hidden == p.kind),
        Lba => {
            let own = pair(&LBA, &p.kind).is_some_and(|(_, lba)| lba == p.kind);
            own || matches!(p.kind.as_str(), "1c" | "1e")
        }
    }
}

/// The flags that a partition has.
pub fn flags_of(table: &Table, i: usize) -> Vec<&'static str> {
    let mut own = flags(table, i);
    own.retain(|name| is_set(table, i, name));
    own
}

pub fn is_set(table: &Table, i: usize, flag: &str) -> bool {
    let found = all(table.scheme).iter().find(|(name, _)| *name == flag);
    let p = table.slots.get(i).and_then(Option::as_ref);
    found.zip(p).is_some_and(|((_, keeps), p)| has(table, i, p, flag, *keeps))
}

/// Set or clear a flag of the partition in slot I. A message tells why that partition cannot
/// have it.
pub fn set(table: &mut Table, i: usize, flag: &str, on: bool) -> Result<(), &'static str> {
    let scheme = table.scheme;
    let Some((_, keeps)) = all(scheme).iter().find(|(name, _)| *name == flag) else {
        return Ok(());
    };
    // Some tables have one partition to boot from.
    match *keeps {
        Active if on && scheme == Scheme::Dos => table.slots.iter_mut().flatten().for_each(|p| p.boot = false),
        File if table.part(i) != Part::Logical => return Err("Only logical partitions can be a boot file."),
        File if on => table.slots.iter_mut().flatten().for_each(|p| p.attributes &= !foreign::BOOT_FILE),
        Mark(_) if table.part(i) != Part::Primary => return Err("Only primary partitions can be a root or swap partition."),
        Mark(which) if on => table.own.marks[which] = i,
        Mark(which) if table.own.marks[which] == i => table.own.marks[which] = NO_MARK,
        _ => {}
    }
    let is_set = is_set(table, i, flag);
    let Some(p) = table.slots.get_mut(i).and_then(Option::as_mut) else {
        return Ok(());
    };
    let either = |list, off: &str| {
        let (usual, other) = pair(list, off)?;
        Some(if on { other } else { usual })
    };
    let kind = match *keeps {
        Type(kinds) if on => Some(kinds[0]),
        Type(_) if is_set => Some(linux(scheme)),
        Type(_) | Mark(_) | Nowhere => None,
        Any(bits, own) => {
            p.attributes = p.attributes & !bits | if on { own } else { 0 };
            None
        }
        File => {
            p.attributes = usize::from(on) * foreign::BOOT_FILE;
            None
        }
        Name if on => {
            p.name = flag.into();
            Some(linux(scheme))
        }
        Name => {
            if is_set {
                p.name.clear();
            }
            None
        }
        Bit(n) => {
            p.attributes = p.attributes & !(1 << n) | usize::from(on) << n;
            None
        }
        Active => {
            p.boot = on;
            None
        }
        Hidden => either(&HIDDEN, &p.kind),
        Lba => either(&LBA, &p.kind),
    };
    if let Some(kind) = kind {
        p.kind = kind.into();
    }
    Ok(())
}

/// What a volume header has for a partition that there is not.
pub const NO_MARK: usize = 0xffff;

/// Whether a partition stands for the whole disk by custom, and so is none for the user.
pub fn is_whole(table: &Table, i: usize) -> bool {
    let p = table.slots.get(i).and_then(Option::as_ref);
    match table.scheme {
        Scheme::Sun | Scheme::Sgi => p.is_some_and(|p| p.kind != "0" && table.stands_for_all(i, p)),
        _ => false,
    }
}

/// Whether the partitions of such a table have names, and whether they have types that the user
/// chooses when making one.
pub fn has_names(scheme: Scheme) -> bool {
    matches!(scheme, Scheme::Gpt | Scheme::Mac | Scheme::Amiga | Scheme::Pc98)
}
pub fn has_parts(scheme: Scheme) -> bool {
    matches!(scheme, Scheme::Dos | Scheme::Sgi | Scheme::Atari)
}

/// The bytes that a name can have, but for a GPT.
pub fn room_for_name(scheme: Scheme) -> usize {
    match scheme {
        Scheme::Mac => 31,
        Scheme::Amiga => 30,
        Scheme::Pc98 => 16,
        _ => 8,
    }
}

/// The file systems that a new partition can be for, and its type in a DOS table and in a GPT
/// where that is not the one of Linux.
const SYSTEMS: [(&str, &str, &str); 39] = [
    ("affs0", "", ""),
    ("affs1", "", ""),
    ("affs2", "", ""),
    ("affs3", "", ""),
    ("affs4", "", ""),
    ("affs5", "", ""),
    ("affs6", "", ""),
    ("affs7", "", ""),
    ("amufs", "", ""),
    ("amufs0", "", ""),
    ("amufs1", "", ""),
    ("amufs2", "", ""),
    ("amufs3", "", ""),
    ("amufs4", "", ""),
    ("amufs5", "", ""),
    ("apfs1", "", ""),
    ("apfs2", "", ""),
    ("asfs", "", ""),
    ("breenfs", "", ""),
    ("btrfs", "", ""),
    ("ext2", "", ""),
    ("ext3", "", ""),
    ("ext4", "", ""),
    ("f2fs", "", ""),
    ("fat16", "e", DATA),
    ("fat32", "c", DATA),
    ("hfs", "af", APPLE),
    ("hfs+", "af", APPLE),
    ("hfsx", "", APPLE),
    ("hp-ufs", "", ""),
    ("jfs", "", ""),
    ("linux-swap(v0)", "82", SWAP),
    ("linux-swap(v1)", "82", SWAP),
    ("nilfs2", "", ""),
    ("ntfs", "7", DATA),
    ("reiserfs", "", ""),
    ("sun-ufs", "bf", ""),
    ("swsusp", "", ""),
    ("udf", "7", DATA),
];
const MORE_SYSTEMS: [(&str, &str); 5] = [
    ("linux-swap", "linux-swap(v1)"),
    ("linux-swap(new)", "linux-swap(v1)"),
    ("linux-swap(old)", "linux-swap(v0)"),
    ("xfs", "xfs"),
    ("zfs", "zfs"),
];

/// The names of file systems that `mkpart` takes.
pub fn systems() -> Vec<&'static str> {
    let own = SYSTEMS.iter().map(|(name, _, _)| *name);
    own.chain(MORE_SYSTEMS.iter().map(|(name, _)| *name)).collect()
}

/// The name of the file system that a word means.
pub fn system(word: &str) -> Option<&'static str> {
    let name = find(systems(), word)?;
    let other = MORE_SYSTEMS.iter().find(|(own, _)| *own == name);
    Some(other.map_or(name, |(_, real)| *real))
}

/// The type of a partition of this many sectors for this file system.
pub fn type_for(scheme: Scheme, system: Option<&str>, sectors: u64) -> String {
    let usual = linux(scheme);
    let Some(system) = system else {
        return usual.into();
    };
    let own = SYSTEMS.iter().find(|(name, _, _)| *name == system).map_or(("", ""), |own| (own.1, own.2));
    let swap = system.starts_with("linux-swap");
    let kind = match scheme {
        Scheme::Dos => own.0,
        Scheme::Gpt => own.1,
        Scheme::Sun if swap => "82",
        Scheme::Bsd if swap => "1",
        Scheme::Sgi if system == "xfs" => "a",
        Scheme::Mac if system == "hfsx" => "Apple_HFSX",
        Scheme::Mac if system.starts_with("hfs") => "Apple_HFS",
        Scheme::Amiga => return dos_type(system),
        Scheme::Atari => match system {
            // GEM has 16 bits for sectors.
            "fat16" if sectors >> 16 > 0 => "BGM",
            "fat16" => "GEM",
            "fat32" => "F32",
            "hfs" | "hfs+" | "hfsx" => "MAC",
            "ext2" | "hp-ufs" | "jfs" | "reiserfs" | "sun-ufs" | "xfs" => "LNX",
            _ => "",
        },
        Scheme::Pc98 => match system {
            "fat16" => "2011",
            "fat32" => "2061",
            "ntfs" => "2031",
            _ => "",
        },
        _ => "",
    };
    if kind.is_empty() { usual.into() } else { kind.into() }
}

/// The four bytes by which AmigaOS knows a file system, in hexadecimal.
fn dos_type(system: &str) -> String {
    let affs = system.strip_prefix("affs").and_then(|n| n.parse::<u8>().ok());
    let [a, b, c, d] = match system {
        "ext2" => *b"LNX\0",
        "fat16" => *b"FAT\0",
        "fat32" => *b"FAT\x01",
        "hfs" => *b"HFS\0",
        "hp-ufs" => *b"HUFS",
        "jfs" => *b"JFS\0",
        "linux-swap(v0)" | "linux-swap(v1)" => *b"SWP\0",
        "ntfs" => *b"NTFS",
        "reiserfs" => *b"RFS\0",
        "sun-ufs" => *b"SUFS",
        "xfs" => *b"XFS\0",
        _ => affs.map_or([0; 4], |n| [b'D', b'O', b'S', n]),
    };
    format!("{a:02x}{b:02x}{c:02x}{d:02x}")
}

/// The names of all flags.
pub fn names() -> Vec<&'static str> {
    let mut names: Vec<_> = Scheme::ALL.into_iter().rev().flat_map(all).map(|(name, _)| *name).collect();
    // Those of a GPT first, and each once.
    names.sort_by_key(|name| GPT.iter().position(|(own, _)| own == name).unwrap_or(GPT.len()));
    let mut seen = Vec::new();
    names.retain(|name| !seen.contains(name) && { seen.push(*name); true });
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOS: Scheme = Scheme::Dos;
    const GPT: Scheme = Scheme::Gpt;

    fn table(scheme: Scheme, kind: &str) -> Table {
        let mut table = Table::new(65536, scheme, 512).unwrap();
        table.slots[0] = Some(Partition {
            start: 100,
            size: 100,
            kind: kind.into(),
            boot: false,
            uuid: bu_uuid::Uuid([1; 16]),
            name: String::new(),
            attributes: 0,
            entry: None,
        });
        table
    }

    /// Turn a flag on, and say what the type is then, and after it is turned off.
    fn types(scheme: Scheme, kind: &str, flag: &str) -> [String; 2] {
        let mut table = table(scheme, kind);
        [true, false].map(|on| {
            set(&mut table, 0, flag, on).unwrap();
            assert_eq!(is_set(&table, 0, flag), on, "{kind} {flag} {on}");
            table.slots[0].as_ref().unwrap().kind.clone()
        })
    }

    #[test]
    fn the_flags_of_other_tables_are_types_names_and_marks() {
        assert_eq!(types(Scheme::Sun, "83", "root"), ["2", "83"]);
        assert_eq!(types(Scheme::Mac, "Apple_HFS", "boot"), ["Apple_Bootstrap", "Apple_UNIX_SVR2"]);
        assert_eq!(types(Scheme::Mac, "Apple_HFS", "root"), ["Apple_UNIX_SVR2"; 2]);
        for (scheme, flag) in [(Scheme::Sgi, "swap"), (Scheme::Amiga, "raid"), (Scheme::Atari, "boot"), (Scheme::Pc98, "hidden")] {
            types(scheme, linux(scheme), flag);
        }
        assert!(set(&mut table(Scheme::Sgi, "3"), 0, "boot", true).is_err());
    }

    #[test]
    fn a_flag_of_a_dos_partition_is_mostly_its_type() {
        assert_eq!(types(DOS, "83", "lvm"), ["8e", "83"]);
        assert_eq!(types(DOS, "b", "hidden"), ["1b", "b"]);
        assert_eq!(types(DOS, "b", "lba"), ["c", "b"]);
        assert_eq!(types(DOS, "83", "boot"), ["83", "83"]);
        let flags = flags(&table(DOS, "83"), 0);
        assert!(!flags.contains(&"hidden") && !flags.contains(&"lba") && flags.contains(&"boot"));
    }

    #[test]
    fn a_flag_of_a_gpt_partition_is_its_type_or_a_bit() {
        assert_eq!(types(GPT, LINUX[1], "esp"), [ESP, LINUX[1]]);
        let mut table = table(GPT, LINUX[1]);
        for flag in ["hidden", "legacy_boot", "no_automount", "swap"] {
            set(&mut table, 0, flag, true).unwrap();
        }
        let p = table.slots[0].as_ref().unwrap();
        assert_eq!((p.attributes, p.kind.as_str()), (1 << 63 | 5, SWAP));
        assert_eq!(flags_of(&table, 0), ["swap", "hidden", "legacy_boot", "no_automount"]);
    }
}
