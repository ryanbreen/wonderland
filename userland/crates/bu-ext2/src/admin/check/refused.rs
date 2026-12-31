//! What is refused before anything is written, and what a damaged volume must not do.
use super::super::layout::*;
use super::super::*;
use super::cuts::{cases, made, Case, Folder, Image};
use super::journal::MAGIC;
use super::switch::{is_marked, marked, parts, pending, Lead, BACKED, NEW, OLD};
use super::tests::{asks, repair};
use super::{check, Event, Halt, Mode, Request};
use crate::features::CLUSTERS;
use crate::tape::{record, Event as Step};
use crate::{Format, Ground, Medium};
use bu_uuid::Uuid;

/// The volume, the journal, and two others.
const OWN: [u8; 16] = [1; 16];
const LOG: [u8; 16] = [2; 16];
const OTHER: [u8; 16] = [3; 16];

fn make(name: &str, options: Format) -> Image {
    let mut image = Image::new(name);
    image
        .f
        .set_len((options.blocks * options.size) as u64)
        .unwrap();
    let mut ground = Ground::fresh(&mut image.f);
    ground.medium = Medium::Fresh;
    options.plan().unwrap().write(ground).unwrap();
    image
}
/// Run a tool with words around the name of the image. The answer is why it ended, if not well.
fn tool(name: &str, image: &Image, first: &[&str], last: &[&str]) -> Option<String> {
    let place = image.path.clone().into_os_string();
    let args: Vec<_> = first.iter().map(OsString::from).chain([place]).collect();
    let args: Vec<_> = args
        .into_iter()
        .chain(last.iter().map(OsString::from))
        .collect();
    let e = run(name, "", &args, &mut io::sink()).err()?;
    let said = e.get_ref().and_then(|e| e.downcast_ref::<Reported>());
    Some(said.map_or(e.to_string(), |said| {
        String::from_utf8_lossy(&said.text).into_owned()
    }))
}
/// Write a superblock with its checksum.
fn seal(image: &mut Image, mut sb: Vec<u8>) {
    let sum = crate::crc::crc32c(u32::MAX, &sb[..1020]);
    put32(&mut sb, 1020, sum as usize);
    write(&mut image.f, 1024, &sb).unwrap();
}
/// The inode that each name leads to.
fn numbers(f: &mut File) -> BTreeMap<Vec<u8>, usize> {
    let disk = Disk::open(f, How::default()).unwrap();
    let mut found = BTreeMap::new();
    let mut open = vec![(2, Vec::new())];
    while let Some((n, path)) = open.pop() {
        for entry in disk.entries(f, n, false).unwrap() {
            if entry.inode == 0 || matches!(&entry.name[..], b"." | b"..") {
                continue;
            }
            let path = [&path[..], b"/", &entry.name].concat();
            let inode = disk.inode(f, entry.inode).unwrap();
            if files::is_directory(&inode) {
                open.push((entry.inode, path.clone()));
            }
            found.insert(path, entry.inode);
        }
    }
    found
}

/// A journal with one change for block 4000, and one before it for the superblock of a volume.
fn log_of(users: &[[u8; 16]], logged: Option<[u8; 16]>, volume: &mut Image) -> Image {
    let device = Format {
        blocks: 2048,
        incompat: JOURNAL_DEVICE,
        uuid: Uuid(LOG),
        ..Format::default()
    };
    let log = make("log", device);
    let mut apart = Apart::open(&log.path, 1024).unwrap();
    apart.set_users(users).unwrap();
    let words = |block: usize, at: usize, words: &[u32]| {
        let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_be_bytes()).collect();
        log.f
            .write_all_at(&bytes, (block * 1024 + at) as u64)
            .unwrap();
    };
    let magic = MAGIC as u32;
    words(2, 24, &[1, 3]);
    let mut at = 3;
    if let Some(uuid) = logged {
        let mut sb = read(&mut volume.f, 1024, 1024).unwrap();
        sb[104..120].copy_from_slice(&uuid);
        words(at, 0, &[magic, 1, 1, 1, 8 | 2]);
        volume_block(&log, at + 1, &sb);
        // The same comes again, as it is.
        sb[104..120].copy_from_slice(&OWN);
        words(at + 2, 0, &[magic, 2, 1, 0]);
        words(at + 3, 0, &[magic, 1, 2, 1, 8 | 2]);
        volume_block(&log, at + 4, &sb);
        words(at + 5, 0, &[magic, 2, 2, 0]);
        at += 6;
    }
    let number = if logged.is_some() { 3 } else { 1 };
    words(at, 0, &[magic, 1, number, 4000, 8 | 2]);
    volume_block(&log, at + 1, &[b'l'; 1024]);
    words(at + 2, 0, &[magic, 2, number, 0]);
    log
}
fn volume_block(log: &Image, block: usize, data: &[u8]) {
    log.f.write_all_at(data, block as u64 * 1024).unwrap();
}

#[test]
fn a_journal_apart_is_only_for_the_volume_that_it_is_from() {
    let mut volume = make(
        "with-log",
        Format {
            blocks: 4096,
            count: Some(128),
            compat: JOURNAL,
            uuid: Uuid(OWN),
            apart: Some((LOG, 0)),
            ..Format::default()
        },
    );
    // It has to be replayed.
    write(&mut volume.f, 1024 + 96, &[2 | 4]).unwrap();
    let good = volume.bytes();
    let look = |f: &mut File, log: &Image, mode| {
        let mut said = String::new();
        let request = Request {
            journal: Some(log.path.clone()),
            ..asks(mode)
        };
        let report = check(f, request, |_, event| {
            if let Event::Told(text) = event {
                said.push_str(text);
            }
            Ok(true)
        });
        (report.unwrap().halted, said)
    };
    let (own, other) = (Uuid(OWN).to_string(), Uuid(OTHER).to_string());
    for (users, logged, names) in [
        (&[OTHER][..], None, vec![&other]),
        (&[OWN, OTHER], None, vec![&own, &other]),
        (&[], None, vec![]),
        (&[OWN], Some(OTHER), vec![&other]),
    ] {
        let mut log = log_of(users, logged, &mut volume);
        let before = log.bytes();
        for mode in [Mode::Yes, Mode::Preen, Mode::Ask, Mode::Read] {
            if mode == Mode::Read && logged.is_some() {
                // It is not read then.
                continue;
            }
            let (halted, said) = look(&mut volume.f, &log, mode);
            assert_eq!(halted, Some(Halt::Elsewhere), "{users:?}");
            assert!(names.iter().all(|name| said.contains(*name)), "{said}");
            assert!(volume.bytes() == good, "{users:?}: the volume changed");
            assert!(log.bytes() == before, "{users:?}: the journal changed");
        }
    }
    // The first version of the superblock has no list of users, whatever lies there.
    let mut log = log_of(&[OWN], Some(OWN), &mut volume);
    write(&mut log.f, 2048 + 4, &[0, 0, 0, 3]).unwrap();
    let before = log.bytes();
    for mode in [Mode::Yes, Mode::Read] {
        let (halted, said) = look(&mut volume.f, &log, mode);
        assert_eq!(halted, Some(Halt::Elsewhere));
        assert!(said.contains("first version"), "{said}");
    }
    let why = Apart::open(&log.path, 1024).err().unwrap().to_string();
    assert!(why.contains("first version"), "{why}");
    assert!(volume.bytes() == good && log.bytes() == before);
    // The volume has a new UUID, and the list of the journal does not know it yet.
    for (said_before, is_own) in [(&[OTHER][..], true), (&[], true), (&[OTHER, LOG], false)] {
        volume.hold(&good);
        let mut log = log_of(said_before, None, &mut volume);
        Apart::open(&log.path, 1024)
            .and_then(|mut log| log.announce(&OTHER, &OWN))
            .unwrap();
        let before = log.bytes();
        let (halted, said) = look(&mut volume.f, &log, Mode::Read);
        assert_eq!(halted.is_none(), is_own, "{said}");
        assert!(log.bytes() == before);
        if is_own {
            // The next change of the UUID keeps the one that the volume has now.
            let third = [9; 16];
            let mut other = Apart::open(&log.path, 1024).unwrap();
            other.announce(&OWN, &third).unwrap();
            assert_eq!(other.users(), [OWN]);
            assert_eq!(
                (other.users_for(&OWN), other.users_for(&third)),
                (vec![OWN], vec![third])
            );
            log.hold(&before);
            // With an undo file for the volume, nothing is written to the other device.
            let kept = Image::new("undo");
            fs::remove_file(&kept.path).unwrap();
            let place = [&kept.path, &volume.path].map(|path| path.as_os_str());
            let mut undo = Undo::begin("e2fsck", place[0], place[1], &mut io::sink()).unwrap();
            let request = Request {
                journal: Some(log.path.clone()),
                log: Some(&mut undo),
                ..asks(Mode::Yes)
            };
            let report = check(&mut volume.f, request, |_, _| Ok(true)).unwrap();
            assert!(report.halted.is_none() || report.halted == Some(Halt::Journal));
            assert!(log.bytes() == before);
            volume.hold(&good);
        }
        let (halted, said) = look(&mut volume.f, &log, Mode::Yes);
        assert_eq!(halted.is_none(), is_own, "{said}");
        let users = Apart::open(&log.path, 1024).unwrap().users();
        assert_eq!(users, if is_own { &[OWN][..] } else { said_before });
    }
    volume.hold(&good);
    // Its own is replayed.
    let mut log = log_of(&[OWN], Some(OWN), &mut volume);
    let (halted, said) = look(&mut volume.f, &log, Mode::Yes);
    assert!(halted.is_none(), "{said}");
    assert_eq!(
        read(&mut volume.f, 4000 * 1024, 1024).unwrap(),
        [b'l'; 1024]
    );
    assert!(Apart::open(&log.path, 1024).unwrap().is_empty());
    assert_eq!(Apart::open(&log.path, 1024).unwrap().users(), [OWN]);
    assert!(log.bytes().len() == 2048 * 1024);
}

/// Whoever makes an image can give a mark the right checksums. One with a wrong part leads
/// nowhere.
#[test]
fn each_part_of_a_mark_counts() {
    let folder = Folder::new();
    let case = cases()
        .into_iter()
        .find(|case| case.name == "less-orphans")
        .unwrap();
    let mut image = Image::new("mark");
    made(&case, &folder, &mut image);
    let mut good = image.bytes();
    let (done, steps) = record(|| tool("resize2fs", &image, &["-f"], &["2048"]));
    assert_eq!(done, None);
    // The disk at the moment when the mark counts.
    for step in steps {
        if let Step::Write(at, data) = step {
            good[at..at + data.len()].copy_from_slice(&data);
        }
        if is_marked(&good[1024..2048]) {
            break;
        }
    }
    let mut sb = good[1024..2048].to_vec();
    put(&mut sb, 56, 0xef53);
    let (runs, numbers) = parts(&sb);
    let blocks: Vec<_> = runs.iter().cloned().flatten().collect();
    let old = Disk::of(sb.clone(), How::default()).unwrap();
    let list = good[blocks[1] * 1024..][..1024].to_vec();
    let bitmap = long(&good, 2048);
    let pair = |i: usize, value: usize| {
        let mut list = list.clone();
        put32(&mut list, i * 4, value);
        list
    };
    let to = long(&list, 4);
    assert!(numbers > 1 && blocks.len() == 2, "{numbers} in {runs:?}");
    for (what, at, list, numbers, counts) in [
        ("as it was", blocks[1], list.clone(), numbers, true),
        ("on a bitmap", bitmap, list.clone(), numbers, false),
        (
            "on its own first block",
            blocks[0],
            list.clone(),
            numbers,
            false,
        ),
        ("past the end", old.blocks, list.clone(), numbers, false),
        ("over another file", blocks[1], pair(1, 13), numbers, false),
        ("one number for two", blocks[1], pair(3, to), numbers, false),
        ("a file that stays", blocks[1], pair(0, 13), numbers, false),
        ("no inode", blocks[1], pair(0, 1 << 20), numbers, false),
        ("too few blocks", blocks[1], list.clone(), 200, false),
        ("no numbers", blocks[1], list.clone(), 0, false),
    ] {
        let mut bytes = good.clone();
        let runs = [blocks[0]..blocks[0] + 1, at..at + 1];
        let copy = [&good[blocks[0] * 1024..][..1024], &list].concat();
        if at * 1024 < bytes.len() {
            bytes[at * 1024..][..1024].copy_from_slice(&list);
        }
        let mut sb = marked(&sb, &copy, &runs, numbers, OLD);
        put(&mut sb, 56, 0);
        bytes[1024..2048].copy_from_slice(&sb);
        image.hold(&bytes);
        // The old form is there all the same.
        match pending(&mut image.f).unwrap() {
            Lead::Copy(_) => assert!(counts, "{what}"),
            Lead::Old(_) => assert!(!counts, "{what}"),
            _ => panic!("{what}: the mark is not seen"),
        }
    }
    // The volume was mounted since then.
    let mut later = good.clone();
    later[1024 + 44] ^= 1;
    image.hold(&later);
    assert!(matches!(pending(&mut image.f).unwrap(), Lead::Nowhere));
}

/// A mark can say that the inodes of a group are where nothing is, with all checksums right.
/// The descriptors that are there say something else, and count.
#[test]
fn a_mark_cannot_take_a_group_from_its_inodes() {
    let folder = Folder::new();
    for name in ["wider", "narrower", "wider-meta", "inodes", "inodes-sums"] {
        let case = cases().into_iter().find(|case| case.name == name).unwrap();
        let mut image = Image::new("lead");
        let before = made(&case, &folder, &mut image);
        let mut good = image.bytes();
        let first: &[&str] = match name {
            "wider" | "wider-meta" => &["-b"],
            "narrower" => &["-s"],
            _ => &["-I", "256"],
        };
        let program = if first.len() == 1 {
            "resize2fs"
        } else {
            "tune2fs"
        };
        let (done, steps) = record(|| tool(program, &image, first, &[]));
        assert_eq!(done, None);
        for step in steps {
            if let Step::Write(at, data) = step {
                good[at..at + data.len()].copy_from_slice(&data);
            }
            if is_marked(&good[1024..2048]) {
                break;
            }
        }
        let mut sb = good[1024..2048].to_vec();
        put(&mut sb, 56, 0xef53);
        let (runs, _) = parts(&sb);
        let blocks: Vec<_> = runs.iter().cloned().flatten().collect();
        let mut copy: Vec<u8> = Vec::new();
        for at in &blocks {
            copy.extend(&good[at * 1024..][..1024]);
        }
        let new = Disk::of(copy[..1024].to_vec(), How::default()).unwrap();
        let mut lost = 0;
        for g in 0..new.count {
            // Where no file is, and nothing of the volume.
            image.hold(&good);
            let own = new.described(g, &copy[1024 + g * new.desc..][..new.desc]);
            let map = new.block_map(&mut image.f, g, &own);
            let Ok(map) = map.or_else(|_| read(&mut image.f, own.block_map * 1024, 1024)) else {
                continue;
            };
            let span = new.span(g);
            let is_free = |at: usize| {
                (at..at + new.table).all(|at| {
                    let i = at - span.start;
                    map[i / 8] >> (i % 8) & 1 == 0 && !blocks.contains(&at)
                })
            };
            let ends = span.end.saturating_sub(new.table);
            let Some(to) = (span.start..ends).find(|&at| is_free(at)) else {
                continue;
            };
            for stage in [OLD, BACKED, NEW] {
                let mut bytes = good.clone();
                let mut copy = copy.clone();
                let d = &mut copy[1024 + g * new.desc..][..new.desc];
                put32(d, 8, to);
                if let Some(sum) = new.group_sum(g, d) {
                    put(d, 30, sum);
                }
                for (at, block) in blocks.iter().zip(copy.chunks_exact(1024)) {
                    bytes[at * 1024..][..1024].copy_from_slice(block);
                }
                bytes[to * 1024..(to + new.table) * 1024].fill(0);
                let mut sb = marked(&sb, &copy, &runs, 0, stage);
                put(&mut sb, 56, 0);
                bytes[1024..2048].copy_from_slice(&sb);
                image.hold(&bytes);
                // Of a group without files, both tables can be empty.
                lost += usize::from(!matches!(pending(&mut image.f).unwrap(), Lead::Copy(_)));
                if let Err(text) = image.whole(&before) {
                    panic!("{name}, group {g} at {stage}: {text}");
                }
            }
        }
        assert!(lost > 3, "{name}: {lost} marks were refused");
    }
}

#[test]
fn stable_inodes_keep_their_numbers() {
    let folder = Folder::new();
    let mut case: Case = cases()
        .into_iter()
        .find(|case| case.name == "less-orphans")
        .unwrap();
    case.format.compat |= STABLE_INODES;
    let mut image = Image::new("stable");
    made(&case, &folder, &mut image);
    let (before, all) = (image.bytes(), numbers(&mut image.f));
    let why = tool("resize2fs", &image, &["-f"], &["2048"]).expect("it needs other numbers");
    assert!(why.contains("stable_inodes"), "{why}");
    assert!(image.bytes() == before);
    assert_eq!(tool("resize2fs", &image, &["-M"], &[]), None);
    assert!(numbers(&mut image.f) == all);
    assert!(!repair(&mut image.f).unwrap().repaired);
    // The least size is the one with the last inode in use.
    let blocks = Disk::open(&mut image.f, How::default()).unwrap().blocks;
    let less = (blocks - 1).to_string();
    let before = image.bytes();
    if tool("resize2fs", &image, &["-f"], &[&less]).is_some() {
        assert!(image.bytes() == before);
    }
    assert!(numbers(&mut image.f) == all);
    // Without the feature, the same volume gets smaller.
    case.format.compat &= !STABLE_INODES;
    let mut image = Image::new("unstable");
    made(&case, &folder, &mut image);
    let all = numbers(&mut image.f);
    assert_eq!(tool("resize2fs", &image, &["-f"], &["2048"]), None);
    assert!(numbers(&mut image.f) != all);
}

/// Descriptors of 32 bytes count with 16 bits, and a group with blocks of 8 KiB can have 65536.
#[test]
fn counts_that_do_not_fit_keep_long_descriptors() {
    let options = Format {
        size: 8192,
        inode: 256,
        blocks: 4000,
        count: Some(512),
        incompat: FILETYPE | EXTENTS | WIDE,
        restrict: SPARSE | METADATA_SUMS,
        ..Format::default()
    };
    for (per, fits) in [(65536, false), (65528, true)] {
        let mut image = make("counts", options.clone());
        // Ours makes no group above 65528 blocks, and others do.
        let mut sb = read(&mut image.f, 1024, 1024).unwrap();
        put32(&mut sb, 32, per);
        put32(&mut sb, 36, per);
        seal(&mut image, sb);
        // The checksum of the bitmap is over one more byte then.
        repair(&mut image.f).unwrap();
        assert!(!repair(&mut image.f).unwrap().repaired);
        let before = image.bytes();
        let why = tool("resize2fs", &image, &["-s"], &[]);
        assert_eq!(why.is_none(), fits, "{why:?}");
        assert_eq!(image.bytes() == before, !fits);
    }
}

#[test]
fn quotas_of_a_volume_in_use_stop_a_resize_before_it() {
    let folder = Folder::new();
    let case = cases()
        .into_iter()
        .find(|case| case.name == "smaller-new")
        .unwrap();
    let mut image = Image::new("unclean");
    made(&case, &folder, &mut image);
    let mut sb = read(&mut image.f, 1024, 1024).unwrap();
    sb[58] &= !1;
    seal(&mut image, sb);
    let before = image.bytes();
    assert!(tool("resize2fs", &image, &["-f"], &["3000"]).is_some());
    assert!(image.bytes() == before);
}

/// Numbers in descriptors that no feature speaks of, and the checksum of an inode that is kept
/// for later, which other programs look at.
#[test]
fn what_nothing_uses_is_right_as_well() {
    let case = |sums| Format {
        blocks: 4096,
        count: Some(128),
        inode: 256,
        restrict: SPARSE | if sums { METADATA_SUMS } else { 0 },
        ..Format::default()
    };
    for (sums, wanted) in [
        (false, "without feature set"),
        (true, "does not match inode"),
    ] {
        let mut image = make("unused", case(sums));
        let disk = Disk::open(&mut image.f, How::default()).unwrap();
        let at = if sums {
            disk.inode_offset(&mut image.f, 4).unwrap() + 0x7c
        } else {
            2048 + 28
        };
        write(&mut image.f, at, &[5, 0]).unwrap();
        let mut said = String::new();
        let report = check(&mut image.f, asks(Mode::Yes), |_, event| {
            if let Event::Problem(problem) = event {
                said.push_str(&problem.text);
            }
            Ok(true)
        });
        assert!(report.is_ok() && said.contains(wanted), "{said}");
        assert!(read(&mut image.f, at, 2).unwrap() != [5, 0]);
        assert!(!repair(&mut image.f).unwrap().repaired);
    }
}

/// The index of a folder that leads past the end of it, or back to a block again and again.
#[test]
fn a_damaged_index_ends_in_every_tool() {
    let folder = Folder::new();
    let case = cases()
        .into_iter()
        .find(|case| case.name == "inodes")
        .unwrap();
    let mut image = Image::new("index");
    made(&case, &folder, &mut image);
    let disk = Disk::open(&mut image.f, How::default()).unwrap();
    let many = disk.find(&mut image.f, 2, b"many").unwrap().unwrap();
    let inode = disk.inode(&mut image.f, many).unwrap();
    assert!(long(&inode, 32) & 0x1000 != 0, "it has an index");
    let runs = disk.map(&mut image.f, many, &inode).unwrap();
    let blocks: Vec<_> = runs
        .iter()
        .flat_map(|run| run.block..run.block + run.count)
        .collect();
    let good = image.bytes();
    let root = good[blocks[0] * 1024..][..1024].to_vec();
    let entries = word(&root, 34);
    let mut far = root.clone();
    (far[29], far[30]) = (7, 1);
    put32(&mut far, 36, 5000);
    // Each entry of the root leads to a node, whose entries all lead to one block.
    let mut again = root.clone();
    again[30] = 1;
    for i in 0..entries {
        put32(&mut again, 36 + 8 * i, 1);
    }
    let mut node = vec![0; 1024];
    node[4..6].copy_from_slice(&1024u16.to_le_bytes());
    node[8..12].copy_from_slice(&[127, 0, 127, 0]);
    for i in 0..127 {
        put32(&mut node, 12 + 8 * i, 1);
        if i > 0 {
            put32(&mut node, 8 + 8 * i, 2 * i);
        }
    }
    for (root, node) in [(far, None), (again, Some(node))] {
        let mut bad = good.clone();
        bad[blocks[0] * 1024..][..1024].copy_from_slice(&root);
        if let Some(node) = node {
            bad[blocks[1] * 1024..][..1024].copy_from_slice(&node);
        }
        image.hold(&bad);
        let mut found = false;
        let report = check(&mut image.f, asks(Mode::Read), |_, event| {
            found |= matches!(event, Event::Problem(_));
            Ok(false)
        });
        assert!(report.unwrap().errors && found);
        assert!(image.bytes() == bad);
        for (name, first, last) in [
            ("tune2fs", &["-O", "metadata_csum"][..], &[][..]),
            ("tune2fs", &["-I", "256"], &[]),
            ("resize2fs", &["-f"], &["2049"]),
        ] {
            image.hold(&bad);
            let _ = tool(name, &image, first, last);
            assert!(repair(&mut image.f).is_ok(), "{name}");
        }
    }
}

#[test]
fn a_cluster_is_at_most_what_mounts() {
    for (cluster, fits) in [(1 << 18, true), (1 << 19, false)] {
        let options = Format {
            blocks: 1 << 30,
            count: Some(128),
            cluster,
            incompat: FILETYPE | EXTENTS,
            restrict: SPARSE | CLUSTERS,
            ..Format::default()
        };
        assert_eq!(options.plan().is_ok(), fits, "{cluster}");
    }
}
