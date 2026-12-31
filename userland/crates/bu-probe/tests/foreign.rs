//! File systems of other systems, of flash memory, and of clusters. The sums
//! come from a program apart from this one.
use bu_probe::{identify, probe, Signature};
use std::io::Cursor;

const ID: [u8; 16] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
const UUID: &str = "01020304-0506-0708-090a-0b0c0d0e0f10";
const HFS_UUID: &str = "6095e009-5132-3fc5-87c2-d5a01745283e";

type Parts = Vec<(usize, Vec<u8>)>;

/// An image of 2 MiB with these bytes, and zeros everywhere else.
fn image(parts: &[(usize, &[u8])]) -> Vec<u8> {
    let mut b = vec![0; 2 << 20];
    for (at, bytes) in parts {
        b[*at..at + bytes.len()].copy_from_slice(bytes);
    }
    b
}
fn owned(parts: &Parts) -> Vec<u8> {
    let parts: Vec<_> = parts.iter().map(|(at, b)| (*at, b.as_slice())).collect();
    image(&parts)
}
fn only(b: &[u8]) -> Signature {
    let mut found = identify(&mut Cursor::new(b)).unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    found.remove(0)
}
/// The kind of an image, and some of its tags.
fn check(kind: &str, b: &[u8], tags: &[(&str, &str)]) {
    let found = only(b);
    assert_eq!(found.kind, kind);
    for (name, wanted) in tags {
        let value = found.tags.iter().find(|(tag, _)| tag == name);
        let value = value.map(|(_, v)| String::from_utf8_lossy(v).into_owned());
        assert_eq!(value.as_deref(), Some(*wanted), "{kind} {name}");
    }
}
/// The same for one with a sum, which a changed byte makes wrong.
fn summed(kind: &str, b: &[u8], tags: &[(&str, &str)], changed: usize) {
    check(kind, b, tags);
    let mut b = b.to_vec();
    b[changed] ^= 1;
    assert!(identify(&mut Cursor::new(&b)).unwrap().is_empty());
    // wipefs still finds it.
    let found = probe(&mut Cursor::new(b)).unwrap();
    assert!(found.iter().any(|s| s.kind == kind));
}

#[test]
fn those_with_a_sum() {
    let apfs = image(&[
        (0, &0xa8b1_daf3_6cd6_9c9fu64.to_le_bytes()),
        (8, b"\x01"),
        (24, b"\x01\0\0\x80\0\0\0\0NXSB\0\x10"),
        (72, &ID),
    ]);
    summed(
        "apfs",
        &apfs,
        &[("UUID", UUID), ("BLOCK_SIZE", "4096")],
        4000,
    );
    let nilfs = image(&[
        (
            1024,
            b"\x02\0\0\0\0\044\x18\x01\0\0\x07\0\0\0\xb2\x1e\xae\xae\x02",
        ),
        (1176, &ID),
        (1192, b"label"),
    ]);
    summed(
        "nilfs2",
        &nilfs,
        &[("LABEL", "label"), ("BLOCK_SIZE", "4096")],
        1300,
    );
    let magic = b"\xc6\x85\x73\xf6\x4e\x1a\x45\xca\x82\x65\xf5\x7f\x48\xba\x6d\x81";
    let bcache = image(&[
        (4096, &0xcfa0_156f_714e_b78cu64.to_le_bytes()),
        (4104, b"\x08\0\0\0\0\0\0\0\x01"),
        (4120, magic),
        (4136, &ID),
        (4288, b"\x08"),
        (4302, b"\x01\0\x09"),
    ]);
    summed(
        "bcache",
        &bcache,
        &[("UUID", UUID), ("BLOCK_SIZE", "4096")],
        4305,
    );
    for (order, head, sum) in [
        (
            "BIG",
            b"\x28\xcd\x3d\x45\0\x01\x11\x70\0\0\0\x03",
            0x4127_27b6u32.to_be_bytes(),
        ),
        (
            "LITTLE",
            b"\x45\x3d\xcd\x28\x70\x11\x01\0\x03\0\0\0",
            0x62b6_13feu32.to_le_bytes(),
        ),
    ] {
        let cramfs = image(&[
            (0, head),
            (16, b"Compressed ROMFS"),
            (32, &sum),
            (48, b"name"),
            (69999, b"x"),
        ]);
        summed(
            "cramfs",
            &cramfs,
            &[("LABEL", "name"), ("ENDIANNESS", order)],
            69999,
        );
    }
    let romfs = image(&[(0, b"-rom1fs-\0\0\x02\0\x32\xc5\xae\x01name")]);
    summed(
        "romfs",
        &romfs,
        &[("LABEL", "name"), ("FSSIZE", "512")],
        500,
    );
    let ubi = image(&[
        (0, b"UBI#\x01"),
        (26, b"\x04\xd2"),
        (60, b"\xef\xe3\xda\x9c"),
    ]);
    summed("ubi", &ubi, &[("UUID", "1234"), ("VERSION", "1")], 40);
    let ubifs = image(&[
        (0, b"\x31\x18\x10\x06\xf9\x3d\x57\xaf"),
        (16, b"\0\x10\0\0\x06"),
        (36, b"\0\xf0\x01\0\x10"),
        (80, b"\x05"),
        (108, &ID),
        (124, b"\x01"),
    ]);
    summed(
        "ubifs",
        &ubifs,
        &[("VERSION", "w5r1"), ("FSSIZE", "2031616")],
        4000,
    );
}

#[test]
fn those_with_numbers_that_agree() {
    let jfs = image(&[
        (32768, b"JFS1\x01"),
        (32784, b"\0\x10\0\0\x0c\0\0\0\0\x02\0\0\x09"),
        (32904, &ID),
        (32920, b"label"),
    ]);
    check("jfs", &jfs, &[("LABEL", "label"), ("UUID", UUID)]);
    let reiserfs = image(&[
        (65580, b"\0\x10"),
        (65588, b"ReIsEr2Fs"),
        (65620, &ID),
        (65636, b"label"),
    ]);
    check(
        "reiserfs",
        &reiserfs,
        &[("LABEL", "label"), ("VERSION", "3.6")],
    );
    let ocfs2 = image(&[
        (4096, b"OCFSV2"),
        (4290, b"\x5a"),
        (4344, b"\x0b"),
        (4368, b"label"),
        (4432, &ID),
    ]);
    check(
        "ocfs2",
        &ocfs2,
        &[("VERSION", "0.90"), ("BLOCK_SIZE", "2048")],
    );
    let gfs2 = image(&[
        (65536, b"\x01\x16\x19\x70\0\0\0\x01"),
        (65560, b"\0\0\x07\x0a\0\0\x07\x6c\0\0\0\0\0\0\x10\0"),
        (65696, b"lock:name"),
        (65792, &ID),
    ]);
    check("gfs2", &gfs2, &[("LABEL", "lock:name"), ("UUID", UUID)]);
    let ufs = image(&[
        (65588, b"\0\0\x08\0"),
        (65680, b"\0\0\0\x01\0\0\0\x02"),
        (66216, b"name"),
        (66908, b"\x19\x54\x01\x19"),
    ]);
    check(
        "ufs",
        &ufs,
        &[("UUID", "0000000100000002"), ("ENDIANNESS", "BIG")],
    );
    check(
        "vdo",
        &image(&[(0, b"dmvdo001"), (40, &ID)]),
        &[("UUID", UUID)],
    );
    let log = [
        (0, &b"\xfe\xed\xba\xbe\0\0\0\x01\0\0\0\x02"[..]),
        (300, b"\0\0\0\x01"),
        (304, &ID),
    ];
    check("xfs_external_log", &image(&log), &[("LOGUUID", UUID)]);
    let drbd = image(&[((2 << 20) - 4036, b"\x83\x74\x02\x6d")]);
    check("drbd", &drbd, &[("VERSION", "v09")]);
    check(
        "bfs",
        &image(&[(0, b"\xce\xfa\xad\x1b\0\x0e\0\0\0\0\x10")]),
        &[],
    );
    let swap = image(&[
        (1027, b"\x01\0\0\x01\xff"),
        (1052, b"name"),
        (4086, b"SWAPSPACE2"),
    ]);
    check(
        "swap",
        &swap,
        &[("ENDIANNESS", "BIG"), ("FSLASTBLOCK", "512")],
    );
    let minix = image(&[(1024, b"\x05\x60\x03\xe8\0\x01\0\x01"), (1040, b"\x13\x7f")]);
    check("minix", &minix, &[("ENDIANNESS", "BIG"), ("VERSION", "1")]);
}

/// A volume whose catalog says in its second node what it is called.
fn hfs_plus(at: usize) -> Parts {
    vec![
        (at + 1024, b"H+\0\x04".to_vec()),
        (at + 1066, b"\x10".to_vec()),
        (at + 1128, ID[..8].to_vec()),
        (
            at + 1312,
            b"\0\0\0\x02\0\0\0\x01\0\0\0\x05\0\0\0\x01".to_vec(),
        ),
        (at + 8200, b"\x01".to_vec()),
        (at + 8216, b"\0\0\0\x01\0\0\0\0\x10".to_vec()),
        (at + 20488, b"\xff\x01\0\x01".to_vec()),
        (at + 20494, b"\0\x0c\0\0\0\x01\0\x03\0n\0\xe4\0m".to_vec()),
    ]
}

#[test]
fn hfs_and_what_it_wraps() {
    let mut parts = hfs_plus(0);
    let tags = [("LABEL", "n\u{e4}m"), ("UUID", HFS_UUID)];
    check("hfsplus", &owned(&parts), &tags);
    parts = hfs_plus(8192);
    parts.push((1024, b"BD".to_vec()));
    parts.push((1046, b"\x10\0\0\0\0\0\0\x08".to_vec()));
    parts.push((1148, b"H+\0\x01\0\x20".to_vec()));
    check("hfsplus", &owned(&parts), &tags);
    parts = vec![
        (1024, b"BD".to_vec()),
        (1046, b"\x10".to_vec()),
        (1060, b"\x04name".to_vec()),
        (1140, ID[..8].to_vec()),
    ];
    check(
        "hfs",
        &owned(&parts),
        &[("LABEL", "name"), ("UUID", HFS_UUID)],
    );
}

/// The two bytes of MINIX are right by chance in one of 8192 numbers, and many headers have
/// one that can be anything there. What is left when it is zero says what the device is.
#[test]
fn a_number_by_chance_is_no_minix() {
    let number = (1040, &b"\x7f\x13"[..]);
    // The free inodes of an ext volume, which hides nothing when its checksum is wrong.
    let ext: Parts = vec![
        (1024, vec![0, 0x20, 1, 0, 0, 0x90, 4, 0]),
        (1028, vec![1, 0x90, 1, 0]),
        (1080, b"\x53\xef".to_vec()),
    ];
    // The next block that HFS gives to a file, the UUID of a swap area, and the data of an
    // image that is packed.
    let hfs: Parts = vec![
        (1024, b"BD\x01\x01\x01\x01\x01\x01".to_vec()),
        (1046, b"\x10".to_vec()),
    ];
    let swap: Parts = vec![
        (1024, vec![1, 0, 0, 0, 1, 1, 1, 0]),
        (1036, vec![9; 16]),
        (4086, b"SWAPSPACE2".to_vec()),
    ];
    let squash: Parts = vec![
        (0, b"hsqs".to_vec()),
        (12, vec![0, 0, 2, 0]),
        (28, vec![4, 0, 0, 0]),
        (1024, vec![5; 32]),
    ];
    for (kind, parts) in [
        ("ext2", &ext),
        ("hfs", &hfs),
        ("swap", &swap),
        ("squashfs", &squash),
    ] {
        let mut b = owned(parts);
        assert_eq!(only(&b).kind, kind);
        b[number.0..number.0 + 2].copy_from_slice(number.1);
        assert_eq!(only(&b).kind, kind);
        let found = probe(&mut Cursor::new(&b)).unwrap();
        assert!(found.iter().all(|s| s.kind != "minix"), "{kind}");
        // Without its own number, MINIX is what is left.
        if kind == "ext2" {
            b[1080] = 0;
            assert_eq!(only(&b).kind, "minix");
            b[1080] = 0x53;
            b[1024 + 101] = 4;
            assert_eq!(only(&b).kind, "minix");
        }
    }
    // What leaves the start of the device to others can be a real one that is older.
    let mut both = image(&[(1024, b"\x20\0\0\x04\x02\0\x02\0"), number]);
    both[1042..1048].copy_from_slice(&[0; 6]);
    assert_eq!(only(&both).kind, "minix");
    both[32768..32772].copy_from_slice(b"JFS1");
    both[32784..32790].copy_from_slice(&[0, 16, 0, 0, 12, 0]);
    both[32792..32798].copy_from_slice(&[0, 2, 0, 0, 9, 0]);
    assert!(identify(&mut Cursor::new(&both)).unwrap().is_empty());
}

/// A descriptor of UDF in block `at` of 2 KiB.
fn descriptor(kind: u8, at: u8, fields: &[(usize, &[u8])]) -> (usize, Vec<u8>) {
    // Only the anchor is as far as block 256.
    let block = if at == 0 { 256 } else { usize::from(at) };
    let mut b = vec![0; 512];
    (b[0], b[2], b[12]) = (kind, 3, at);
    b[13] = u8::from(at == 0);
    b[4] = b[..16].iter().sum();
    for (at, bytes) in fields {
        b[*at..at + bytes.len()].copy_from_slice(bytes);
    }
    (block * 2048, b)
}

#[test]
fn udf_and_a_disc_with_both() {
    let mut parts = vec![
        (32768, b"\0BEA01".to_vec()),
        (34816, b"\0NSR03".to_vec()),
        descriptor(2, 0, &[(16, b"\0\x80\0\0\x14")]),
        descriptor(
            1,
            20,
            &[
                (24, b"\x08disc"),
                (55, b"\x05"),
                (72, b"\x100\x001\x002\x003\0A\0B\0C\0D\0r\0e\0s\0t"),
                (199, b"\x19"),
                (345, b"*app"),
            ],
        ),
        descriptor(
            6,
            21,
            &[
                (84, b"\x08name"),
                (211, b"\x05"),
                (212, b"\0\x08"),
                (240, b"\x01\x02"),
            ],
        ),
        descriptor(8, 22, &[]),
    ];
    // Characters of two bytes have the high one first.
    parts[3].1[72..97].copy_from_slice(b"\x10\x000\x001\x002\x003\0A\0B\0C\0D\0r\0e\0s\0t");
    let tags = [
        ("VOLUME_ID", "disc"),
        ("UUID", "0123abcd72657374"),
        ("APPLICATION_ID", "app"),
        ("LABEL", "name"),
        ("VERSION", "2.01"),
        ("BLOCK_SIZE", "2048"),
    ];
    check("udf", &owned(&parts), &tags);
    parts[0].1 = b"\x01CD001".to_vec();
    check("udf", &owned(&parts), &tags);
    parts.truncate(1);
    check("iso9660", &owned(&parts), &[("BLOCK_SIZE", "2048")]);
}

/// A name or a string in XDR.
fn text(s: &str) -> Vec<u8> {
    let mut b = (s.len() as u32).to_be_bytes().to_vec();
    b.extend(s.as_bytes());
    b.resize(b.len().next_multiple_of(4), 0);
    b
}
fn pair(name: &str, kind: u8, value: &[u8]) -> Vec<u8> {
    let b = [&text(name)[..], &[0, 0, 0, kind, 0, 0, 0, 1], value].concat();
    [&(b.len() as u32 + 8).to_be_bytes()[..], &[0; 4], &b].concat()
}

#[test]
fn a_member_of_a_zfs_pool() {
    let number = |name, n: u64| pair(name, 8, &n.to_be_bytes());
    let head = [0, 0, 0, 0, 0, 0, 0, 1];
    let tree = [&head[..], &number("ashift", 12), &[0; 8]].concat();
    let list = [
        &b"\x01\x01\0\0"[..],
        &head,
        &number("version", 5000),
        &pair("name", 9, &text("tank")),
        &number("pool_guid", 77),
        &number("guid", 78),
        &pair("vdev_tree", 19, &tree),
        &[0; 8],
    ]
    .concat();
    let tags = [
        ("VERSION", "5000"),
        ("LABEL", "tank"),
        ("UUID", "77"),
        ("UUID_SUB", "78"),
        ("BLOCK_SIZE", "4096"),
    ];
    // Any of the four labels says it.
    for at in [
        16 << 10,
        272 << 10,
        (64 << 20) - (496 << 10),
        (64 << 20) - (240 << 10),
    ] {
        let mut b = vec![0; 64 << 20];
        b[at..at + list.len()].copy_from_slice(&list);
        check("zfs_member", &b, &tags);
    }
}

/// A superblock of bcachefs that says that it is at `at`, with one device of 512 buckets.
fn bcachefs(at: usize, sum: &[u8]) -> Parts {
    let magic = b"\xc6\x85\x73\xf6\x66\xce\x90\xa9\xd9\x6a\x60\xcf\x80\x3d\xf7\xef";
    let parts: [(usize, &[u8]); 13] = [
        (0, sum),
        (16, b"\x0d\x04"),
        (24, magic),
        (56, &ID),
        (72, b"label"),
        (104, &(at as u64 / 512).to_le_bytes()),
        (120, b"\x08\0\0\x01\x08"),
        (144, b"\x04"),
        (752, b"\x08\0\0\0\x01"),
        (760, &ID),
        (777, b"\x02"),
        (787, b"\x01"),
        (815, b"\0"),
    ];
    let place = |(i, b): &(usize, &[u8])| (at + i, b.to_vec());
    parts.iter().map(place).collect()
}
const DDF: &[u8] = b"\xde\x11\xde\x11";

#[test]
fn volumes_on_many_disks_and_refs() {
    let tags = [
        ("UUID", UUID),
        ("LABEL", "label"),
        ("VERSION", "1.13"),
        ("BLOCK_SIZE", "4096"),
        ("UUID_SUB", UUID),
        ("FSSIZE", "67108864"),
    ];
    let first = bcachefs(4096, b"\x98\x16\x08\x59");
    summed("bcachefs", &owned(&first), &tags, 4096 + 800);
    // The copy counts where the first one is gone, and only at its own place.
    let copy = bcachefs(1 << 20, b"\x2a\xb3\xea\xcf");
    summed("bcachefs", &owned(&copy), &tags, (1 << 20) + 800);
    let both = owned(&[first, copy].concat());
    assert_eq!(probe(&mut Cursor::new(&both)).unwrap().len(), 2);
    check("bcachefs", &both, &tags);
    let mut moved = owned(&bcachefs(4096, b"\x98\x16\x08\x59"));
    moved.rotate_right(4096);
    assert!(probe(&mut Cursor::new(moved)).unwrap().is_empty());

    let last = (2 << 20) - 512;
    let guid = b"MAKER   and sixteen more";
    let ddf = |header| {
        image(&[
            (header, DDF),
            (header + 4, b"\x4d\x1e\x81\xa1"),
            (last, DDF),
            (last + 4, b"\x29\xec\x89\x52"),
            (last + 8, guid),
            (last + 32, b"01.02.00"),
            (last + 102, b"\x01\x02"),
        ])
    };
    let tags = [
        ("UUID", "MAKER   and sixteen more"),
        ("VERSION", "01.02.00"),
    ];
    let member = ddf(0x102 * 512);
    check("ddf_raid_member", &member, &tags);
    // One that is damaged hides nothing. One that is whole is named also where there is a file
    // system: nothing says which of them is older.
    let kind = |b: &[u8]| {
        let found = identify(&mut Cursor::new(b)).unwrap();
        assert!(probe(&mut Cursor::new(b))
            .unwrap()
            .iter()
            .any(|s| s.bytes == DDF));
        found.first().map(|s| s.kind)
    };
    for at in [0x102 * 512 + 200, last + 200] {
        let mut b = member.clone();
        b[at] ^= 1;
        assert_eq!(kind(&b), None);
    }
    let mut b = member.clone();
    b[1024 + 4..1024 + 8].copy_from_slice(&2048u32.to_le_bytes());
    b[1024 + 56..1024 + 58].copy_from_slice(b"\x53\xef");
    assert_eq!(kind(&b), Some("ddf_raid_member"));
    b[last + 200] ^= 1;
    assert_eq!(kind(&b), Some("ext2"));
    assert!(probe(&mut Cursor::new(ddf(0x103 * 512)))
        .unwrap()
        .is_empty());

    check("ReFS", &image(&[(0, b"\0\0\0ReFS\0\0\0")]), &[]);
}

/// What BitLocker encrypts, and its name, which is in a list of entries.
#[test]
fn volumes_of_bitlocker() {
    const PLACE: usize = 1 << 20;
    let place = (PLACE as u64).to_le_bytes();
    let volume = |start: &[u8], at: usize, entries: &[u8]| {
        let len = (48 + entries.len() as u32).to_le_bytes();
        let head = b"-FVE-FS-\x3c\0\x02\0";
        let parts = [(0, start), (at, &place), (PLACE, head), (PLACE + 64, &len), (PLACE + 112, entries)];
        image(&parts)
    };
    let entries = b"\x0a\0\x02\0\x01\0\x01\0xx\x0e\0\x07\0\x02\0\x01\0m\0e\0\0\0";
    let fixed = volume(b"\xeb\x58\x90-FVE-FS-", 0xb0, entries);
    check("BitLocker", &fixed, &[("VERSION", "2"), ("LABEL", "me")]);
    check("BitLocker", &volume(b"\xeb\x58\x90MSWIN4.1", 0x1b8, entries), &[("LABEL", "me")]);
    // Vista's names no version, and its metadata is elsewhere.
    assert!(only(&image(&[(0, b"\xeb\x52\x90-FVE-FS-")])).tags.is_empty());
    // An entry that ends behind the list, one that is too short, and no metadata at all.
    let kinds = |b: &[u8]| identify(&mut Cursor::new(b)).unwrap().len();
    for (at, value) in [(112, 0xff), (112, 4), (0, 0)] {
        let mut bad = fixed.clone();
        bad[PLACE + at] = value;
        assert_eq!(kinds(&bad), 0);
    }
}

#[test]
fn arrays_with_the_name_of_their_maker() {
    let intel = image(&[((2 << 20) - 1024, b"Intel Raid ISM Cfg Sig. 1.3.00")]);
    check("isw_raid_member", &intel, &[("VERSION", "1.3.00")]);
    let promise = |back: usize| image(&[((2 << 20) - 512 * back, b"Promise Technology, Inc.")]);
    check("promise_fasttrack_raid_member", &promise(63), &[]);
    check("promise_fasttrack_raid_member", &promise(3087), &[]);
    assert!(probe(&mut Cursor::new(promise(62))).unwrap().is_empty());
    // At the end of a disk, the mark is also in the last partition, whose file system stays.
    for mut disk in [intel, promise(63)] {
        disk[(1 << 20) + 1080..][..2].copy_from_slice(&[0x53, 0xef]);
        let part = |disk: &[u8]| bu_probe::Window::partition(Cursor::new(disk.to_vec()), 1 << 20, 1 << 20);
        assert_eq!(identify(&mut part(&disk)).unwrap()[0].kind, "ext2");
        assert_eq!(identify(&mut Cursor::new(&disk)).unwrap()[0].usage(), "raid");
    }
}

#[test]
fn a_mark_and_a_name() {
    let hibernated = image(&[(1036, &ID), (1052, b"zzz"), (4086, b"S1SUSPEND\0")]);
    check("swsuspend", &hibernated, &[("LABEL", "zzz"), ("UUID", UUID), ("VERSION", "s1suspend")]);
    let reiser4 = image(&[(65536, b"ReIsEr4"), (65536 + 19, b"\x10"), (65536 + 20, &ID), (65536 + 36, b"four")]);
    check("reiser4", &reiser4, &[("LABEL", "four"), ("UUID", UUID), ("BLOCK_SIZE", "4096")]);
    check("oracleasm", &image(&[(32, b"ORCLDISKVOL1")]), &[("LABEL", "VOL1")]);
    check("ceph_bluestore", &image(&[(0, b"bluestore block device\n")]), &[]);
    check("DM_snapshot_cow", &image(&[(0, b"SnAp\x01")]), &[]);
}

/// The size of a block says where the map of an old Mac begins.
#[test]
fn the_partition_map_of_an_old_mac() {
    let kinds = |b: &[u8]| -> Vec<_> {
        let found = identify(&mut Cursor::new(b)).unwrap();
        found.iter().map(|s| s.kind).collect()
    };
    let map = |size: &[u8], at, sign: &[u8]| image(&[(0, b"ER"), (2, size), (at, sign)]);
    assert_eq!(kinds(&map(b"\x02\0", 512, b"PM")), ["mac"]);
    assert_eq!(kinds(&map(b"\x08\0", 2048, b"TS")), ["mac"]);
    assert!(kinds(&map(b"\x08\0", 512, b"PM")).is_empty());
    assert!(kinds(&map(b"\0\0", 512, b"PM")).is_empty());
    // On a disk with another table that one counts, and wipefs finds both.
    let mut both = map(b"\x02\0", 512, b"PM");
    both[446..451].copy_from_slice(b"\x80\0\0\0\x83");
    both[510..512].copy_from_slice(b"\x55\xaa");
    assert_eq!(kinds(&both), ["dos"]);
    let found = probe(&mut Cursor::new(&both)).unwrap();
    assert!(found.iter().any(|s| s.kind == "mac"));
}

/// Whatever the numbers in a header are, the answer comes, and soon.
#[test]
fn damaged_headers() {
    let headers: Vec<Vec<u8>> = vec![
        owned(&hfs_plus(0)),
        owned(&vec![
            (32768, b"\0BEA01".to_vec()),
            (34816, b"\0NSR03".to_vec()),
            descriptor(2, 0, &[(16, b"\0\x80\0\0\x14")]),
            descriptor(6, 20, &[(84, b"\x08name"), (211, b"\x05"), (213, b"\x08")]),
        ]),
        image(&[(
            0,
            b"\x45\x3d\xcd\x28\x70\x11\x01\0\x03\0\0\0\0\0\0\0Compressed ROMFS",
        )]),
        image(&[(1024, b"\x02\0\0\0\0\044\x18\x01\0\0\x07"), (1044, b"\x02")]),
        image(&[(4104, b"\x08"), (4302, b"\xff\xff")]),
        image(&[(32, b"NXSB\0\x10"), (0, b"UBI#")]),
        owned(&bcachefs(4096, b"\x98\x16\x08\x59")),
        image(&[
            (0, b"\xeb\x58\x90-FVE-FS-"),
            (0xb0, b"\0\x02"),
            (512, b"-FVE-FS-"),
            (576, b"\x46"),
            (624, b"\x08\0\x01\0\x02\0\x01\0\x0e\0\x07\0\x02\0\x01\0m\0e\0"),
        ]),
        image(&[
            (512, DDF),
            ((2 << 20) - 512, DDF),
            ((2 << 20) - 409, b"\x01"),
        ]),
    ];
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    for header in &headers {
        let used: Vec<usize> = (0..header.len()).filter(|&i| header[i] != 0).collect();
        let mut b = header.clone();
        for _ in 0..300 {
            let mut changed = Vec::new();
            for _ in 0..1 + random() % 4 {
                let near = used[random() % used.len()] + random() % 64;
                let at = near.saturating_sub(32).min(b.len() - 1);
                changed.push(at);
                b[at] = [0, 0xff, 0x7f, 0x80, random() as u8][random() % 5];
            }
            identify(&mut Cursor::new(&b)).unwrap();
            for at in changed {
                b[at] = header[at];
            }
        }
    }
}
