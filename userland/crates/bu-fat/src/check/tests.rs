//! Volumes in memory: a disk that does not give out a sector, and damage at random.
use super::{look, Console, Options, Parsed, OPTIONS};
use crate::{
    label::change_label,
    make::{self, Settings},
    names::CodePage,
    volume::{long, word, Storage, Variant, Volume},
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    io::{self, Read, Result, Seek, SeekFrom, Write},
    ops::Range,
    rc::Rc,
};

const SECTOR: usize = 512;
/// The root directory of 12 bits. That of 32 bits is in the clusters.
const ROOT: usize = 3 * SECTOR;
/// The clusters begin here with both widths. In front of them, a volume of 32 bits has
/// three reserved sectors and two tables of two.
const DATA: usize = ROOT + 4 * SECTOR;
const CLUSTERS: usize = 200;
const MASK: u16 = 0xfff;
const END: u16 = 0xff8;
const BAD: u16 = 0xff7;

type Bytes = Rc<RefCell<Vec<u8>>>;

struct Disk {
    bytes: Bytes,
    broken: Range<usize>,
}
impl Storage for Disk {
    fn read(&self, pos: u64, buf: &mut [u8]) -> Result<usize> {
        let pos = pos as usize;
        let bytes = self.bytes.borrow();
        let end = (pos + buf.len()).min(bytes.len()).max(pos);
        if pos < self.broken.end && end > self.broken.start {
            return Err(io::Error::other("broken"));
        }
        buf[..end - pos].copy_from_slice(bytes.get(pos..end).unwrap_or_default());
        Ok(end - pos)
    }
    fn write(&mut self, pos: u64, new: &[u8]) -> Result<()> {
        let pos = pos as usize;
        self.bytes.borrow_mut()[pos..pos + new.len()].copy_from_slice(new);
        Ok(())
    }
    fn sync(&mut self) -> Result<()> {
        Ok(())
    }
}

/// What the check says.
#[derive(Clone, Default)]
struct Said(Bytes);
impl Write for Said {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        self.0.borrow_mut().extend(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

fn run(args: &[&str], bytes: &Bytes, broken: Range<usize>) -> (Result<u8>, String) {
    let bytes = bytes.clone();
    check(args, Box::new(Disk { bytes, broken }), "")
}
/// The same with the answers of a user.
fn answer(args: &[&str], bytes: &Bytes, answers: &str) -> (Result<u8>, String) {
    let (bytes, broken) = (bytes.clone(), 0..0);
    check(args, Box::new(Disk { bytes, broken }), answers)
}
fn check(args: &[&str], disk: Box<dyn Storage>, answers: &str) -> (Result<u8>, String) {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let parsed: Parsed<'_> = bu_opt::getopt_native(OPTIONS, &args).unwrap();
    let set = Options::new(&parsed).ok().unwrap();
    let said = Said::default();
    let mut ask = Console::to(Box::new(said.clone()), answers);
    let status = look(set, disk, OsStr::new("disk"), &mut ask);
    let text = String::from_utf8_lossy(&said.0.borrow()).into_owned();
    (status, text)
}

fn place(cluster: usize) -> usize {
    DATA + (cluster - 2) * SECTOR
}
/// The boot sector of 32 bits has no size for a root directory.
fn is_wide(bytes: &[u8]) -> bool {
    word(bytes, 17) == 0
}
/// The place of a slot. The four clusters of a root directory follow one another.
fn slot_at(bytes: &[u8], dir: usize, slot: usize) -> usize {
    slot * 32
        + match dir {
            0 if is_wide(bytes) => DATA,
            0 => ROOT,
            _ => place(dir),
        }
}
fn get(bytes: &[u8], table: usize, n: usize) -> u16 {
    if is_wide(bytes) {
        return long(bytes, (3 + 2 * table) * SECTOR + n * 4) as u16 & MASK;
    }
    word(bytes, (1 + table) * SECTOR + n * 3 / 2) >> (n % 2 * 4) & MASK
}
fn set(bytes: &mut [u8], table: usize, n: usize, value: u16) {
    if is_wide(bytes) {
        let at = (3 + 2 * table) * SECTOR + n * 4;
        let high = if value > 0xff0 { 0x0fff_f000 } else { 0 };
        bytes[at..at + 4].copy_from_slice(&(high | u32::from(value)).to_le_bytes());
        return;
    }
    let at = (1 + table) * SECTOR + n * 3 / 2;
    let shift = n % 2 * 4;
    let new = word(bytes, at) & !(MASK << shift) | value << shift;
    bytes[at..at + 2].copy_from_slice(&new.to_le_bytes());
}

/// A small volume, and the next free cluster of it.
struct Builder(Vec<u8>, usize);
impl Builder {
    fn new() -> Self {
        let mut bytes = vec![0; DATA + CLUSTERS * SECTOR];
        let sectors = (bytes.len() / SECTOR) as u16;
        for (at, value) in [(11, 512), (17, 64), (19, sectors), (22, 1)] {
            bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
        }
        (bytes[13], bytes[14], bytes[16], bytes[21]) = (1, 1, 2, 0xf8);
        for table in 0..2 {
            set(&mut bytes, table, 0, 0xff8);
            set(&mut bytes, table, 1, END);
        }
        Self(bytes, 2)
    }
    /// The same with 32 bits, and a root directory of so many clusters.
    fn wide(root: usize) -> Self {
        let mut bytes = vec![0; DATA + CLUSTERS * SECTOR];
        let sectors = (bytes.len() / SECTOR) as u16;
        for (at, value) in [(11, 512), (19, sectors), (36, 2), (44, 2), (48, 1), (50, 2)] {
            bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
        }
        (bytes[13], bytes[14], bytes[16], bytes[21]) = (1, 3, 2, 0xf8);
        for (at, mark) in [(0, 0x4161_5252_u32), (484, 0x6141_7272), (508, 0xaa55_0000)] {
            bytes[SECTOR + at..SECTOR + at + 4].copy_from_slice(&mark.to_le_bytes());
        }
        bytes[SECTOR + 488..SECTOR + 492].fill(0xff);
        bytes.copy_within(0..SECTOR, 2 * SECTOR);
        for table in 0..2 {
            set(&mut bytes, table, 0, 0xff8);
            set(&mut bytes, table, 1, MASK);
        }
        let mut new = Self(bytes, 2);
        new.chain(root);
        new.0[DATA..].fill(0);
        new
    }
    /// A chain of so many clusters. Each is full of a text that no other one has.
    fn chain(&mut self, count: usize) -> usize {
        let first = self.1;
        self.1 += count;
        for n in first..self.1 {
            let link = if n + 1 == self.1 { END } else { n as u16 + 1 };
            for table in 0..2 {
                set(&mut self.0, table, n, link);
            }
            let text = format!("text{n:04}").repeat(SECTOR / 8);
            self.0[place(n)..place(n) + SECTOR].copy_from_slice(text.as_bytes());
        }
        first
    }
    fn entry(&mut self, dir: usize, slot: usize, name: &str, attr: u8, start: usize, size: usize) {
        let at = slot_at(&self.0, dir, slot);
        self.0[at..at + 11].copy_from_slice(format!("{name:11}").as_bytes());
        self.0[at + 11] = attr;
        self.0[at + 26..at + 28].copy_from_slice(&(start as u16).to_le_bytes());
        self.0[at + 28..at + 32].copy_from_slice(&(size as u32).to_le_bytes());
    }
    fn dir(&mut self, dir: usize, slot: usize, name: &str) -> usize {
        let start = self.chain(1);
        self.0[place(start)..place(start) + SECTOR].fill(0);
        self.entry(dir, slot, name, 0x10, start, 0);
        self.entry(start, 0, ".", 0x10, start, 0);
        self.entry(start, 1, "..", 0x10, dir, 0);
        start
    }
}

#[test]
fn an_unreadable_cluster_of_a_file_is_replaced() {
    let mut build = Builder::new();
    let start = build.chain(3);
    build.entry(0, 0, "A       TXT", 0x20, start, 3 * SECTOR);
    let old = build.0.clone();
    let bytes = Rc::new(RefCell::new(build.0));
    let broken = place(start + 1)..place(start + 2);
    let (status, said) = run(&["-at"], &bytes, broken.clone());
    assert_eq!(status.unwrap(), 1, "{said}");
    assert!(said.contains("Cluster 1 (3) is unreadable."), "{said}");
    let new = bytes.borrow().clone();
    assert_eq!(get(&new, 0, start + 1), BAD);
    let other = usize::from(get(&new, 0, start));
    assert_eq!(usize::from(get(&new, 0, other)), start + 2);
    assert_eq!(get(&new, 0, start + 2), END);
    assert_eq!(new[place(other)..place(other) + SECTOR], [0; SECTOR]);
    assert_eq!(new[ROOT..ROOT + 32], old[ROOT..ROOT + 32]);
    let (status, said) = run(&["-at"], &bytes, broken);
    assert_eq!(status.unwrap(), 0, "{said}");
}

#[test]
fn an_unreadable_cluster_of_a_directory_ends_no_check() {
    // One table marks it as bad, and the other has a circle of it.
    let mut build = Builder::new();
    let dir = build.dir(0, 0, "D");
    set(&mut build.0, 0, dir, BAD);
    set(&mut build.0, 1, dir, dir as u16);
    let bytes = Rc::new(RefCell::new(build.0));
    let (status, said) = run(&["-at"], &bytes, place(dir)..place(dir + 1));
    assert_eq!(status.unwrap(), 1, "{said}");
    assert_eq!(get(&bytes.borrow(), 0, dir), BAD);

    // It comes after one with nothing but a deleted entry.
    let mut build = Builder::new();
    let dir = build.dir(0, 0, "D");
    let rest = build.chain(3);
    for table in 0..2 {
        set(&mut build.0, table, dir, rest as u16);
    }
    build.0[place(rest)..place(rest + 3)].fill(0);
    build.0[place(rest)] = 0xe5;
    let start = build.chain(1);
    build.entry(rest + 2, 0, "A       TXT", 0x20, start, SECTOR);
    let bytes = Rc::new(RefCell::new(build.0));
    let broken = place(rest + 1)..place(rest + 2);
    let (status, said) = run(&["-at"], &bytes, broken.clone());
    assert_eq!(status.unwrap(), 1, "{said}");
    let new = bytes.borrow().clone();
    assert_eq!(get(&new, 0, rest), rest as u16 + 2, "{said}");
    assert_eq!(get(&new, 0, rest + 1), BAD);
    let (status, said) = run(&["-at"], &bytes, broken);
    assert_eq!(status.unwrap(), 0, "{said}");
    assert!(said.contains("2 files"), "{said}");
}

#[test]
fn without_room_a_file_keeps_what_comes_after_an_unreadable_cluster() {
    // A directory names it too, and leaves it first.
    let mut build = Builder::new();
    let start = build.chain(3);
    build.entry(0, 0, "D", 0x10, start + 1, 0);
    build.entry(0, 1, "A       TXT", 0x20, start, 3 * SECTOR);
    fill(&mut build, 2);
    let old = build.0.clone();
    let bytes = Rc::new(RefCell::new(build.0));
    let (status, said) = run(&["-at"], &bytes, place(start + 1)..place(start + 2));
    assert_eq!(status.unwrap(), 1, "{said}");
    let new = bytes.borrow();
    for n in start..start + 3 {
        assert_eq!(get(&new, 0, n), get(&old, 0, n), "{said}");
    }
    assert_eq!(new[ROOT + 32..ROOT + 64], old[ROOT + 32..ROOT + 64]);
}

#[test]
fn a_label_waits_until_every_directory_can_be_read() {
    let mut build = Builder::wide(1);
    let dir = build.dir(0, 0, "D");
    let old = build.0.clone();
    let bytes = Rc::new(RefCell::new(build.0));
    let refused = label_with(&bytes, b"NEW        ", place(dir)..place(dir + 1));
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("fsck.fat -t"), "{refused}");
    assert!(*bytes.borrow() == old);
}

#[test]
fn a_deleted_file_comes_back_with_its_text() {
    let mut build = Builder::new();
    let start = build.chain(2);
    build.entry(0, 0, "A       TXT", 0x20, start, 700);
    let old = build.0.clone();
    build.0[ROOT] = 0xe5;
    for (table, n) in [(0, start), (1, start), (0, start + 1), (1, start + 1)] {
        set(&mut build.0, table, n, 0);
    }
    let bytes = Rc::new(RefCell::new(build.0));
    let (status, said) = run(&["-a", "-u", "/A.TXT"], &bytes, 0..0);
    assert_eq!(status.unwrap(), 1, "{said}");
    assert_eq!(*bytes.borrow(), old, "{said}");
}

#[test]
fn a_file_that_shares_clusters_gets_its_own_copy() {
    let mut build = Builder::new();
    let start = build.chain(3);
    build.entry(0, 0, "A       TXT", 0x20, start, 3 * SECTOR);
    build.entry(0, 1, "B       TXT", 0x20, start, 2 * SECTOR);
    let bytes = Rc::new(RefCell::new(build.0));
    let (status, said) = run(&["-a"], &bytes, 0..0);
    assert_eq!(status.unwrap(), 1, "{said}");
    let new = bytes.borrow();
    let copy = usize::from(word(&new, ROOT + 32 + 26));
    let next = usize::from(get(&new, 0, copy));
    assert!(copy > start + 2 && next > start + 2, "{said}");
    assert_eq!(get(&new, 0, next), END);
    for (old, copy) in [(start, copy), (start + 1, next)] {
        let text = |n: usize| &new[place(n)..place(n) + SECTOR];
        assert_eq!(text(old), text(copy));
    }
}

/// Name a chain of all clusters that are left, so that no repair finds a free one.
fn fill(build: &mut Builder, slot: usize) {
    let left = CLUSTERS + 2 - build.1;
    let start = build.chain(left);
    build.entry(0, slot, "FULL    BIN", 0x20, start, left * SECTOR);
}

#[test]
fn without_room_two_files_go_on_sharing_and_the_volume_stays_dirty() {
    let mut build = Builder::new();
    let start = build.chain(3);
    build.entry(0, 0, "A       TXT", 0x20, start, 3 * SECTOR);
    build.entry(0, 1, "B       TXT", 0x20, start, 3 * SECTOR);
    fill(&mut build, 2);
    build.0[37] = 1;
    let old = build.0.clone();
    let bytes = Rc::new(RefCell::new(build.0));
    for option in ["-n", "-a"] {
        let (status, said) = run(&[option], &bytes, 0..0);
        assert_eq!(status.unwrap(), 1, "{said}");
        assert!(said.contains("Leaving them shared."), "{said}");
        assert!(*bytes.borrow() == old, "{said}");
    }
}

#[test]
fn a_directory_takes_no_cluster_of_zeros_from_a_file() {
    // Both orders, with room for a copy and without.
    for (dir, file, is_full) in [(0, 1, false), (1, 0, false), (0, 1, true), (1, 0, true)] {
        let mut build = Builder::new();
        let start = build.chain(3);
        build.0[place(start + 1)..place(start + 2)].fill(0);
        build.entry(0, dir, "D", 0x10, start + 1, 0);
        build.entry(0, file, "A       TXT", 0x20, start, 3 * SECTOR);
        if is_full {
            fill(&mut build, 2);
        }
        let old = build.0.clone();
        let bytes = Rc::new(RefCell::new(build.0));
        let (status, said) = run(&["-aw"], &bytes, 0..0);
        assert_eq!(status.unwrap(), 1, "{said}");
        let text = place(start)..place(start + 3);
        assert!(bytes.borrow()[text.clone()] == old[text], "{said}");
        for n in start..start + 3 {
            assert_eq!(get(&bytes.borrow(), 0, n), get(&old, 0, n), "{said}");
        }
        let (status, said) = run(&["-n"], &bytes, 0..0);
        assert_eq!(status.unwrap(), 0, "{said}");
    }
}

#[test]
fn every_label_that_is_not_valid_goes_and_the_next_one_stays() {
    let mut build = Builder::new();
    for slot in 0..60 {
        build.entry(0, slot, "A*B", 8, 0, 0);
    }
    build.entry(0, 60, "GOOD", 8, 0, 0);
    let bytes = Rc::new(RefCell::new(build.0));
    let (status, said) = run(&["-a"], &bytes, 0..0);
    assert_eq!(status.unwrap(), 1, "{said}");
    assert_eq!(said.matches("is not valid").count(), 60, "{said}");
    let names: Vec<u8> = (0..61).map(|i| bytes.borrow()[ROOT + i * 32]).collect();
    assert!(names[..60].iter().all(|&b| b == 0xe5) && names[60] == b'G');
}

#[test]
fn a_new_volume_has_nothing_to_repair() {
    let plain = Settings::default;
    let cases: [(u64, Settings, &[u64], &str); 6] = [
        // As many clusters as FAT12 has numbers for, but for a few.
        (8192, plain(), &[], "-n"),
        (
            1440,
            Settings {
                root_entries: Some(17),
                ..plain()
            },
            &[],
            "-n",
        ),
        (
            65536,
            Settings {
                width: Some(32),
                ..plain()
            },
            &[7, 8, 5000],
            "-n",
        ),
        (
            360,
            Settings {
                atari: true,
                ..plain()
            },
            &[],
            "-nA",
        ),
        // Of a width that floppy disks do not have, and the other way around.
        (
            360,
            Settings {
                atari: true,
                width: Some(16),
                ..plain()
            },
            &[],
            "-nA",
        ),
        (
            400,
            Settings {
                atari: true,
                width: Some(12),
                ..plain()
            },
            &[],
            "-nA",
        ),
    ];
    for (size, set, bad, option) in cases {
        let file = make::sample(size, &set, bad);
        let (status, said) = check(&[option], Box::new(file), "");
        assert_eq!(status.unwrap(), 0, "{size}\n{said}");
    }
}

/// The bytes of a new volume.
fn made(kibibytes: u64, set: Settings) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut file = make::sample(kibibytes, &set, &[]);
    file.seek(SeekFrom::Start(0)).unwrap();
    file.read_to_end(&mut bytes).unwrap();
    bytes
}

#[test]
fn entries_in_a_cluster_of_a_file_are_repaired_only_after_they_moved() {
    // Both orders, with room for a copy and without.
    for (dir, file, is_full) in [(0, 1, false), (1, 0, false), (0, 1, true), (1, 0, true)] {
        let mut build = Builder::new();
        let shared = build.dir(0, dir, "D");
        let start = build.chain(1);
        for table in 0..2 {
            set(&mut build.0, table, start, shared as u16);
        }
        build.entry(0, file, "A       TXT", 0x20, start, 2 * SECTOR);
        build.entry(shared, 1, "..", 0x10, 77, 0);
        if is_full {
            fill(&mut build, 2);
        }
        let old = build.0.clone();
        let bytes = Rc::new(RefCell::new(build.0));
        for option in ["-a", "-aw"] {
            let (status, said) = run(&[option], &bytes, 0..0);
            let new = bytes.borrow();
            let gone = lost(&find(&old, 0), &find(&new, 0));
            assert!(gone.is_empty(), "lost {gone:?}\n{said}");
            if is_full {
                assert_eq!(status.unwrap(), 1, "{said}");
                assert!(said.contains("belongs to another file too"), "{said}");
                assert!(*new == old, "{said}");
            }
        }
        let (status, said) = run(&["-n"], &bytes, 0..0);
        assert_eq!(status.unwrap(), u8::from(is_full), "{said}");
    }
}

#[test]
fn an_old_backup_does_not_replace_a_boot_sector_that_fits() {
    let mut build = Builder::wide(1);
    let start = build.chain(2);
    build.entry(0, 0, "A       TXT", 0x20, start, 2 * SECTOR);
    // The backup knows of one table, and the second one is damaged.
    build.0[510..512].copy_from_slice(&[0x55, 0xaa]);
    build.0.copy_within(0..SECTOR, 2 * SECTOR);
    build.0[2 * SECTOR + 16] = 1;
    build.0[5 * SECTOR..5 * SECTOR + 4].fill(0);
    let old = build.0;
    // Copy the backup, keep the original after all, and write what else was repaired.
    for (args, answers) in [(&["-a"][..], ""), (&[], "2\n1\n1\n1\n1\n")] {
        let bytes = Rc::new(RefCell::new(old.clone()));
        let (status, said) = answer(args, &bytes, answers);
        assert_eq!(status.unwrap(), 1, "{said}");
        let new = bytes.borrow();
        assert_eq!(said.contains("Keep the original"), !answers.is_empty());
        assert!(new[..SECTOR] == old[..SECTOR], "{said}");
        assert_eq!(new[2 * SECTOR + 16], 1, "{said}");
        assert_eq!(find(&new, 0).files, find(&old, 0).files, "{said}");
    }
    // An original that names no table at all cannot be used.
    let mut bytes = old.clone();
    bytes.copy_within(0..SECTOR, 2 * SECTOR);
    bytes[36] = 9;
    bytes[14] = 40;
    let bytes = Rc::new(RefCell::new(bytes));
    let (_, said) = answer(&[], &bytes, "2\n1\n");
    assert!(bytes.borrow()[..SECTOR] == old[..SECTOR], "{said}");
}

#[test]
fn a_boot_sector_that_cannot_be_right_comes_back_from_its_backup() {
    let mut build = Builder::wide(1);
    let start = build.chain(2);
    build.entry(0, 0, "A       TXT", 0x20, start, 2 * SECTOR);
    build.0[510..512].copy_from_slice(&[0x55, 0xaa]);
    build.0.copy_within(0..SECTOR, 2 * SECTOR);
    let good = build.0;
    // The size of a sector, of a cluster, and of the volume, the reserved sectors, the number
    // of tables, the entries of a root directory, and two sizes of a table.
    for (at, value) in [
        (12, 0),
        (11, 7),
        (13, 3),
        (19, 65000),
        (14, 0),
        (16, 9),
        (17, 5),
    ]
    .into_iter()
    .chain([(36, 0), (22, 1)])
    {
        let mut bad = good.clone();
        bad[at] = value as u8;
        if at == 19 {
            bad[at + 1] = (value >> 8) as u8;
        }
        if value == 7 {
            bad[at + 1] = 7;
        }
        let bytes = Rc::new(RefCell::new(bad.clone()));
        let (_, said) = run(&["-a"], &bytes, 0..0);
        assert!(said.contains("Not automatically"), "{at}: {said}");
        assert!(bytes.borrow()[..SECTOR] == bad[..SECTOR], "{said}");
        let (status, said) = answer(&[], &bytes, "1\n1\n1\n1\n");
        assert_eq!(status.unwrap(), 1, "{at}: {said}");
        assert!(bytes.borrow()[..SECTOR] == good[..SECTOR], "{at}: {said}");
        let (status, said) = run(&["-n"], &bytes, 0..0);
        assert_eq!(status.unwrap(), 0, "{at}: {said}");
    }
    // Another disk, with such a backup from before.
    let mut other = good.clone();
    other[11..36].fill(0);
    other[3 * SECTOR..DATA].fill(0);
    let (status, said) = answer(&[], &Rc::new(RefCell::new(other)), "1\n1\n");
    assert!(status.is_err() && !said.contains("backup"), "{said}");
}

/// An older volume left its backup behind, and the damaged boot sector names that one.
#[test]
fn of_two_backups_the_one_that_fits_the_files_comes_first() {
    let mut build = Builder::wide(1);
    let start = build.chain(3);
    build.entry(0, 0, "A       TXT", 0x20, start, 3 * SECTOR);
    build.0[510..512].copy_from_slice(&[0x55, 0xaa]);
    build.0[48..50].fill(0);
    build.0[66] = 0x29;
    build.0[71..82].copy_from_slice(b"NEW        ");
    build.0.copy_within(0..SECTOR, 2 * SECTOR);
    let good = build.0[..SECTOR].to_vec();
    // It had larger clusters.
    build.0.copy_within(0..SECTOR, SECTOR);
    (build.0[SECTOR + 13], build.0[SECTOR + 50]) = (2, 1);
    build.0[SECTOR + 71..SECTOR + 82].copy_from_slice(b"OLD        ");
    (build.0[12], build.0[50]) = (0, 1);
    let bytes = Rc::new(RefCell::new(build.0.clone()));
    let (_, said) = run(&["-a"], &bytes, 0..0);
    assert!(said.contains("Not automatically"), "{said}");
    assert!(*bytes.borrow() == build.0);
    let (_, said) = answer(&[], &bytes, "1\n1\n1\n1\n1\n");
    assert!(bytes.borrow()[..44] == good[..44], "{said}");
    let size = build.0.len();
    for line in [
        format!("sector 2: a volume of {size} bytes with the label \"NEW\". The FATs and the root directory fit"),
        format!("sector 1: a volume of {size} bytes with the label \"OLD\". The FATs and the root directory do not"),
        "1) Copy the one in sector 2 to the original".into(),
    ] {
        assert!(said.contains(&line), "{said}");
    }
}

#[test]
fn a_label_does_not_end_the_root_directory_in_a_file() {
    let mut build = Builder::wide(1);
    for slot in 0..14 {
        build.entry(0, slot, &format!("E{slot}"), 0x20, 0, 0);
    }
    let start = build.chain(2);
    build.entry(0, 14, "A       TXT", 0x20, start, 2 * SECTOR);
    for table in 0..2 {
        set(&mut build.0, table, 2, start as u16);
    }
    let old = build.0.clone();
    let bytes = Rc::new(RefCell::new(build.0));
    let refused = label(&bytes, b"NEW        ").unwrap_err().to_string();
    assert!(refused.contains("belongs to another file too"), "{refused}");
    assert!(*bytes.borrow() == old);
}

/// A floppy disk of an Atari, with entries of 16 bits that mkfs.fat was asked for.
fn wide_floppy() -> Vec<u8> {
    let mut bytes = made(
        360,
        Settings {
            atari: true,
            width: Some(16),
            ..Settings::default()
        },
    );
    let table = usize::from(word(&bytes, 14)) * SECTOR;
    let len = usize::from(word(&bytes, 22)) * SECTOR;
    let root = table + usize::from(bytes[16]) * len;
    let cluster = usize::from(bytes[13]) * SECTOR;
    for (n, link) in [(2, 0xffff_u16), (3, 4), (4, 0xffff), (5, 0xffff)] {
        for table in [table, table + len] {
            bytes[table + n * 2..table + n * 2 + 2].copy_from_slice(&link.to_le_bytes());
        }
    }
    for (slot, (start, count)) in [(2_u16, 1), (3, 2), (5, 1)].into_iter().enumerate() {
        let at = root + slot * 32;
        bytes[at..at + 12].copy_from_slice(format!("FILE{slot}   TXT ").as_bytes());
        bytes[at + 26..at + 28].copy_from_slice(&start.to_le_bytes());
        let size = (count * cluster) as u32;
        bytes[at + 28..at + 32].copy_from_slice(&size.to_le_bytes());
    }
    bytes
}

#[test]
fn a_floppy_disk_with_entries_of_another_width_stays_as_it_is() {
    let old = wide_floppy();
    for (args, is_told) in [
        (&["-a", "-A"][..], false),
        (&["-a", "--variant=atari16"], true),
    ] {
        let bytes = Rc::new(RefCell::new(old.clone()));
        let (status, said) = run(args, &bytes, 0..0);
        match status {
            Ok(status) => assert_eq!(status, 0, "{said}"),
            Err(e) => assert!(!is_told && e.to_string().contains("--variant"), "{e}"),
        }
        assert!(*bytes.borrow() == old, "{said}");
    }
}

/// The numbers of 12 bits come from the first three quarters of a table of 16.
#[test]
fn a_floppy_disk_with_faults_at_the_end_of_its_tables_loses_no_file() {
    let settings = Settings {
        atari: true,
        width: Some(16),
        ..Settings::default()
    };
    let mut bytes = made(360, settings);
    let table = usize::from(word(&bytes, 14)) * SECTOR;
    let len = usize::from(word(&bytes, 22)) * SECTOR;
    let root = table + usize::from(bytes[16]) * len;
    let files = [(263_u16, 39_u16), (302, 21), (323, 6)];
    for (slot, (start, count)) in files.into_iter().enumerate() {
        for n in start..start + count {
            // The links of some are damaged.
            let link = match n % 8 {
                7 => 0,
                _ if n + 1 == start + count => 0xffff,
                _ => n + 1,
            };
            for table in [table, table + len] {
                let at = table + usize::from(n) * 2;
                bytes[at..at + 2].copy_from_slice(&link.to_le_bytes());
            }
        }
        let at = root + slot * 32;
        bytes[at..at + 12].copy_from_slice(format!("FILE{slot}   TXT ").as_bytes());
        bytes[at + 26..at + 28].copy_from_slice(&start.to_le_bytes());
        let size = u32::from(count) * 1024;
        bytes[at + 28..at + 32].copy_from_slice(&size.to_le_bytes());
    }
    let old = bytes.clone();
    let bytes = Rc::new(RefCell::new(bytes));
    let (status, said) = run(&["-a", "-A"], &bytes, 0..0);
    let refused = status.expect_err(&said).to_string();
    assert!(refused.contains("--variant=atari16"), "{refused}");
    assert!(*bytes.borrow() == old, "{said}");
}

/// The size of one file is damaged. With 12 bits, its chain goes in a circle that is as long
/// as any size.
#[test]
fn a_circle_in_entries_of_the_wrong_width_is_no_file() {
    let mut bytes = made(
        360,
        Settings {
            atari: true,
            width: Some(16),
            ..Settings::default()
        },
    );
    let table = usize::from(word(&bytes, 14)) * SECTOR;
    let len = usize::from(word(&bytes, 22)) * SECTOR;
    let root = table + usize::from(bytes[16]) * len;
    for table in [table, table + len] {
        for (n, link) in [(2, 48_u16), (3, 0xffff), (48, 0xffff)] {
            bytes[table + n * 2..table + n * 2 + 2].copy_from_slice(&link.to_le_bytes());
        }
    }
    for (slot, (start, count)) in [(2_u16, 2), (3, 33)].into_iter().enumerate() {
        let at = root + slot * 32;
        bytes[at..at + 12].copy_from_slice(format!("FILE{slot}   TXT ").as_bytes());
        bytes[at + 26..at + 28].copy_from_slice(&start.to_le_bytes());
        bytes[at + 28..at + 32].copy_from_slice(&(count * 1024_u32).to_le_bytes());
    }
    let old = bytes.clone();
    let bytes = Rc::new(RefCell::new(bytes));
    let (status, said) = run(&["-a", "-A"], &bytes, 0..0);
    let refused = status.expect_err(&said).to_string();
    assert!(refused.contains("--variant=atari16"), "{refused}");
    assert!(*bytes.borrow() == old, "{said}");
}

#[test]
fn the_width_is_told_without_a_table_that_cannot_be_read() {
    let old = made(
        360,
        Settings {
            atari: true,
            ..Settings::default()
        },
    );
    let first = usize::from(word(&old, 14)) * SECTOR;
    let bytes = Rc::new(RefCell::new(old));
    let (status, said) = run(&["-nA", "-F", "2"], &bytes, first..first + SECTOR);
    assert!(status.is_ok(), "{status:?} {said}");
    assert!(said.contains("Using second FAT."), "{said}");
}

#[test]
fn a_chain_of_the_other_table_leaves_a_bad_cluster_its_mark() {
    for used in 0..2 {
        let mut build = Builder::new();
        let start = build.chain(3);
        build.entry(0, 0, "A       TXT", 0x20, start, 3 * SECTOR);
        fill(&mut build, 1);
        for table in 0..2 {
            set(&mut build.0, table, start + 2, BAD);
        }
        set(&mut build.0, used, start, END);
        set(&mut build.0, used, start + 1, 0);
        let old = build.0.clone();
        for option in [
            &["-a"][..],
            &["-aw"],
            &["-a", "-F", "1"],
            &["-a", "-F", "2"],
        ] {
            let bytes = Rc::new(RefCell::new(old.clone()));
            let (status, said) = run(option, &bytes, 0..0);
            assert_eq!(status.unwrap(), 1, "{said}");
            let new = bytes.borrow();
            let marks = [0, 1].map(|table| get(&new, table, start + 2));
            assert_eq!(marks, [BAD; 2], "{option:?} {said}");
            let text = place(start)..place(start + 3);
            assert!(new[text.clone()] == old[text], "{said}");
        }
    }
}

#[test]
fn a_directory_with_too_many_entries_keeps_them() {
    const ENTRIES: usize = (1 << 16) + 100;
    let mut bytes = made(8192, Settings::default());
    let mut volume = Volume::open(
        Box::new(Disk {
            bytes: Rc::new(RefCell::new(bytes.clone())),
            broken: 0..0,
        }),
        Variant::Standard,
    )
    .unwrap();
    let table = volume.load(0).unwrap();
    volume.use_table(table, false);
    let mut slots = vec![[0; 32]; ENTRIES];
    for (i, slot) in slots.iter_mut().enumerate() {
        let (name, attr) = match i {
            0 => (".".into(), 0x10),
            1 => ("..".into(), 0x10),
            _ => (format!("N{i:07}"), 0x20),
        };
        slot[..11].copy_from_slice(format!("{name:11}").as_bytes());
        slot[11] = attr;
    }
    slots[0][26] = 2;
    let slots = slots.concat();
    let count = slots.len().div_ceil(volume.cluster as usize) as u32;
    let mut raw = [0; 32];
    raw[..12].copy_from_slice(b"D          \x10");
    raw[26] = 2;
    let (root, data) = (volume.root as usize, volume.place(2) as usize);
    bytes[root..root + 32].copy_from_slice(&raw);
    bytes[data..data + slots.len()].copy_from_slice(&slots);
    for n in 2..count + 2 {
        let link = if n == count + 1 { 0xfff } else { n as u16 + 1 };
        for table in 0..volume.tables {
            let at = volume.table_place(table) as usize + n as usize * 3 / 2;
            let shift = n % 2 * 4;
            let new = word(&bytes, at) & !(MASK << shift) | link << shift;
            bytes[at..at + 2].copy_from_slice(&new.to_le_bytes());
        }
    }
    let old = bytes.clone();
    let bytes = Rc::new(RefCell::new(bytes));
    let (status, said) = run(&["-a"], &bytes, 0..0);
    assert_eq!(status.unwrap(), 1, "{said}");
    assert!(said.contains("more than 65536 entries."), "{said}");
    assert!(*bytes.borrow() == old, "{said}");
}

/// The numbers of a run of tests: the same each time.
struct Random(u64);
impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % limit
    }
}

/// What the files of a volume have by one of its tables.
#[derive(Default)]
struct Found {
    /// The marks of the texts in the clusters of files and directories.
    texts: BTreeSet<String>,
    /// The clusters of files, byte by byte. A file may have one of a directory.
    clusters: BTreeSet<Vec<u8>>,
    /// The bytes of each file whose chain fits its size, and whether it is its alone.
    files: BTreeMap<String, (Vec<u8>, bool)>,
}
fn find(bytes: &[u8], table: usize) -> Found {
    let mut found = Found::default();
    let mut owners: BTreeMap<usize, usize> = BTreeMap::new();
    let mut whole = Vec::new();
    let mut seen = BTreeSet::new();
    let mut areas = Vec::new();
    let is_text = |n: usize| bytes[place(n)..].starts_with(b"text");
    // A chain up to its end, and whether it ends well.
    let follow = |mut n: usize, need: usize| {
        let mut chain = Vec::new();
        while (2..CLUSTERS + 2).contains(&n) && chain.len() < need && !chain.contains(&n) {
            chain.push(n);
            n = get(bytes, table, n).into();
        }
        (chain, n >= END.into())
    };
    if is_wide(bytes) {
        let start = long(bytes, 44) as usize;
        for n in follow(start, CLUSTERS).0 {
            *owners.entry(n).or_default() += 1;
            if !is_text(n) && seen.insert(n) {
                areas.push(place(n)..place(n) + SECTOR);
            }
        }
    } else {
        areas.push(ROOT..DATA);
    }
    while let Some(area) = areas.pop() {
        for at in area.step_by(32) {
            let entry = &bytes[at..at + 32];
            if matches!(entry[0], 0 | 0xe5 | b'.') || entry[11] & 8 != 0 {
                continue;
            }
            let is_dir = entry[11] & 0x10 != 0;
            let size = long(entry, 28) as usize;
            let need = if is_dir {
                CLUSTERS
            } else {
                size.div_ceil(SECTOR)
            };
            let (chain, ends) = follow(word(entry, 26).into(), need);
            for &n in &chain {
                *owners.entry(n).or_default() += 1;
                let cluster = &bytes[place(n)..place(n) + SECTOR];
                if is_text(n) {
                    let text = String::from_utf8_lossy(&cluster[..8]).into_owned();
                    found.texts.insert(text);
                } else if is_dir && seen.insert(n) {
                    areas.push(place(n)..place(n) + SECTOR);
                }
                if !is_dir {
                    found.clusters.insert(cluster.to_vec());
                }
            }
            let is_valid = !entry[..11].contains(&b'*');
            if !is_dir && is_valid && chain.len() == need && (ends || need == 0) {
                let name = String::from_utf8_lossy(&entry[..11]).into_owned();
                whole.push((name, chain, size));
            }
        }
    }
    for (name, chain, size) in whole {
        let is_alone = chain.iter().all(|n| owners[n] == 1);
        let mut text: Vec<u8> = Vec::new();
        for &n in &chain {
            text.extend(&bytes[place(n)..place(n) + SECTOR]);
        }
        text.truncate(size);
        found.files.insert(name, (text, is_alone));
    }
    found
}
/// What a volume had that it has no longer: clusters of files, and sound files.
fn lost(before: &Found, after: &Found) -> Vec<String> {
    let clusters = before.clusters.difference(&after.clusters);
    let mut lost: Vec<String> = clusters
        .map(|bytes| String::from_utf8_lossy(&bytes[..64]).into_owned())
        .collect();
    for (name, (text, is_alone)) in &before.files {
        if *is_alone && after.files.get(name).is_none_or(|(new, _)| new != text) {
            lost.push(name.clone());
        }
    }
    lost
}
fn label(bytes: &Bytes, name: &[u8; 11]) -> Result<()> {
    label_with(bytes, name, 0..0)
}
fn label_with(bytes: &Bytes, name: &[u8; 11], broken: Range<usize>) -> Result<()> {
    let bytes = bytes.clone();
    let disk = Disk { bytes, broken };
    let mut volume = Volume::open(Box::new(disk), Variant::Standard)?;
    change_label(&mut volume, &CodePage::default(), *name, false)?;
    volume.flush()
}

const ROUNDS: usize = 3000;

/// Full volumes, directories that share a cluster with a file, two tables that differ,
/// and a label that is written before and after the repair. No byte of a file may change,
/// and no name of a sound file may go.
#[test]
fn a_damaged_volume_is_sound_after_a_repair_and_no_text_is_lost() {
    let mut random = Random(20_261_224);
    let mut kept = 0;
    for round in 0..ROUNDS {
        let mut build = match random.below(2) {
            0 => Builder::new(),
            _ => Builder::wide(4),
        };
        let is_wide = is_wide(&build.0);
        let mut places = Vec::new();
        let mut dirs = vec![(0, 0)];
        for i in 0..3 + random.below(12) {
            let which = random.below(dirs.len());
            let (dir, slot) = dirs[which];
            if slot == 15 {
                continue;
            }
            dirs[which].1 += 1;
            places.push(slot_at(&build.0, dir, slot));
            let name = format!("F{i:03}");
            if random.below(4) == 0 {
                let new = build.dir(dir, slot, &name);
                dirs.push((new, 2));
            } else {
                let count = random.below(8);
                let start = if count == 0 { 0 } else { build.chain(count) };
                let size = (count * SECTOR).saturating_sub(random.below(SECTOR));
                build.entry(dir, slot, &format!("{name:8}TXT"), 0x20, start, size);
            }
        }
        let is_full = random.below(3) == 0;
        if is_full {
            fill(&mut build, 63);
        }
        let Builder(mut bytes, next) = build;
        let mut damage = Vec::new();
        for _ in 0..=random.below(4) {
            let n = 2 + random.below(next);
            let at = places[random.below(places.len())];
            let dir = dirs[random.below(dirs.len())].0;
            let shared = if dir == 0 { 2 } else { dir };
            let value = [
                0,
                END,
                BAD,
                n as u16,
                2 + random.below(next) as u16,
                3000,
                shared as u16,
            ];
            let value = value[random.below(value.len())];
            let kind = random.below(8);
            match kind {
                0 | 1 => (0..2).for_each(|table| set(&mut bytes, table, n, value)),
                2 => set(&mut bytes, random.below(2), n, value),
                3 => bytes[at + 26..at + 28].copy_from_slice(&value.to_le_bytes()),
                4 => bytes[at + 28 + random.below(3)] ^= 1 << random.below(8),
                5 => bytes[at] = 0xe5,
                // Something to repair in a directory: the entry of the one that holds
                // it, or a name.
                6 if dir != 0 => bytes[place(dir) + 32 + 26] ^= 0x55,
                _ => bytes[at + 9] = b'*',
            }
            damage.push((kind, n, at, value, dir));
        }
        let before = [0, 1].map(|table| find(&bytes, table));
        let old = bytes.clone();
        let labeled = Rc::new(RefCell::new(bytes.clone()));
        if label(&labeled, b"EARLY      ").is_ok() {
            for (table, before) in before.iter().enumerate() {
                let gone = lost(before, &find(&labeled.borrow(), table));
                assert!(gone.is_empty(), "{round} {damage:?} label lost {gone:?}");
            }
        }

        let bytes = Rc::new(RefCell::new(bytes));
        let option = ["-a", "-aw"][random.below(2)];
        let (status, said) = run(&[option], &bytes, 0..0);
        let said = format!("{round} {is_wide} {damage:?} {option}\n{said}");
        if status
            .as_ref()
            .is_err_and(|e| e.to_string().contains("root dir"))
        {
            // The first cluster of the root directory is free, and holds no entries.
            for (table, before) in before.iter().enumerate() {
                let gone = lost(before, &find(&bytes.borrow(), table));
                assert!(gone.is_empty(), "lost {gone:?}\n{said}");
            }
            continue;
        }
        assert!(status.is_ok(), "{status:?} {said}");
        let after = find(&bytes.borrow(), 0);
        for old in &before {
            let mut gone: Vec<_> = old.texts.difference(&after.texts).collect();
            if said.contains("in place.") {
                // A root directory that is shared, or full, takes no more files. Then the
                // clusters stay as they are.
                let bytes = bytes.borrow();
                gone.retain(|text| {
                    let n: usize = text[4..].parse().unwrap();
                    get(&bytes, 0, n) == 0 || !bytes[place(n)..].starts_with(text.as_bytes())
                });
            }
            assert!(gone.is_empty(), "lost {gone:?}\n{said}");
        }
        let used = usize::from(said.contains("Using second FAT."));
        for n in 2..CLUSTERS + 2 {
            // A mark stays, unless only the table that is not used has it, and the other
            // one says that a file goes on here.
            let marks = [used, 1 - used].map(|table| get(&old, table, n) == BAD);
            let must = marks[0] || marks[1] && get(&old, used, n) == 0;
            for table in 0..2 {
                let is_marked = get(&bytes.borrow(), table, n) == BAD;
                assert!(is_marked || !must, "mark of {n} lost\n{said}");
                assert!(
                    !is_marked || marks.contains(&true),
                    "mark of {n} new\n{said}"
                );
            }
        }
        let gone = lost(&before[used], &after);
        assert!(gone.is_empty(), "lost {gone:?}\n{said}");

        let done = label(&bytes, b"LATE       ");
        let labeled = find(&bytes.borrow(), 0);
        let gone = lost(&after, &labeled);
        assert!(gone.is_empty(), "label lost {gone:?}\n{said}");
        let (status, again) = run(&["-n"], &bytes, 0..0);
        // Without room for copies, or for more files, something is found again.
        let texts = [&said, &again];
        let has_no_room = |text: &&String| {
            text.contains("There is no room for a copy") || text.contains("in place.")
        };
        // Two files that keep each other from a cluster of their own stay as they are.
        let is_refused = |text: &&String| text.contains("belongs to another file too");
        let is_kept = texts.iter().any(is_refused);
        let is_left = is_kept || is_full && texts.iter().any(has_no_room);
        let status = status.unwrap();
        assert!(status == 0 || is_left, "{said}\n{again}");
        kept += usize::from(status != 0 && is_kept && !is_full);
        let is_full_root = |e: &io::Error| e.to_string().contains("root directory is full");
        let is_done = done.as_ref().map_or_else(is_full_root, |()| true);
        assert!(is_done || is_left, "{done:?} {said}");
    }
    assert!(
        kept <= ROUNDS / 1000,
        "{kept} volumes could not be repaired"
    );
}

#[test]
fn a_volume_that_ends_in_its_last_sector_is_refused() {
    let mut build = Builder::new();
    build.0.pop();
    let (status, said) = run(&["-n"], &Rc::new(RefCell::new(build.0)), 0..0);
    let text = status.unwrap_err().to_string();
    assert!(text.contains("Failed to read sector"), "{text} {said}");
}
