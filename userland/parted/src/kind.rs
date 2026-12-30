//! The types of partitions, the flags that stand for them, and the file systems.
use crate::words::find;
use bu_part::{Partition, Table};

/// How a table keeps a flag of a partition.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Keeps {
    /// The partition is of the first of these types.
    Type(&'static [&'static str]),
    /// A bit of the attributes of a GPT entry.
    Bit(u32),
    /// The mark of the partition to boot from in a DOS table.
    Active,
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

fn all(gpt: bool) -> &'static [(&'static str, Keeps)] {
    match gpt {
        true => &GPT,
        false => &DOS,
    }
}

fn pair(list: &'static [(&str, &str)], kind: &str) -> Option<(&'static str, &'static str)> {
    list.iter().find(|(a, b)| *a == kind || *b == kind).copied()
}

/// The names of the flags that this partition can have.
pub fn flags(gpt: bool, p: &Partition) -> impl Iterator<Item = &'static str> + '_ {
    let can = move |keeps: &Keeps| match keeps {
        Active => true,
        Hidden => pair(&HIDDEN, &p.kind).is_some(),
        Lba => pair(&LBA, &p.kind).is_some() || HIDDEN_LBA.contains(&p.kind.as_str()),
        _ => gpt || !p.extended(),
    };
    all(gpt).iter().filter(move |(_, keeps)| can(keeps)).map(|(name, _)| *name)
}

fn has(p: &Partition, keeps: Keeps) -> bool {
    match keeps {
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
pub fn flags_of(gpt: bool, p: &Partition) -> Vec<&'static str> {
    let own = flags(gpt, p).filter(|name| is_set(gpt, p, name));
    own.collect()
}

pub fn is_set(gpt: bool, p: &Partition, flag: &str) -> bool {
    let found = all(gpt).iter().find(|(name, _)| *name == flag);
    found.is_some_and(|(_, keeps)| has(p, *keeps))
}

/// Set or clear a flag of the partition in slot I.
pub fn set(table: &mut Table, i: usize, flag: &str, on: bool) {
    let gpt = table.gpt;
    let Some((_, keeps)) = all(gpt).iter().find(|(name, _)| *name == flag) else {
        return;
    };
    // A DOS table has one partition to boot from.
    if *keeps == Active && on {
        table.slots.iter_mut().flatten().for_each(|p| p.boot = false);
    }
    let Some(p) = table.slots.get_mut(i).and_then(Option::as_mut) else {
        return;
    };
    let either = |list, off: &str| {
        let (usual, other) = pair(list, off)?;
        Some(if on { other } else { usual })
    };
    let kind = match *keeps {
        Type(kinds) if on => Some(kinds[0]),
        Type(_) if has(p, *keeps) => Some(LINUX[usize::from(gpt)]),
        Type(_) => None,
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

/// The type of a partition for this file system.
pub fn type_for(gpt: bool, system: Option<&str>) -> String {
    let own = SYSTEMS.iter().find(|(name, _, _)| Some(*name) == system);
    let kind = own.map(|(_, dos, guid)| if gpt { *guid } else { *dos });
    let kind = kind.filter(|kind| !kind.is_empty());
    kind.unwrap_or(LINUX[usize::from(gpt)]).into()
}

/// The names of all flags.
pub fn names() -> impl Iterator<Item = &'static str> {
    let more = DOS.iter().filter(|(name, _)| !GPT.iter().any(|(own, _)| own == name));
    GPT.iter().chain(more).map(|(name, _)| *name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(gpt: bool, kind: &str) -> Table {
        let mut table = Table::new(4096, gpt, 512).unwrap();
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
    fn types(gpt: bool, kind: &str, flag: &str) -> [String; 2] {
        let mut table = table(gpt, kind);
        [true, false].map(|on| {
            set(&mut table, 0, flag, on);
            let p = table.slots[0].as_ref().unwrap();
            assert_eq!(is_set(gpt, p, flag), on, "{kind} {flag} {on}");
            p.kind.clone()
        })
    }

    #[test]
    fn a_flag_of_a_dos_partition_is_mostly_its_type() {
        assert_eq!(types(false, "83", "lvm"), ["8e", "83"]);
        assert_eq!(types(false, "b", "hidden"), ["1b", "b"]);
        assert_eq!(types(false, "b", "lba"), ["c", "b"]);
        assert_eq!(types(false, "83", "boot"), ["83", "83"]);
        let table = table(false, "83");
        let flags: Vec<_> = flags(false, table.slots[0].as_ref().unwrap()).collect();
        assert!(!flags.contains(&"hidden") && !flags.contains(&"lba") && flags.contains(&"boot"));
    }

    #[test]
    fn a_flag_of_a_gpt_partition_is_its_type_or_a_bit() {
        assert_eq!(types(true, LINUX[1], "esp"), [ESP, LINUX[1]]);
        let mut table = table(true, LINUX[1]);
        for flag in ["hidden", "legacy_boot", "no_automount", "swap"] {
            set(&mut table, 0, flag, true);
        }
        let p = table.slots[0].as_ref().unwrap();
        assert_eq!((p.attributes, p.kind.as_str()), (1 << 63 | 5, SWAP));
        assert_eq!(flags_of(true, p), ["swap", "hidden", "legacy_boot", "no_automount"]);
    }
}
