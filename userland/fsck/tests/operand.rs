use std::{
    fs,
    os::unix::fs::{FileExt, PermissionsExt},
    process::Command,
};

// A checker of another type could write over what is there.
#[test]
fn only_a_volume_that_nothing_is_known_of_goes_to_the_checker_of_ext2() {
    let root = std::env::temp_dir().join(format!("fsck-untold-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let write = |name: &str, at: usize, bytes: &[u8]| {
        let mut image = vec![0u8; 1 << 20];
        image[at..at + bytes.len()].copy_from_slice(bytes);
        fs::write(root.join(name), image).unwrap();
    };
    write("zeros", 0, b"");
    write("nilfs2", 1030, b"44");
    // One partition, of Linux, from sector 1.
    write("disk", 450, b"\x83\0\0\0\x01\0\0\0\x08\0\0\0");
    let mut disk = fs::read(root.join("disk")).unwrap();
    disk[510..512].copy_from_slice(b"\x55\xaa");
    fs::write(root.join("disk"), disk).unwrap();
    let run = |options: &[&str], name: &str| {
        let run = Command::new(env!("CARGO_BIN_EXE_fsck"))
            .args(options)
            .arg(root.join(name))
            .env("PATH", "")
            .output()
            .unwrap();
        let text = [run.stdout, run.stderr].concat();
        (String::from_utf8(text).unwrap(), run.status.code())
    };
    for name in ["zeros", "missing", ""] {
        let (text, status) = run(&["-NT"], name);
        assert!(text.contains("fsck.ext2") && status == Some(0), "{name}: {text}");
    }
    for (options, name, says) in [
        (&["-NT"][..], "nilfs2", "no filesystem found, but a signature of nilfs2"),
        (&["-NT"], "disk", "no filesystem found, but a partition table"),
        (&["-NT", "-t", "xfs"], "zeros", "fsck.xfs not found"),
        (&["-NT", "-t", "xfs"], "missing", "fsck.xfs not found"),
    ] {
        let (text, status) = run(options, name);
        assert!(text.contains(says) && status == Some(8), "{name}: {text}");
    }
    fs::remove_dir_all(&root).unwrap();
}

// Behind each signature is a copy of the superblock of an older ext4, which the checker of ext2
// would put back. The rest of each header is zeros, as nothing sound has it.
#[test]
fn a_signature_alone_keeps_the_checker_of_ext2_away() {
    const MIB: u64 = 1 << 20;
    const SIZE: u64 = 80 * MIB;
    let root = std::env::temp_dir().join(format!("fsck-signature-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    for kind in ["ext2", "jfs", "xfs"] {
        let checker = root.join(format!("fsck.{kind}"));
        fs::write(&checker, "#!/bin/sh\n: >\"$0.ran\"\n").unwrap();
        fs::set_permissions(&checker, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let image = root.join("image");
    // The status, what is said, and the checkers that ran.
    let check = |parts: &[(u64, &[u8])]| {
        let file = fs::File::create(&image).unwrap();
        file.set_len(SIZE).unwrap();
        file.write_all_at(b"\x53\xef", 8193 * 1024 + 56).unwrap();
        for (at, bytes) in parts {
            file.write_all_at(bytes, *at).unwrap();
        }
        let run = Command::new(env!("CARGO_BIN_EXE_fsck"))
            .args(["-T", "-y"])
            .arg(&image)
            .env("PATH", &root)
            .output()
            .unwrap();
        let ran: Vec<_> = ["ext2", "jfs", "xfs"]
            .into_iter()
            .filter(|kind| fs::remove_file(root.join(format!("fsck.{kind}.ran"))).is_ok())
            .collect();
        let text = String::from_utf8([run.stdout, run.stderr].concat()).unwrap();
        (run.status.code(), text, ran)
    };

    // XFS of version 5, sound but for its checksum.
    let mut xfs = [0; 512];
    xfs[..8].copy_from_slice(b"XFSB\0\0\x10\0");
    xfs[88..92].copy_from_slice(&4u32.to_be_bytes());
    xfs[100..104].copy_from_slice(&[0xb4, 0xb5, 2, 0]);
    // These have to say more than their names.
    let (mut log, mut ocfs2, mut gfs2) = ([0; 304], [0; 256], [0; 64]);
    log[..12].copy_from_slice(b"\xfe\xed\xba\xbe\0\0\0\x01\0\0\0\x02");
    log[303] = 1;
    ocfs2[..6].copy_from_slice(b"OCFSV2");
    ocfs2[248] = 10;
    gfs2[..8].copy_from_slice(b"\x01\x16\x19\x70\0\0\0\x01");
    gfs2[24..40].copy_from_slice(b"\0\0\x07\x0a\0\0\x07\x6c\0\0\0\0\0\0\x10\0");
    let last = SIZE - 64 * 1024;
    let signs: &[(&str, u64, &[u8])] = &[
        ("xfs", 0, &xfs),
        ("xfs", 0, b"XFSB"),
        ("crypto_LUKS", 0, b"LUKS\xba\xbe"),
        ("crypto_LUKS", 16 << 10, b"SKUL\xba\xbe"),
        ("crypto_LUKS", 4 * MIB, b"SKUL\xba\xbe"),
        ("linux_raid_member", 0, b"\xfc\x4e\x2b\xa9"),
        ("linux_raid_member", 4096, b"\xfc\x4e\x2b\xa9"),
        ("linux_raid_member", SIZE - 8192, b"\xfc\x4e\x2b\xa9"),
        ("linux_raid_member", last, b"\xfc\x4e\x2b\xa9\0\0\0\x01"),
        ("linux_raid_member", last, b"\xa9\x2b\x4e\xfc\0\0\0\x01"),
        ("LVM2_member", 512, b"LABELONE"),
        ("LVM2_member", 536, b"LVM2 001"),
        ("DM_verity_hash", 0, b"verity\0\0"),
        ("vfat", 54, b"FAT12   "),
        ("vfat", 54, b"FAT16   "),
        ("vfat", 82, b"FAT32   "),
        ("swap", 4086, b"SWAPSPACE2"),
        ("swap", 65526, b"SWAPSPACE2"),
        ("swap", 4086, b"SWAP-SPACE"),
        ("jbd", 1080, b"\x53\xef\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x08"),
        ("iso9660", 32769, b"CD001"),
        ("iso9660", 37633, b"CD001"),
        ("iso9660", 32777, b"CDROM"),
        ("ntfs", 3, b"NTFS    "),
        ("minix", 1040, b"\x8f\x13"),
        ("minix", 1040, b"\x13\x8f"),
        ("squashfs3", 0, b"hsqs"),
        ("squashfs", 0, b"hsqs\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x04"),
        ("squashfs3", 0, b"sqsh"),
        ("btrfs", 0x1_0040, b"_BHRfS_M"),
        ("btrfs", 64 * MIB + 0x40, b"_BHRfS_M"),
        ("exfat", 3, b"EXFAT   "),
        ("f2fs", 1024, b"\x10\x20\xf5\xf2\0\0\0\0\0\0\0\0\0\0\0\0\xff"),
        ("erofs", 1024, b"\xe2\xe1\xf5\xe0"),
        ("breenfs", 65536, b"BREENFSS"),
        ("breenfs", SIZE - 4096, b"BREENFSS"),
        ("hfsplus", 1024, b"H+"),
        ("hfsplus", 1024, b"HX"),
        ("hfs", 1024, b"BD"),
        ("apfs", 32, b"NXSB"),
        ("jfs", 0x8000, b"JFS1"),
        ("reiserfs", 0x10034, b"ReIsEr"),
        ("nilfs2", 1030, b"44"),
        ("bcache", 0x1018, b"\xc6\x85\x73\xf6\x4e\x1a\x45\xca\x82\x65\xf5\x7f\x48\xba\x6d\x81"),
        ("bcachefs", 0x1018, b"\xc6\x85\x73\xf6\x66\xce\x90\xa9\xd9\x6a\x60\xcf\x80\x3d\xf7\xef"),
        ("BitLocker", 3, b"-FVE-FS-"),
        ("ReFS", 0, b"\0\0\0ReFS\0"),
        ("ddf_raid_member", SIZE - 512, b"\xde\x11\xde\x11"),
        ("udf", 0x8801, b"NSR03"),
        ("zfs_member", 0x20c00, b"\x0c\xb1\xba\0\0\0\0\0"),
        ("ufs", 9564, b"\x54\x19\x01\0"),
        ("ufs", 66908, b"\x19\x01\x54\x19"),
        ("cramfs", 16, b"Compressed ROMFS"),
        ("romfs", 0, b"-rom1fs-"),
        ("jffs2", 0, b"\x85\x19"),
        ("ubi", 0, b"UBI#"),
        ("ubifs", 0, b"\x31\x18\x10\x06"),
        ("bfs", 0, b"\xce\xfa\xad\x1b\0\x0e\0\0\0\0\x10"),
        ("drbd", SIZE - 4036, b"\x83\x74\x02\x6d"),
        ("vdo", 0, b"dmvdo001"),
        ("xfs_external_log", 0, &log),
        ("ocfs2", 2048, &ocfs2),
        ("gfs2", 65536, &gfs2),
    ];
    let mut wrong = Vec::new();
    for &(kind, at, bytes) in signs {
        let (status, text, ran) = check(&[(at, bytes)]);
        // Some are a type without a checker already.
        let says = [format!("but a signature of {kind};"), format!("fsck.{kind} not found;")];
        let said = says.iter().any(|says| text.contains(says));
        if status != Some(8) || !ran.is_empty() || !said {
            wrong.push((kind, at, text, ran));
        }
    }
    // A table wins over what an older use of the whole disk left.
    let table: [(u64, &[u8]); 2] = [(450, b"\x83\0\0\0\x01\0\0\0\x08"), (510, b"\x55\xaa")];
    let tables: [&[(u64, &[u8])]; 7] = [
        &[table[0], table[1], (0x8000, b"JFS1")],
        &[table[0], table[1], (0, b"XFSB")],
        &[(512, b"EFI PART"), (0x8000, b"JFS1")],
        &[(SIZE - 512, b"EFI PART")],
        &[(0, b"\x0b\xe5\xa9\x41")],
        &[(508, b"\xda\xbe")],
        &[(0, b"ER\x02\0"), (0x8000, b"JFS1")],
    ];
    for parts in tables {
        let (status, text, ran) = check(parts);
        if status != Some(8) || !ran.is_empty() || !text.contains("but a partition table") {
            wrong.push(("table", parts[0].0, text, ran));
        }
    }
    // Nothing at all, and ext4 with a wrong checksum.
    let damaged = [(1080, &b"\x53\xef"[..]), (1024 + 101, b"\x04")];
    let known = [check(&[]).2, check(&damaged).2];
    fs::remove_dir_all(&root).unwrap();
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert_eq!(known, [["ext2"], ["ext2"]]);
    let untried = |kind: &&str| !kind.starts_with("ext") && !signs.iter().any(|s| s.0 == *kind);
    assert_eq!(bu_probe::KINDS.into_iter().find(|kind| untried(&kind)), None);
}

// FSTAB_FILE steers only the -A table walk. An explicit image operand takes
// its type from -t or from the probe, so an inherited environment variable
// cannot choose the checker that repairs it.
#[test]
fn fstab_file_does_not_choose_an_operand_checker() {
    let root = std::env::temp_dir().join(format!("fsck-operand-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::write(root.join("disk"), vec![0u8; 65536]).unwrap();
    fs::write(root.join("table"), "disk /some minix defaults 0 2\n").unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_fsck"))
        .args(["-TN", "disk"])
        .env("FSTAB_FILE", "table")
        .current_dir(&root)
        .output()
        .unwrap();
    fs::remove_dir_all(&root).unwrap();
    // The probe finds no filesystem in zeros, so fsck proposes no checker.
    assert_eq!(String::from_utf8_lossy(&run.stdout), "");
    assert_eq!(run.status.code(), Some(8));
}
