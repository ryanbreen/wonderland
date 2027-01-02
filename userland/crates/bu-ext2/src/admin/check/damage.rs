//! Damage of each kind on a volume with files, a folder, and a journal: what the
//! damage did not hit is whole after the repair, and a second look finds nothing.
use super::super::layout::*;
use super::super::*;
use super::resize::estimate;
use super::switch::{marked, BACKED, NEW, OLD};
use super::tests::{asks, image, repair};
use super::{check, resize, Event, Mode, Order, Request, Shape};
use crate::crc::inode_sum;
use crate::Format;

const BLOCK: usize = 1024;
const FOLDER: usize = 12;
/// Files with extents, and files with pointers.
const FILES: std::ops::Range<usize> = 13..25;

/// Numbers that look like chance, and are the same each time.
struct Chance(u64);
impl Chance {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % n
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        match self.below(3) {
            0 => vec![0; n],
            1 => vec![0xff; n],
            _ => (0..n).map(|_| self.below(256) as u8).collect(),
        }
    }
}

fn data(n: usize) -> Vec<u8> {
    (0..(n % 3 + 1) * BLOCK - n)
        .map(|i| (i / BLOCK * 50 + n) as u8)
        .collect()
}
/// The first block of a file, or of the folder.
fn place(n: usize) -> usize {
    2700 + n * 4
}
/// A block of a folder, with room for its checksum.
fn page(names: &[(usize, String, u8)]) -> Vec<u8> {
    let mut b = Vec::new();
    for (i, (n, name, kind)) in names.iter().enumerate() {
        let full = (8 + name.len()).next_multiple_of(4);
        let len = if i + 1 == names.len() {
            BLOCK - 12 - b.len()
        } else {
            full
        };
        b.extend((*n as u32).to_le_bytes());
        b.extend((len as u16).to_le_bytes());
        b.extend([name.len() as u8, *kind]);
        b.extend(name.as_bytes());
        b.resize(b.len() + len - 8 - name.len(), 0);
    }
    b.extend([0, 0, 0, 0, 12, 0, 0, 0xde, 0, 0, 0, 0]);
    b
}
fn name(n: usize) -> String {
    format!("file-{n}")
}
fn inode_at(f: &mut File, n: usize) -> usize {
    let disk = Disk::open(f, How::default()).unwrap();
    disk.inode_offset(f, n).unwrap()
}
/// Four groups of 1 MiB, of which three hold a superblock. Half of the files are
/// in the root, and the others in a folder.
fn shape() -> Format<'static> {
    Format {
        per: Some(1024),
        inode: 256,
        compat: JOURNAL | RESIZE,
        incompat: FILETYPE | EXTENTS,
        restrict: SPARSE | METADATA_SUMS,
        journal: Some(1024),
        growth: Some(8192),
        ..Format::default()
    }
}
fn made(name_of_test: &str) -> File {
    let mut f = image(name_of_test, shape());
    let list = |odd: usize| {
        FILES
            .filter(move |n| n % 2 == odd)
            .map(|n| (n, name(n), 1))
            .collect::<Vec<_>>()
    };
    let mut root = vec![
        (2, ".".to_string(), 2),
        (2, "..".into(), 2),
        (11, "lost+found".into(), 2),
        (FOLDER, "folder".into(), 2),
    ];
    root.extend(list(0));
    let mut folder = vec![(FOLDER, ".".to_string(), 2), (2, "..".into(), 2)];
    folder.extend(list(1));
    let node = inode_at(&mut f, 2);
    let top = read(&mut f, node + 40, 60).unwrap();
    let top = if word(&top, 0) == 0xf30a {
        long(&top, 20)
    } else {
        long(&top, 0)
    };
    write(&mut f, top * BLOCK, &page(&root)).unwrap();
    write(&mut f, place(FOLDER) * BLOCK, &page(&folder)).unwrap();
    for n in std::iter::once(FOLDER).chain(FILES) {
        let content = if n == FOLDER { vec![0; BLOCK] } else { data(n) };
        let count = content.len().div_ceil(BLOCK);
        let mut inode = vec![0; 256];
        put(&mut inode, 0, if n == FOLDER { 0o40755 } else { 0o100644 });
        put32(&mut inode, 4, content.len());
        put(&mut inode, 26, if n == FOLDER { 2 } else { 1 });
        put32(&mut inode, 28, count * 2);
        put(&mut inode, 128, 32);
        if n % 3 == 0 {
            (0..count).for_each(|i| put32(&mut inode, 40 + 4 * i, place(n) + i));
        } else {
            put32(&mut inode, 32, 0x8_0000);
            for (at, value) in [(40, 0xf30a), (42, 1), (44, 4), (56, count)] {
                put(&mut inode, at, value);
            }
            put32(&mut inode, 60, place(n));
        }
        let at = inode_at(&mut f, n);
        write(&mut f, at, &inode).unwrap();
        if n != FOLDER {
            write(&mut f, place(n) * BLOCK, &content).unwrap();
        }
    }
    repair(&mut f).unwrap();
    assert!(!repair(&mut f).unwrap().repaired);
    assert_eq!(whole(&mut f), FILES.collect::<Vec<_>>());
    f
}
/// The files that hold what they held.
fn whole(f: &mut File) -> Vec<usize> {
    let Ok(disk) = Disk::open(f, How::default()) else {
        return Vec::new();
    };
    FILES
        .filter(|&n| {
            let Ok(inode) = disk.inode(f, n) else {
                return false;
            };
            let Ok(runs) = disk.map(f, n, &inode) else {
                return false;
            };
            let mut found = Vec::new();
            for run in runs {
                if matches!(run.place, super::super::files::Use::Data(_)) {
                    found.extend(read(f, run.block * BLOCK, run.count * BLOCK).unwrap());
                }
            }
            found.truncate(long(&inode, 4));
            word(&inode, 26) == 1 && found == data(n)
        })
        .collect()
}

#[test]
fn a_lost_superblock_is_taken_from_a_copy() {
    let mut f = made("copy");
    let good = read(&mut f, 0, 4096 * BLOCK).unwrap();
    write(&mut f, BLOCK, &[0x55; 2 * BLOCK]).unwrap();
    // How large a block and a group are is what says where the copies stand.
    write(&mut f, BLOCK + 24, &good[BLOCK + 24..BLOCK + 36]).unwrap();
    let bad = read(&mut f, 0, 4096 * BLOCK).unwrap();
    assert!(repair(&mut f).unwrap().modified);
    assert!(!repair(&mut f).unwrap().repaired);
    assert_eq!(whole(&mut f), FILES.collect::<Vec<_>>());
    // The same with a copy that is named.
    write(&mut f, 0, &bad).unwrap();
    let request = |at| Request {
        superblock: Some(at),
        size: Some(BLOCK),
        ..asks(Mode::Yes)
    };
    assert!(
        check(&mut f, request(3073), |_, _| Ok(true))
            .unwrap()
            .modified
    );
    assert_eq!(whole(&mut f), FILES.collect::<Vec<_>>());
    // Where there is none, nothing is changed.
    write(&mut f, 0, &good).unwrap();
    assert!(check(&mut f, request(2049), |_, _| Ok(true)).is_err());
    assert!(read(&mut f, 0, 4096 * BLOCK).unwrap() == good);
}

/// Give a superblock its checksum, and write it.
fn put_superblock(f: &mut File, block: usize, mut sb: Vec<u8>) {
    let sum = superblock_sum(&sb);
    put32(&mut sb, 1020, sum);
    write(f, block * BLOCK, &sb).unwrap();
}
#[test]
fn a_copy_that_is_damaged_or_of_another_volume_does_not_count() {
    let mut f = made("copies");
    let good = read(&mut f, 0, 4096 * BLOCK).unwrap();
    let lose = |f: &mut File| {
        write(f, 0, &good).unwrap();
        write(f, BLOCK, &[0x55; BLOCK]).unwrap();
        write(f, BLOCK + 24, &good[BLOCK + 24..BLOCK + 36]).unwrap();
    };
    // The first copy has the inodes of the first group in the wrong place.
    lose(&mut f);
    let table = long(&good, 2 * BLOCK + 8) as u32;
    write(&mut f, 1026 * BLOCK + 8, &(table + 1).to_le_bytes()).unwrap();
    assert!(repair(&mut f).unwrap().modified);
    assert_eq!(whole(&mut f), FILES.collect::<Vec<_>>());
    // It is of an older volume, or inside of a file with an image.
    let copy = &good[1025 * BLOCK..1026 * BLOCK];
    for (group, made) in [(1, 1), (0, 0xffff_ffff), (3, 0xffff_ffff)] {
        lose(&mut f);
        let mut other = copy.to_vec();
        put(&mut other, 90, group);
        other[104..120].fill(7);
        put32(&mut other, 0x108, made);
        put_superblock(&mut f, 1025, other);
        assert!(repair(&mut f).unwrap().modified);
        assert_eq!(read(&mut f, BLOCK + 104, 16).unwrap(), [1; 16]);
        assert_eq!(whole(&mut f), FILES.collect::<Vec<_>>());
    }
}

#[test]
fn a_group_is_found_without_any_descriptor() {
    let mut f = made("lost-group");
    let good = read(&mut f, 0, 4096 * BLOCK).unwrap();
    let lose = |f: &mut File, g: usize, bytes: &[u8]| {
        write(f, 0, &good).unwrap();
        for block in [2, 1026, 3074] {
            write(f, block * BLOCK + g * 32, bytes).unwrap();
        }
    };
    // All files have their inodes in the first group, and the next one is empty.
    // The last one names the block after the right one for each.
    let mut next = good[2 * BLOCK + 64..][..32].to_vec();
    (0..3).for_each(|i| next[4 * i] += 1);
    let lost = [(0, vec![0; 32]), (0, vec![0xa5; 32]), (1, vec![0; 32])];
    for (g, bytes) in lost.into_iter().chain([(2, next)]) {
        lose(&mut f, g, &bytes);
        assert!(repair(&mut f).unwrap().modified);
        assert_eq!(whole(&mut f), FILES.collect::<Vec<_>>());
        let now = read(&mut f, 2 * BLOCK + g * 32, 12).unwrap();
        assert!(now == good[2 * BLOCK + g * 32..][..12]);
        assert!(!repair(&mut f).unwrap().repaired);
    }
    // The superblock knows of inodes in use that none of the groups has.
    lose(&mut f, 1, &[0; 32]);
    let mut sb = good[BLOCK..2 * BLOCK].to_vec();
    let free = long(&sb, 16) - 1;
    put32(&mut sb, 16, free);
    put_superblock(&mut f, 1, sb);
    assert!(repair(&mut f).is_err());
    assert_eq!(read(&mut f, 2 * BLOCK + 32, 12).unwrap(), [0; 12]);
}

#[test]
fn a_bitmap_is_found_when_its_group_names_another_block() {
    for (g, field) in [(0, 0), (0, 4), (1, 0), (2, 4)] {
        let mut f = made("bitmap");
        let at = 2 * BLOCK + g * 32 + field;
        let good = long(&read(&mut f, at, 4).unwrap(), 0);
        for other in [good + 512, good ^ 128] {
            write(&mut f, at, &(other as u32).to_le_bytes()).unwrap();
            assert!(repair(&mut f).unwrap().modified);
            assert!(!repair(&mut f).unwrap().repaired);
            assert_eq!(long(&read(&mut f, at, 4).unwrap(), 0), good);
            assert_eq!(whole(&mut f), FILES.collect::<Vec<_>>());
        }
    }
}

#[test]
fn new_superblocks_alone_bring_the_files_back() {
    let mut f = made("only");
    for at in [1, 1025, 3073] {
        write(&mut f, at * BLOCK, &[0; 2 * BLOCK]).unwrap();
    }
    assert!(repair(&mut f).is_err());
    let format = Format {
        blocks: 4096,
        only: true,
        ..shape()
    };
    format.plan().unwrap().write(Ground::fresh(&mut f)).unwrap();
    assert!(repair(&mut f).unwrap().modified);
    assert!(!repair(&mut f).unwrap().repaired);
    assert_eq!(whole(&mut f), FILES.collect::<Vec<_>>());
}

#[test]
fn a_new_volume_goes_around_its_damaged_blocks() {
    // In the way of the tables, in a copy of the superblock, in the room for more
    // descriptors, and enough for blocks of pointers.
    let damaged = [10, 60, 1025, 1026].into_iter();
    let damaged: Vec<usize> = damaged.chain((1500..3000).step_by(3)).collect();
    for incompat in [FILETYPE, FILETYPE | EXTENTS | features::FLEX] {
        let format = Format {
            damaged: damaged.clone(),
            incompat,
            ..shape()
        };
        let mut f = image("around", format);
        assert!(!repair(&mut f).unwrap().repaired);
        let disk = Disk::open(&mut f, How::default()).unwrap();
        let inode = disk.inode(&mut f, 1).unwrap();
        let mut listed = Vec::new();
        for run in disk.map(&mut f, 1, &inode).unwrap() {
            if matches!(run.place, super::super::files::Use::Data(_)) {
                listed.extend(run.block..run.block + run.count);
            }
        }
        assert_eq!(listed, damaged);
    }
}

#[test]
fn without_checksums_most_descriptors_count() {
    for (wrong, whole) in [(&[1026][..], true), (&[2, 1026], false)] {
        let mut f = image(
            "votes",
            Format {
                per: Some(1024),
                restrict: SPARSE,
                ..Format::default()
            },
        );
        repair(&mut f).unwrap();
        let good = read(&mut f, 0, 4096 * BLOCK).unwrap();
        write(&mut f, BLOCK + 56, &[0; 2]).unwrap();
        // Two of three say different things that can both be true.
        for (i, block) in wrong.iter().enumerate() {
            let table = long(&good, 2 * BLOCK + 32 + 8) + 1 + i;
            write(
                &mut f,
                block * BLOCK + 32 + 8,
                &(table as u32).to_le_bytes(),
            )
            .unwrap();
        }
        let before = read(&mut f, 0, 4096 * BLOCK).unwrap();
        let result = repair(&mut f);
        assert_eq!(result.is_ok(), whole);
        let after = read(&mut f, 0, 4096 * BLOCK).unwrap();
        let right = if whole { &good } else { &before };
        assert!(after[2 * BLOCK + 32..][..12] == right[2 * BLOCK + 32..][..12]);
    }
}

#[test]
fn an_inode_that_its_group_hides_keeps_its_blocks() {
    let mut f = made("hidden");
    let disk = Disk::open(&mut f, How::default()).unwrap();
    // A folder names an inode of a group that says it has none, and the block of it
    // is the next one that is free.
    let n = disk.ipg + 5;
    let group = disk.group(&mut f, 0).unwrap();
    let map = disk.block_map(&mut f, 0, &group).unwrap();
    let free = (0..1023).find(|&i| !bit(&map, i)).unwrap() + 1;
    let mut inode = vec![0; 256];
    put(&mut inode, 0, 0o100644);
    put(&mut inode, 26, 1);
    put32(&mut inode, 4, BLOCK);
    put32(&mut inode, 28, 2);
    put(&mut inode, 128, 32);
    put32(&mut inode, 40, free);
    let sum = crate::crc::inode_sum(disk.seed, n, &inode);
    put(&mut inode, 0x7c, sum & 0xffff);
    put(&mut inode, 0x82, sum >> 16);
    let at = inode_at(&mut f, n);
    write(&mut f, at, &inode).unwrap();
    write(&mut f, free * BLOCK, &[b'h'; BLOCK]).unwrap();
    let names = [(FOLDER, ".", 2), (2, "..", 2), (n, "hidden", 1)];
    let names: Vec<_> = names
        .map(|(n, name, kind)| (n, name.to_string(), kind))
        .into();
    write(&mut f, place(FOLDER) * BLOCK, &page(&names)).unwrap();
    // Two files share a block, so that one of them needs another.
    let node = inode_at(&mut f, 13);
    write(&mut f, node + 60, &(place(14) as u32).to_le_bytes()).unwrap();
    assert!(repair(&mut f).unwrap().modified);
    assert_eq!(read(&mut f, free * BLOCK, BLOCK).unwrap(), [b'h'; BLOCK]);
    assert_eq!(
        read(&mut f, at + 40, 4).unwrap(),
        (free as u32).to_le_bytes()
    );
    assert!(whole(&mut f).contains(&14));
    assert!(!repair(&mut f).unwrap().repaired);
}

#[test]
fn a_folder_that_its_group_hides_keeps_a_child_without_links() {
    let mut f = made("hidden-folder");
    let disk = Disk::open(&mut f, How::default()).unwrap();
    // Names do not say what they are, so that no name says what the folder is.
    let mut sb = disk.sb.clone();
    put32(&mut sb, 96, EXTENTS);
    put_superblock(&mut f, 1, sb);
    // The folder has the only inode of the next group.
    let to = disk.ipg + 1;
    let [from, at] = [FOLDER, to].map(|n| inode_at(&mut f, n));
    let folder = read(&mut f, from, 256).unwrap();
    write(&mut f, at, &folder).unwrap();
    write(&mut f, from, &[0; 256]).unwrap();
    let node = disk.inode(&mut f, 2).unwrap();
    let root = disk.map(&mut f, 2, &node).unwrap()[0].block * BLOCK;
    let page = read(&mut f, root, BLOCK).unwrap();
    let entry = page.windows(6).position(|w| w == b"folder").unwrap() - 8;
    write(&mut f, root + entry, &(to as u32).to_le_bytes()).unwrap();
    repair(&mut f).unwrap();
    assert!(!repair(&mut f).unwrap().repaired);
    assert_eq!(whole(&mut f), FILES.collect::<Vec<_>>());
    // Its group says that no inode of it was ever used, and a file has no links.
    let at = 2 * BLOCK + 32;
    let mut group = read(&mut f, at, 32).unwrap();
    group[18] |= INODES_UNUSED as u8;
    let sum = disk.group_sum(1, &group).unwrap();
    put(&mut group, 30, sum);
    write(&mut f, at, &group).unwrap();
    let node = inode_at(&mut f, 13);
    let mut file = read(&mut f, node, 256).unwrap();
    put(&mut file, 26, 0);
    let sum = crate::crc::inode_sum(disk.seed, 13, &file);
    put(&mut file, 0x7c, sum & 0xffff);
    put(&mut file, 0x82, sum >> 16);
    write(&mut f, node, &file).unwrap();
    assert!(repair(&mut f).unwrap().modified);
    assert_eq!(whole(&mut f), FILES.collect::<Vec<_>>());
    assert!(!repair(&mut f).unwrap().repaired);
}
#[test]
fn one_pointer_among_wrong_ones_counts_when_the_blocks_add_up() {
    let mut f = made("sparse");
    // On 8 GiB a number is one of a block here and there by chance.
    resized(&mut f, 1 << 23, None);
    let node = inode_at(&mut f, 15);
    let list = place(15) + 3;
    let mut inode = read(&mut f, node, 256).unwrap();
    // Its only block stands behind a list, after a hole.
    let block = long(&inode, 40);
    put32(&mut inode, 40, 0);
    put32(&mut inode, 40 + 48, list);
    put32(&mut inode, 28, 4);
    put32(&mut inode, 4, 13 * BLOCK);
    write(&mut f, node, &inode).unwrap();
    let mut pointers = vec![0; BLOCK];
    put32(&mut pointers, 0, block);
    write(&mut f, list * BLOCK, &pointers).unwrap();
    repair(&mut f).unwrap();
    assert!(!repair(&mut f).unwrap().repaired);
    let mut bad = pointers.clone();
    for i in 1..256usize {
        put32(&mut bad, i * 4, i * 0x9e_3779 + (1 << 24));
    }
    write(&mut f, list * BLOCK, &bad).unwrap();
    assert!(repair(&mut f).unwrap().modified);
    assert!(!repair(&mut f).unwrap().repaired);
    assert_eq!(read(&mut f, list * BLOCK, BLOCK).unwrap(), pointers);
    assert_eq!(long(&read(&mut f, node + 88, 4).unwrap(), 0), list);
}
#[test]
fn an_empty_file_outlives_its_extent_header() {
    let mut f = made("bare");
    let node = inode_at(&mut f, 13);
    write(&mut f, node + 4, &[0; 4]).unwrap();
    write(&mut f, node + 28, &[0; 4]).unwrap();
    write(&mut f, node + 42, &[0; 2]).unwrap();
    write(&mut f, node + 46, &[0x90; 2]).unwrap();
    assert!(repair(&mut f).unwrap().modified);
    assert_eq!(read(&mut f, node + 26, 2).unwrap(), [1, 0]);
    assert_eq!(read(&mut f, node + 46, 2).unwrap(), [0; 2]);
    assert!(!repair(&mut f).unwrap().repaired);
}
#[test]
fn garbage_in_a_reserved_inode_does_not_stop_the_other_repairs() {
    let mut f = made("reserved");
    for n in [3, 4, 5, 6, 9, 10] {
        let node = inode_at(&mut f, n);
        write(&mut f, node, &[0xa5; 256]).unwrap();
    }
    let node = inode_at(&mut f, 13);
    write(&mut f, node + 26, &[7]).unwrap();
    assert!(repair(&mut f).unwrap().halted.is_none());
    assert_eq!(whole(&mut f), FILES.collect::<Vec<_>>());
    assert!(!repair(&mut f).unwrap().repaired);

    // Without data the number says what counts as garbage. Inode 5 can be a file.
    for (n, at, value, wrong) in [
        (9, 1, 0x80, true),
        (6, 1, 0x40, true),
        (5, 1, 0x40, true),
        (5, 1, 0x80, false),
        (3, 26, 1, true),
        (3, 1, 0x80, false),
        // Flags of a directory without case, of a value, and of an encrypted file.
        (6, 35, 0x40, true),
        (6, 34, 0x20, true),
        (6, 33, 0x08, false),
    ] {
        let node = inode_at(&mut f, n);
        // The checksum is right, so that nothing but the number is odd.
        let mut inode = vec![0; 256];
        inode[at] = value;
        let disk = Disk::open(&mut f, How::default()).unwrap();
        let sum = inode_sum(disk.seed, n, &inode);
        put(&mut inode, 0x7c, sum & 0xffff);
        write(&mut f, node, &inode).unwrap();
        assert_eq!(repair(&mut f).unwrap().repaired, wrong, "{n} {at} {value}");
        assert_eq!(read(&mut f, node + at, 1).unwrap()[0] == 0, wrong);
        write(&mut f, node, &[0; 256]).unwrap();
        repair(&mut f).unwrap();
    }

    // The kernel keeps a file for a boot loader in inode 5, and no name leads to it.
    let (from, to) = (inode_at(&mut f, 13), inode_at(&mut f, 5));
    let file = read(&mut f, from, 256).unwrap();
    let blocks = [28..32, 40..100].map(|part| file[part].to_vec());
    write(&mut f, to, &file).unwrap();
    write(&mut f, from + 28, &[0; 4]).unwrap();
    write(&mut f, from + 40, &[0; 60]).unwrap();
    repair(&mut f).unwrap();
    let kept = read(&mut f, to, 256).unwrap();
    assert_eq!([28..32, 40..100].map(|part| kept[part].to_vec()), blocks);
    assert!(!repair(&mut f).unwrap().repaired);
}
#[test]
fn what_a_superblock_says_of_its_features_can_be_wrong() {
    let mut f = made("features");
    let good = read(&mut f, 0, 4096 * BLOCK).unwrap();
    let [compat, incompat, restrict] = [92, 96, 100].map(|at| long(&good, BLOCK + at));
    let cases: [(&str, &[(usize, usize)], bool); 5] = [
        // The blocks for growth reach over the bitmaps, and a copy knows better.
        ("growth", &[(204, 300 << 16)], true),
        ("another volume", &[(104, 77), (0x108, 99)], false),
        (
            "no such inode",
            &[(92, compat | ORPHAN_FILE), (0x280, 1 << 23)],
            true,
        ),
        ("no feature", &[(0x280, 1 << 23)], true),
        (
            "seed",
            &[(96, incompat | SEED), (100, restrict & !METADATA_SUMS)],
            true,
        ),
    ];
    for (name, changes, sealed) in cases {
        write(&mut f, 0, &good).unwrap();
        let mut sb = good[BLOCK..2 * BLOCK].to_vec();
        changes
            .iter()
            .for_each(|&(at, value)| put32(&mut sb, at, value));
        match sealed {
            true => put_superblock(&mut f, 1, sb),
            false => write(&mut f, BLOCK, &sb).unwrap(),
        }
        assert!(repair(&mut f).unwrap().halted.is_none(), "{name}");
        assert!(!repair(&mut f).unwrap().repaired, "{name}");
        assert_eq!(whole(&mut f), FILES.collect::<Vec<_>>(), "{name}");
        let now = read(&mut f, BLOCK, BLOCK).unwrap();
        assert_eq!(
            [long(&now, 92), long(&now, 96)],
            [compat, incompat],
            "{name}"
        );
        assert_eq!(word(&now, 206), word(&good, BLOCK + 206), "{name}");
    }
}
#[test]
fn an_extent_behind_the_end_of_its_file_takes_no_blocks() {
    let mut f = made("behind");
    let (node, unused) = (inode_at(&mut f, 14), inode_at(&mut f, 24));
    for (at, value) in [(52, 1_000_000u32), (56, 24_000)] {
        write(&mut f, node + at, &value.to_le_bytes()).unwrap();
    }
    let mut sb = read(&mut f, BLOCK, BLOCK).unwrap();
    for at in [0x2c, 0x30, 0x108] {
        put32(&mut sb, at, 1_700_000_000);
    }
    put_superblock(&mut f, 1, sb);
    // The next one in a chain of deleted files that there is not.
    write(&mut f, unused, &[0; 256]).unwrap();
    write(&mut f, unused + 20, &[5]).unwrap();
    assert!(repair(&mut f).unwrap().halted.is_none());
    assert!(!repair(&mut f).unwrap().repaired);
    assert_eq!(read(&mut f, unused + 20, 1).unwrap(), [0]);
    let others: Vec<_> = FILES.filter(|n| ![14, 24].contains(n)).collect();
    assert_eq!(whole(&mut f), others);
}
#[test]
fn a_new_journal_leaves_no_device_for_one() {
    let mut f = made("device");
    write(&mut f, 1024 + 0xe0, &[0, 0, 0, 0, 1, 8, 0, 0]).unwrap();
    assert!(repair(&mut f).unwrap().modified);
    assert_eq!(
        read(&mut f, 1024 + 0xe0, 8).unwrap(),
        [8, 0, 0, 0, 0, 0, 0, 0]
    );
}
#[test]
fn a_directory_can_lead_up_to_an_impossible_inode() {
    let mut f = made("up");
    let names = [(FOLDER, ".", 2), (0x7fff_ffff, "zz", 2)];
    let names: Vec<_> = names
        .map(|(n, name, kind)| (n, name.to_string(), kind))
        .into();
    write(&mut f, place(FOLDER) * BLOCK, &page(&names)).unwrap();
    assert!(repair(&mut f).unwrap().modified);
    assert!(!repair(&mut f).unwrap().repaired);
}

#[test]
fn files_that_share_a_block_get_copies_or_stay() {
    let mut f = made("share");
    // File 13 has extents, and 15 has pointers. Both lead to file 14.
    for (n, at) in [(13, 60), (15, 40)] {
        let node = inode_at(&mut f, n);
        write(&mut f, node + at, &(place(14) as u32).to_le_bytes()).unwrap();
    }
    let shared = read(&mut f, 0, 4096 * BLOCK).unwrap();
    assert!(repair(&mut f).unwrap().modified);
    assert!(!repair(&mut f).unwrap().repaired);
    let rest: Vec<usize> = FILES.filter(|n| ![13, 15].contains(n)).collect();
    assert_eq!(whole(&mut f), rest);
    let disk = Disk::open(&mut f, How::default()).unwrap();
    let mut places = Vec::new();
    for n in [13, 14, 15] {
        let inode = disk.inode(&mut f, n).unwrap();
        let first = disk.map(&mut f, n, &inode).unwrap()[0].block;
        assert_eq!(
            read(&mut f, first * BLOCK, BLOCK).unwrap(),
            data(14)[..BLOCK]
        );
        places.push(first);
    }
    places.sort_unstable();
    places.dedup();
    assert_eq!(places.len(), 3);
    // Another file has all blocks that are free.
    write(&mut f, 0, &shared).unwrap();
    let disk = Disk::open(&mut f, How::default()).unwrap();
    // And those that the two do not lead to any more, and its own.
    let mut free = vec![place(13), place(13) + 1, place(15), place(24)];
    for g in 0..disk.count {
        let group = disk.group(&mut f, g).unwrap();
        let map = disk.block_map(&mut f, g, &group).unwrap();
        let span = disk.span(g);
        free.extend(span.clone().filter(|b| {
            let i = b - span.start;
            map[i / 8] >> (i % 8) & 1 == 0
        }));
    }
    let node = inode_at(&mut f, 24);
    let first = free[0];
    let mut list = vec![0; BLOCK];
    let mut lists = vec![0; BLOCK];
    let mut inode = vec![0; 256];
    put(&mut inode, 0, 0o100644);
    put(&mut inode, 26, 1);
    put(&mut inode, 128, 32);
    // A list of lists, each of which stands where it leads to nothing else.
    put32(&mut inode, 40 + 13 * 4, first);
    put32(&mut inode, 28, free.len() * 2);
    let mut rest = free[1..].chunks(257);
    for (i, part) in rest.by_ref().enumerate() {
        put32(&mut lists, i * 4, part[0]);
        list.fill(0);
        for (k, &b) in part[1..].iter().enumerate() {
            put32(&mut list, k * 4, b);
        }
        write(&mut f, part[0] * BLOCK, &list).unwrap();
        put32(&mut inode, 4, (12 + 256 + i * 256 + part.len() - 1) * BLOCK);
    }
    write(&mut f, first * BLOCK, &lists).unwrap();
    write(&mut f, node, &inode).unwrap();
    let before = read(&mut f, 0, 4096 * BLOCK).unwrap();
    let mut said = String::new();
    let result = check(&mut f, asks(Mode::Yes), |_, event| {
        if let Event::Line(text) = event {
            said += text;
        }
        Ok(true)
    });
    assert!(result.unwrap().errors);
    assert!(said.contains("so nothing is changed."), "{said}");
    let mut after = read(&mut f, 0, 4096 * BLOCK).unwrap();
    // The superblock keeps that errors were left, and when that was seen.
    after[BLOCK..2 * BLOCK].copy_from_slice(&before[BLOCK..2 * BLOCK]);
    assert!(after == before);
}

#[test]
fn files_outlive_another_size_of_their_volume() {
    let mut f = made("size");
    // The inode of a file in the folder is one of the last.
    renumber(&mut f, 128);
    let least = estimate(&Disk::open(&mut f, How::default()).unwrap());
    // Below where the files are, longer than its room for more groups, and back.
    for blocks in [least, 1 << 20, 4096] {
        assert_ne!(resized(&mut f, blocks, None), 128);
    }
}
#[test]
fn a_bitmap_past_the_new_end_comes_along() {
    let mut f = made("maps");
    // On an array the bitmaps of new groups lie far behind their inodes.
    resized(&mut f, 8192, Some(100));
    let ipg = Disk::open(&mut f, How::default()).unwrap().ipg;
    renumber(&mut f, 5 * ipg + 1);
    let disk = Disk::open(&mut f, How::default()).unwrap();
    let group = disk.group(&mut f, 5).unwrap();
    assert!(!group.says(INODES_UNUSED) && group.inode_map > group.table + 400);
    assert_eq!(resized(&mut f, group.inode_map - 100, None), 5 * ipg + 1);
}
/// Give the first file of the folder another inode.
fn renumber(f: &mut File, to: usize) {
    let n = FOLDER + 1;
    let [from, at] = [n, to].map(|n| inode_at(f, n));
    let inode = read(f, from, 256).unwrap();
    write(f, at, &inode).unwrap();
    write(f, from, &[0; 256]).unwrap();
    let mut names = vec![(FOLDER, ".".to_string(), 2), (2, "..".into(), 2)];
    names.push((to, name(n), 1));
    let others = FILES.filter(|other| other % 2 == 1 && *other != n);
    names.extend(others.map(|other| (other, name(other), 1)));
    write(f, place(FOLDER) * BLOCK, &page(&names)).unwrap();
    repair(f).unwrap();
}
/// Resize a volume and compare its files. The answer is the inode of the first one
/// in the folder.
fn resized(f: &mut File, blocks: usize, stride: Option<usize>) -> usize {
    let n = FOLDER + 1;
    let shape = Shape {
        blocks,
        ..Shape::of(&Disk::open(f, How::default()).unwrap())
    };
    let order = Order {
        shape,
        trusted: true,
        any: false,
        stride,
        time: 1_700_000_000,
        bars: false,
        title: b"",
        log: None,
    };
    resize(f, order, &mut io::sink()).unwrap();
    assert!(!repair(f).unwrap().repaired);
    assert_eq!(f.metadata().unwrap().len() as usize, blocks * BLOCK);
    let disk = Disk::open(f, How::default()).unwrap();
    assert_eq!(disk.blocks, blocks);
    let now = disk.find(f, FOLDER, name(n).as_bytes()).unwrap().unwrap();
    let inode = disk.inode(f, now).unwrap();
    let at = disk.map(f, n, &inode).unwrap()[0].block;
    assert_eq!(read(f, at * BLOCK, data(n).len()).unwrap(), data(n));
    let others = |all: Vec<usize>| all.into_iter().filter(|&other| other != n);
    assert!(others(whole(f)).eq(others(FILES.collect())));
    now
}

/// Have the superblock lead to the copy of a change that nobody began. All its checksums are
/// right, and something else is wrong: its runs lie on what is in use, are too many, too long,
/// or the same twice, or the shape or the numbers in it cannot be. Descriptors of 64 bytes can
/// name any table of inodes for a group past the first.
fn forge(f: &mut File, chance: &mut Chance, good: &[u8]) -> String {
    let old = &good[BLOCK..2 * BLOCK];
    let mut new = old.to_vec();
    let mut parts = Vec::new();
    let mut numbers = 0;
    let stage = [OLD, BACKED, NEW][chance.below(3)];
    let kind = chance.below(3);
    if kind == 0 {
        put32(&mut new, 96, long(old, 96) | WIDE);
        put(&mut new, 0xfe, 64);
        let mut table = vec![0; BLOCK];
        for g in 0..4 {
            table[g * 64..][..32].copy_from_slice(&good[2 * BLOCK + g * 32..][..32]);
            if g > 0 && chance.below(2) == 0 {
                put32(&mut table, g * 64 + 8, g * 1024 + 300 + chance.below(500));
            }
            let sum = crate::crc::group_sum(seed_of(&new), g, &table[g * 64..][..64]);
            put(&mut table, g * 64 + 30, sum);
        }
        parts.push(table);
    } else if kind == 1 {
        put(&mut new, 88, [128, 512, 1024][chance.below(3)]);
        let mut table = good[2 * BLOCK..3 * BLOCK].to_vec();
        for _ in 0..chance.below(4) {
            put32(&mut table, chance.below(12) * 4, chance.below(4096));
        }
        parts.push(table);
    } else {
        numbers = 1 + chance.below(200);
        let mut list: Vec<u8> = Vec::new();
        for i in 0..numbers {
            // Some of them are files, and some of those get the number of another one.
            let pair = match chance.below(3) {
                0 => [13 + chance.below(12), 13 + chance.below(12)],
                1 => [100 + i, 13 + chance.below(80)],
                _ => [chance.below(300), chance.below(300)],
            };
            list.extend(pair.iter().flat_map(|&n| (n as u32).to_le_bytes()));
        }
        list.resize(list.len().next_multiple_of(BLOCK), 0);
        parts.extend(list.chunks_exact(BLOCK).map(<[u8]>::to_vec));
    }
    let sum = superblock_sum(&new);
    put32(&mut new, 1020, sum);
    parts.insert(0, new);
    // Nothing has these blocks.
    let mut runs = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        let at = 2850 + 3 * i;
        write(f, at * BLOCK, part).unwrap();
        runs.push(at..at + 1);
    }
    let i = chance.below(runs.len());
    match chance.below(7) {
        // What is there already is the copy.
        0 => runs[i] = Some(1 + chance.below(4000)).map(|at| at..at + 1).unwrap(),
        1 => runs[i].end += chance.below(5000),
        2 => runs.push(runs[i].clone()),
        3 => runs.extend(vec![2900..2901; 40]),
        4 => runs[i] = 1 << 40..(1 << 40) + 1,
        5 => numbers = numbers * 100_000 + 7,
        _ => {}
    }
    let mut copy = Vec::new();
    for run in &runs {
        copy.extend(read(f, run.start * BLOCK, run.len() * BLOCK).unwrap_or_default());
    }
    let mut sb = marked(old, &copy, &runs, numbers, stage);
    put(&mut sb, 56, 0);
    write(f, BLOCK, &sb).unwrap();
    format!("{numbers} numbers in {runs:?} at {stage}")
}

#[test]
fn what_random_damage_does_not_hit_stays_whole() {
    let mut f = made("chance");
    let good = read(&mut f, 0, 4096 * BLOCK).unwrap();
    let table = inode_at(&mut f, 1);
    let journal = {
        let disk = Disk::open(&mut f, How::default()).unwrap();
        let inode = disk.inode(&mut f, 8).unwrap();
        disk.map(&mut f, 8, &inode).unwrap()[0].block
    };
    let root = long(&good, table + 256 + 40 + 20);
    // Those from 2000 on also have a mark that somebody made up.
    for seed in (1..=320).chain([1510]).chain(2000..2400) {
        let mut chance = Chance(u64::wrapping_mul(seed, 0x9e37_79b9_7f4a_7c15));
        write(&mut f, 0, &good).unwrap();
        let mut hit = Vec::new();
        let mut told = Vec::new();
        for _ in 0..1 + seed % 2 {
            let kind = chance.below(9);
            let (at, bytes) = match kind {
                0 | 1 => {
                    // A field of an inode, or all of it.
                    let n = [2, 7, 8, 11, 12, 13, 14, 15, 16][chance.below(9)];
                    hit.push(n);
                    let (at, len) = if chance.below(4) == 0 {
                        (0, 256)
                    } else {
                        (chance.below(32) * 4, 4)
                    };
                    (table + (n - 1) * 256 + at, chance.bytes(len))
                }
                2 => {
                    // Blocks that another file has.
                    let n = 13 + chance.below(6);
                    hit.push(n);
                    let to = place(FOLDER + chance.below(12)) as u32;
                    let at = if n % 3 == 0 { 40 } else { 60 };
                    (table + (n - 1) * 256 + at, to.to_le_bytes().to_vec())
                }
                3 | 4 => {
                    // A folder, in part or as a whole.
                    let b = [root, place(FOLDER)][chance.below(2)];
                    match chance.below(3) {
                        0 => (b * BLOCK, chance.bytes(BLOCK)),
                        1 => (b * BLOCK + chance.below(12) * 4, chance.bytes(4)),
                        _ => (b * BLOCK + chance.below(1020), chance.bytes(4)),
                    }
                }
                5 => match chance.below(2) {
                    0 => (BLOCK, chance.bytes(BLOCK)),
                    _ => (BLOCK + chance.below(160) * 4, chance.bytes(4)),
                },
                6 => (2 * BLOCK + chance.below(4) * 32, chance.bytes(32)),
                7 => (journal * BLOCK, chance.bytes(64)),
                _ => {
                    let map = long(&good, 2 * BLOCK + chance.below(4) * 32);
                    (map * BLOCK, chance.bytes(BLOCK))
                }
            };
            told.push((kind, at, bytes[..4].to_vec()));
            write(&mut f, at, &bytes).unwrap();
            // How large a group is says where the copies of the superblock stand.
            write(&mut f, BLOCK + 24, &good[BLOCK + 24..BLOCK + 36]).unwrap();
        }
        let mark = (seed >= 2000).then(|| forge(&mut f, &mut chance, &good));
        repair(&mut f).unwrap_or_else(|e| panic!("{seed} {told:x?} {mark:?}: {e}"));
        let kept = whole(&mut f);
        let lost: Vec<usize> = FILES
            .filter(|n| !kept.contains(n) && !hit.contains(n))
            .collect();
        assert!(lost.is_empty(), "{seed} {told:x?} {mark:?} loses {lost:?}");
        let again = repair(&mut f).unwrap_or_else(|e| panic!("{seed} {told:x?}: {e}"));
        assert!(!again.repaired, "{seed} {told:x?}");
    }
}
#[test]
fn a_link_without_its_target_is_none() {
    // The name says that it is a link. Its type is damaged, and it says that it is encrypted and
    // holds its content itself, but the part that does not fit in the inode is missing.
    let format = Format {
        inode: 256,
        incompat: FILETYPE,
        ..Format::default()
    };
    let mut f = image("link-without-target", format);
    let root = inode_at(&mut f, 2);
    let top = long(&read(&mut f, root + 40, 4).unwrap(), 0);
    let names = [(2, ".".to_string(), 2), (2, "..".into(), 2)];
    let more = [(11, "lost+found".into(), 2), (12, "link".into(), 7)];
    let mut block = page(&[names, more].concat());
    block.truncate(BLOCK - 12);
    put(&mut block, 48, BLOCK - 44);
    block.resize(BLOCK, 0);
    write(&mut f, top * BLOCK, &block).unwrap();
    let mut inode = vec![0; 256];
    put(&mut inode, 0, 0o176400);
    put32(&mut inode, 4, 200);
    put(&mut inode, 26, 1);
    put32(&mut inode, 32, ENCRYPTED | INLINE);
    let place = inode_at(&mut f, 12);
    write(&mut f, place, &inode).unwrap();
    repair(&mut f).unwrap();
    assert!(check(&mut f, asks(Mode::Read), |_, _| Ok(false)).is_ok_and(|report| !report.errors));
}
#[test]
fn the_inode_of_the_bad_blocks_has_no_owner() {
    for at in [2, 24, 104] {
        let mut f = image("bad-blocks-owner", Format::default());
        let place = inode_at(&mut f, 1);
        write(&mut f, place + at, &[1]).unwrap();
        let look = |f: &mut _| check(f, asks(Mode::Read), |_, _| Ok(false));
        assert!(look(&mut f).is_ok_and(|report| report.errors), "{at}");
        repair(&mut f).unwrap();
        assert!(look(&mut f).is_ok_and(|report| !report.errors), "{at}");
    }
}
