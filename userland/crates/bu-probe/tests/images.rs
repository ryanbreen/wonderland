use bu_probe::{erase, identify, identify_as, probe, Signature};
use std::io::Cursor;

/// An image of 2 MiB with these bytes, and zeros everywhere else.
fn image(parts: &[(usize, &[u8])]) -> Vec<u8> {
    let mut b = vec![0; 2 << 20];
    for (at, bytes) in parts {
        b[*at..at + bytes.len()].copy_from_slice(bytes);
    }
    b
}
fn kinds(found: &[Signature]) -> Vec<&'static str> {
    found.iter().map(|s| s.kind).collect()
}
fn holds(b: &[u8]) -> Vec<&'static str> {
    kinds(&identify(&mut Cursor::new(b)).unwrap())
}
/// Each kind with a tag of it, and that a changed byte makes it no result.
fn check(kind: &str, b: &[u8], tag: (&str, &str), changed: usize) {
    let found = identify(&mut Cursor::new(b)).unwrap();
    assert_eq!(kinds(&found), [kind]);
    let value = found[0].tags.iter().find(|(name, _)| *name == tag.0);
    assert_eq!(value.map(|(_, v)| v.as_slice()), Some(tag.1.as_bytes()));
    let mut b = b.to_vec();
    b[changed] ^= 1;
    assert!(!holds(&b).contains(&kind), "{kind} is damaged");
    // wipefs still finds it.
    assert!(kinds(&probe(&mut Cursor::new(b)).unwrap()).contains(&kind));
}

const ID: [u8; 16] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
const UUID: &str = "01020304-0506-0708-090a-0b0c0d0e0f10";

fn lvm() -> Vec<u8> {
    image(&[
        (512, b"LABELONE\x01"),
        (528, &0x6433_1677u32.to_le_bytes()),
        (532, b"\x20\0\0\0LVM2 001"),
        (544, b"abcdefghijklmnopqrstuvwxyzABCDEF"),
    ])
}

// The checksums come from a program apart from this one, and util-linux's
// blkid accepts all of these images.
#[test]
fn members_of_groups_and_arrays() {
    let id = "abcdef-ghij-klmn-opqr-stuv-wxyz-ABCDEF";
    check("LVM2_member", &lvm(), ("UUID", id), 550);
    let md = image(&[
        (4096, b"\xfc\x4e\x2b\xa9\x01"),
        (4112, &ID),
        (4128, b"host:0"),
        (4240, b"\x08"),
        (4264, &ID),
        (4312, &0x6de8_2ee2u32.to_le_bytes()),
        (4316, b"\x02"),
        (4352, b"\0\0\x01\0"),
    ]);
    check("linux_raid_member", &md, ("LABEL", "host:0"), 4354);
}

#[test]
fn checked_file_systems() {
    let btrfs = image(&[
        (65536, &0xb47f_c5afu32.to_le_bytes()),
        (65568, &ID),
        (65584, b"\0\0\x01"),
        (65600, b"_BHRfS_M"),
        (65648, b"\0\0\x20"),
        (65680, b"\0\x10\0\0\0\x40"),
        (65803, &ID),
        (65835, b"label"),
    ]);
    check("btrfs", &btrfs, ("UUID_SUB", UUID), 65836);

    // The root directory is in clusters 2 and 4, and the label in the second.
    let mut exfat = image(&[
        (0, b"\xeb\x76\x90EXFAT   "),
        (72, b"\0\x10"),
        (80, b"\x18\0\0\0\x08\0\0\0\x20\0\0\0\xf4\x01\0\0\x02\0\0\0"),
        (100, b"\xcd\xab\x34\x12\0\x01\0\0\x09\0\x01"),
        (510, b"\x55\xaa"),
        (12296, b"\x04\0\0\0"),
        (12304, b"\xff\xff\xff\xff"),
        (17408, b"\x83\x02\xe9\0\x26\x26"),
        (5632, &0x899b_d0dcu32.to_le_bytes()),
    ]);
    for entry in 0..16 {
        exfat[16384 + 32 * entry] = 0x81;
    }
    check("exfat", &exfat, ("LABEL", "\u{e9}\u{2626}"), 72);
    // A directory that leads in a circle ends all the same.
    exfat[12304..12308].copy_from_slice(b"\x02\0\0\0");
    exfat[17408] = 0x81;
    exfat[17440..17920].fill(0x81);
    assert_eq!(holds(&exfat), ["exfat"]);
}

#[test]
fn a_container_hides_its_data_and_two_file_systems_hide_each_other() {
    let ext: (usize, &[u8]) = (1080, &[83, 239]);
    let mut b = lvm();
    b[1080..1082].copy_from_slice(ext.1);
    assert_eq!(holds(&b), ["LVM2_member"]);
    let verity: (usize, &[u8]) = (0, b"verity\0\0\x01");
    assert_eq!(holds(&image(&[verity, ext])), ["DM_verity_hash"]);
    let squash: (usize, &[u8]) = (0, b"hsqs");
    let two = image(&[squash, ext]);
    assert!(holds(&two).is_empty());
    assert_eq!(holds(&two[..1440 << 10]), ["ext2"]);
    let found = identify_as(&mut Cursor::new(two), |s| s.kind == "ext2").unwrap();
    assert_eq!(kinds(&found), ["ext2"]);
}

#[test]
fn both_partition_table_headers_and_protective_record() {
    let mut parts: Vec<(usize, Vec<u8>)> = vec![(450, vec![0xee]), (510, vec![85, 170])];
    let last = 4095u64;
    for (me, other, table, sum) in [
        (1, last, 2, 0xbdae_2534u32),
        (last, 1, last - 1, 0x354d_69bb),
    ] {
        let mut h = b"EFI PART\0\0\x01\0\x5c\0\0\0".to_vec();
        h.extend(u64::from(sum).to_le_bytes());
        for sector in [me, other, 34, last - 34] {
            h.extend(sector.to_le_bytes());
        }
        h.extend(ID);
        h.extend(table.to_le_bytes());
        for word in [1, 128, 0x0e8b_8c08u32] {
            h.extend(word.to_le_bytes());
        }
        parts.push((me as usize * 512, h));
        let mut entry = vec![0; 128];
        (entry[0], entry[16], entry[32], entry[40]) = (1, 2, 100, 200);
        parts.push((table as usize * 512, entry));
    }
    let parts: Vec<_> = parts.iter().map(|(at, b)| (*at, b.as_slice())).collect();
    let b = image(&parts);
    assert_eq!(holds(&b), ["gpt"]);
    // One header is enough. With neither, the protective record is left.
    let mut one = b.clone();
    one[600] ^= 1;
    assert_eq!(holds(&one), ["gpt"]);
    one[last as usize * 512 - 512] ^= 1;
    assert_eq!(holds(&one), ["PMBR"]);
    // wipefs still finds both, and a header by itself.
    for (b, expected) in [
        (one.clone(), &["gpt", "gpt", "PMBR"][..]),
        (image(&[(512, b"EFI PART")]), &["gpt"]),
    ] {
        let mut f = Cursor::new(b);
        let found = probe(&mut f).unwrap();
        assert_eq!(kinds(&found), expected);
        for sig in found {
            erase(&mut f, &sig).unwrap();
        }
        assert!(!f.get_ref().windows(8).any(|w| w == b"EFI PART"));
    }
    // Another table's record rules the GPT out.
    let mut other = b.clone();
    other[450] = 0x83;
    assert_eq!(holds(&other), ["dos"]);

    let mut f = Cursor::new(b);
    let found = probe(&mut f).unwrap();
    assert_eq!(kinds(&found), ["gpt", "gpt", "PMBR"]);
    assert!(found[0].uuid.starts_with("04030201-0605"));
    for sig in found {
        erase(&mut f, &sig).unwrap();
    }
    assert!(probe(&mut f).unwrap().is_empty());
    assert_eq!(f.get_ref()[450], 0xee);
}

#[test]
fn ext_label_is_bytes_and_false_boot_marker_is_not_fat() {
    let mut b = vec![0; 2048];
    b[1080..1082].copy_from_slice(&[83, 239]);
    b[1144] = 255;
    b[54..62].copy_from_slice(b"FAT16   ");
    let found = probe(&mut Cursor::new(b)).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].label, [255]);
}

/// What a deleted partition had is found again by the size that its file system tells.
#[test]
fn file_systems_tell_how_many_bytes_they_have() {
    const SIZE: u64 = 300 << 20;
    let bytes = |parts: &[(usize, &[u8])]| {
        let found = probe(&mut Cursor::new(image(parts))).unwrap();
        (found[0].kind, found[0].bytes())
    };
    let xfs = bytes(&[
        (0, b"XFSB\0\0\x10\0"),
        (8, &(SIZE / 4096).to_be_bytes()),
        (32, &[1; 16]),
        (84, &19200_u32.to_be_bytes()),
        (88, &4_u32.to_be_bytes()),
        (96, &2560_u32.to_be_bytes()),
        (100, &[0xb4, 0xa4, 2, 0, 1, 0, 0, 16]),
        (120, &[12, 9, 8, 4, 16]),
    ]);
    assert_eq!(xfs, ("xfs", Some(SIZE)));
    let f2fs = bytes(&[
        (1024, &[0x10, 0x20, 0xf5, 0xf2, 1, 0, 16, 0, 9, 0, 0, 0, 3, 0, 0, 0, 12, 0, 0, 0, 9]),
        (1060, &(SIZE / 4096).to_le_bytes()),
    ]);
    assert_eq!(f2fs, ("f2fs", Some(SIZE)));
    // The last sector of its partition is not among those that it counts.
    let ntfs = bytes(&[
        (0, b"\xeb\x52\x90NTFS    \0\x02\x08"),
        (40, &(SIZE / 512 - 1).to_le_bytes()),
        (48, &4_u64.to_le_bytes()),
        (64, &[0xf6]),
        (510, &[85, 170]),
        (16384, b"FILE"),
        (19456, b"FILE"),
    ]);
    assert_eq!(ntfs, ("ntfs", Some(SIZE)));
    // 17 TiB, in blocks of 4096 bytes.
    let ext = bytes(&[
        (1028, &(1_u32 << 28).to_le_bytes()),
        (1048, &[2]),
        (1080, &[83, 239]),
        (1100, &[1]),
        (1120, &[0xc2, 2]),
        (1360, &[1]),
    ]);
    assert_eq!(ext, ("ext4", Some(17 << 40)));
}
