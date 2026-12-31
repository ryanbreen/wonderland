use super::*;
use bu_part::{random, Partition, Scheme};
use std::io::{Seek, SeekFrom, Write};

const ESP: &str = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B";
const DATA: &str = "0FC63DAF-8483-4772-8E79-3D69D8477DE4";
const SECTORS: usize = 16384;

fn kind(name: &str) -> &'static str {
    types::GPT.iter().find(|(_, own)| *own == name).unwrap().0
}

/// An image with partitions of 1 MiB with these types, and what each begins with.
fn image(name: &str, parts: &[(&str, &[u8], usize)]) -> File {
    let path = std::env::temp_dir().join(format!("bu-image-{name}-{}", std::process::id()));
    let mut open = fs::OpenOptions::new();
    let open = open.read(true).write(true).create(true).truncate(true);
    let mut file = open.open(&path).unwrap();
    fs::remove_file(&path).unwrap();
    file.set_len(SECTORS as u64 * 512).unwrap();
    let mut table = Table::new(SECTORS, Scheme::Gpt, 512).unwrap();
    for (slot, (kind, text, attributes)) in parts.iter().enumerate() {
        let start = 2048 * (slot + 1);
        table.slots[slot] = Some(Partition {
            start,
            size: 2048,
            kind: (*kind).into(),
            boot: false,
            uuid: random().unwrap(),
            name: String::new(),
            attributes: *attributes,
            entry: None,
        });
        file.seek(SeekFrom::Start(start as u64 * 512)).unwrap();
        file.write_all(text).unwrap();
    }
    table.save(&mut file).unwrap();
    file
}

#[test]
fn the_root_is_found_by_its_type_or_as_the_only_plain_partition() {
    let own = kind(match std::env::consts::ARCH {
        "aarch64" => "Linux root (ARM-64)",
        _ => "Linux root (x86-64)",
    });
    let mut rom = b"-rom1fs-\0\0\x02\0\0\0\0\0name\0\0\0\0".to_vec();
    // The words of the start add up to nothing.
    let words = rom
        .chunks_exact(4)
        .map(|word| u32::from_be_bytes(word.try_into().unwrap()));
    let sum = words.fold(0u32, u32::wrapping_add);
    rom[12..16].copy_from_slice(&sum.wrapping_neg().to_be_bytes());
    let find = |parts: &[(&str, &[u8], usize)]| root(&mut image("root", parts));
    let at = |slot: u64| {
        Ok(Part {
            start: slot << 20,
            size: 1 << 20,
            kind: "romfs",
        })
    };
    assert_eq!(
        find(&[
            (ESP, &rom, 0),
            (DATA, &rom, 0),
            (own, &rom, 0),
            (own, &rom, 0)
        ]),
        at(3)
    );
    // Only a partition for Linux in general can be the root without saying so.
    let boot = kind("Linux extended boot");
    assert_eq!(
        find(&[
            (ESP, &rom, 0),
            (boot, &rom, 0),
            (DATA, b"", 0),
            (DATA, &rom, 0)
        ]),
        at(4)
    );
    // Nobody is to use the first one by itself.
    assert_eq!(find(&[(own, &rom, 1 << 63), (own, &rom, 0)]), at(2));
    for (parts, why) in [
        (&[(DATA, &rom[..], 0), (DATA, &rom, 0)][..], "several"),
        (
            &[(DATA, &rom, 0), (DATA, b"LUKS\xba\xbe\0\x01", 0)],
            "several",
        ),
        (&[(ESP, &rom, 0), (boot, &rom, 0)], "no root of a system"),
        (&[(own, b"", 0), (DATA, &rom, 0)], "its root partition"),
        (
            &[(own, b"LUKS\xba\xbe\0\x01", 0), (DATA, &rom, 0)],
            "crypto_LUKS",
        ),
        (&[(DATA, b"", 0)], "no root of a system"),
    ] {
        let wrong = find(parts).unwrap_err();
        assert!(wrong.contains(why), "{wrong}");
    }
    let mut file = image("whole", &[]);
    file.rewind().unwrap();
    file.write_all(&vec![0; SECTORS * 512]).unwrap();
    assert!(root(&mut file).unwrap_err().contains("no root of a system"));
    file.rewind().unwrap();
    file.write_all(&rom).unwrap();
    assert_eq!(root(&mut file).unwrap().start, 0);
}

/// macOS and FreeBSD, which have no loop devices, let the two kinds of lock exclude each other.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
#[test]
fn an_image_that_somebody_has_is_refused() {
    let path = std::env::temp_dir().join(format!("bu-image-lock-{}", std::process::id()));
    fs::write(&path, b"image").unwrap();
    let open = |write| super::open(&path, write).unwrap();
    let (one, two) = (open(false), open(false));
    lock(&one, false).unwrap();
    lock(&two, false).unwrap();
    assert!(is_busy(&lock(&open(true), true).unwrap_err()));
    drop((one, two));
    let one = open(true);
    lock(&one, true).unwrap();
    assert!(is_busy(&lock(&open(false), false).unwrap_err()));
    drop(one);
    lock(&open(true), true).unwrap();
    fs::remove_file(&path).unwrap();
    for (path, why) in [("/", "--root"), ("/dev/null", "not a file")] {
        let wrong = super::open(Path::new(path), false).unwrap_err();
        assert!(wrong.to_string().contains(why), "{wrong}");
    }
}

#[test]
fn a_journal_that_is_to_be_replayed_is_seen() {
    let file = image("unclean", &[]);
    let part = Part {
        start: 4096,
        size: 1 << 20,
        kind: "ext4",
    };
    file.set_len(part.start + part.size).unwrap();
    // dumpe2fs(8) names the bits of this word: filetype, needs_recovery, and extent.
    for (word, expected) in [(0x42_u32, false), (0x46, true)] {
        let place = part.start + 1024 + 96;
        file.write_all_at(&word.to_le_bytes(), place).unwrap();
        assert_eq!(is_unclean(&file, &part).unwrap(), expected);
    }
}
