use std::{
    fs::{self, File},
    io::Write,
    os::unix::ffi::OsStrExt,
    process::{Command, Stdio},
};

#[test]
fn edits_need_uppercase_write_and_confirmation() {
    let root = std::env::temp_dir().join(format!("cfdisk-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    // APFS rejects filenames containing a non-UTF-8 byte before cfdisk starts.
    let name: &[u8] = if cfg!(target_os = "macos") {
        b"disk"
    } else {
        b"disk\xff"
    };
    let image = root.join(std::ffi::OsStr::from_bytes(name));
    File::create(&image).unwrap().set_len(4096).unwrap();
    let drive = |args: &[&str], keys: &[u8]| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_cfdisk"))
            .args(args)
            .arg(&image)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(keys).unwrap();
        child.wait_with_output().unwrap()
    };
    assert!(drive(&["-z"], b"d\nn1K\nwyes\nWno\nq").status.success());
    assert_eq!(fs::read(&image).unwrap(), [0; 4096]);
    assert!(drive(&["-z"], b"d\nn1K\nbt82\nWyes\nq").status.success());
    let before = fs::read(&image).unwrap();
    let table = bu_part::Table::load(&mut File::open(&image).unwrap())
        .unwrap()
        .unwrap();
    let part = table.slots[0].as_ref().unwrap();
    assert_eq!(
        (part.start, part.size, part.boot, part.kind.as_str()),
        (1, 2, true, "82")
    );
    assert!(!drive(&["-r"], b"dWyes\nq").status.success());
    assert_eq!(fs::read(&image).unwrap(), before);
    fs::remove_file(image).unwrap();
    fs::remove_dir(root).unwrap();
}

/// The disk of an SGI or Sun computer is not one without a table.
#[test]
fn another_label_is_named_and_stays() {
    let image = std::env::temp_dir().join(format!("cfdisk-other-{}", std::process::id()));
    let run = |args: &[&str]| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_cfdisk"))
            .args(args)
            .arg(&image)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // The program may have ended before it reads.
        let _ = child.stdin.take().unwrap().write_all(b"d\nWyes\nq");
        child.wait_with_output().unwrap()
    };
    let labels: [(usize, &[u8], &str); 2] = [
        (0, &[0x0b, 0xe5, 0xa9, 0x41], "an SGI"),
        (508, &[0xda, 0xbe], "a Sun"),
    ];
    for (at, number, name) in labels {
        let mut disk = vec![0; 128 * 512];
        disk[at..at + number.len()].copy_from_slice(number);
        fs::write(&image, &disk).unwrap();
        let done = run(&[]);
        let said = String::from_utf8_lossy(&done.stderr).into_owned();
        assert!(
            said.contains(&format!("the disk has {name} disk label")),
            "{said}"
        );
        assert!(!done.status.success());
        assert_eq!(fs::read(&image).unwrap(), disk);
        assert!(run(&["-z"]).status.success());
        assert_ne!(fs::read(&image).unwrap(), disk);
    }
    fs::remove_file(&image).unwrap();
}

/// A logical partition is deleted, and a new one made in its place.
#[test]
fn logical_partitions_are_deleted_and_made() {
    let image = std::env::temp_dir().join(format!("cfdisk-logical-{}", std::process::id()));
    let mut disk = vec![0; 128 * 512];
    let mut entry = |sector: usize, slot: usize, kind, start: u32, size: u32| {
        let at = sector * 512 + 446 + slot * 16;
        disk[at + 4] = kind;
        disk[at + 8..at + 12].copy_from_slice(&start.to_le_bytes());
        disk[at + 12..at + 16].copy_from_slice(&size.to_le_bytes());
        disk[sector * 512 + 510..sector * 512 + 512].copy_from_slice(&[0x55, 0xaa]);
    };
    entry(0, 0, 0x83, 1, 20);
    entry(0, 1, 5, 24, 104);
    entry(24, 0, 0x83, 1, 30);
    fs::write(&image, &disk).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_cfdisk"))
        .arg(&image)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut keys = child.stdin.take().unwrap();
    // Down past the first partition, a free area, and the extended partition.
    keys.write_all(b"\x1b[B\x1b[B\x1b[Bdn10K\nt82\nWyes\nq")
        .unwrap();
    drop(keys);
    let done = child.wait_with_output().unwrap();
    let after = fs::read(&image).unwrap();
    fs::remove_file(&image).unwrap();
    let entry = &mut disk[24 * 512 + 446..][..16];
    entry[4] = 0x82;
    entry[12] = 20;
    let numbers = |b: &[u8]| [b[4..5].to_vec(), b[8..16].to_vec()];
    for at in [446, 462, 24 * 512 + 446, 24 * 512 + 462] {
        let (new, old) = (&after[at..], &disk[at..]);
        assert_eq!(numbers(new), numbers(old), "{done:?}");
    }
}
