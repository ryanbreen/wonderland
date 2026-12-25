//! Volumes in memory: a disk that does not give out a sector, and damage at random.
use super::{look, Console, Options, Parsed, OPTIONS};
use crate::{
    make::{self, Settings},
    volume::{word, Storage},
};
use std::{
    cell::RefCell,
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    io::{self, Result, Write},
    ops::Range,
    rc::Rc,
};

const SECTOR: usize = 512;
const ROOT: usize = 3 * SECTOR;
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
        let end = (pos + buf.len()).min(bytes.len());
        if pos < self.broken.end && end > self.broken.start {
            return Err(io::Error::other("broken"));
        }
        buf[..end - pos].copy_from_slice(&bytes[pos..end]);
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
    check(args, Box::new(Disk { bytes, broken }))
}
fn check(args: &[&str], disk: Box<dyn Storage>) -> (Result<u8>, String) {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let parsed: Parsed<'_> = bu_opt::getopt_native(OPTIONS, &args).unwrap();
    let set = Options::new(&parsed).ok().unwrap();
    let said = Said::default();
    let mut ask = Console::to(Box::new(said.clone()));
    let status = look(set, disk, OsStr::new("disk"), &mut ask);
    let text = String::from_utf8_lossy(&said.0.borrow()).into_owned();
    (status, text)
}

fn place(cluster: usize) -> usize {
    DATA + (cluster - 2) * SECTOR
}
fn get(bytes: &[u8], table: usize, n: usize) -> u16 {
    word(bytes, (1 + table) * SECTOR + n * 3 / 2) >> (n % 2 * 4) & MASK
}
fn set(bytes: &mut [u8], table: usize, n: usize, value: u16) {
    let at = (1 + table) * SECTOR + n * 3 / 2;
    let shift = n % 2 * 4;
    let new = word(bytes, at) & !(MASK << shift) | value << shift;
    bytes[at..at + 2].copy_from_slice(&new.to_le_bytes());
}

/// A small volume of 12 bits, and the next free cluster of it.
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
        let at = if dir == 0 { ROOT } else { place(dir) } + slot * 32;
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
        let (status, said) = check(&[option], Box::new(file));
        assert_eq!(status.unwrap(), 0, "{size}\n{said}");
    }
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

/// The texts in the clusters that files name by one of the tables.
fn texts(bytes: &[u8], table: usize) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut areas = vec![ROOT];
    while let Some(area) = areas.pop() {
        let end = if area == ROOT { DATA } else { area + SECTOR };
        for at in (area..end).step_by(32) {
            let entry = &bytes[at..at + 32];
            if matches!(entry[0], 0 | 0xe5 | b'.') || entry[11] & 8 != 0 {
                continue;
            }
            let is_dir = entry[11] & 0x10 != 0;
            let size = u32::from_le_bytes([entry[28], entry[29], entry[30], entry[31]]);
            let need = if is_dir {
                CLUSTERS
            } else {
                (size as usize).div_ceil(SECTOR)
            };
            let mut n = usize::from(word(entry, 26));
            let mut mine = BTreeSet::new();
            while (2..CLUSTERS + 2).contains(&n) && mine.len() < need && mine.insert(n) {
                let text = &bytes[place(n)..place(n) + 8];
                if text.starts_with(b"text") {
                    found.insert(String::from_utf8_lossy(text).into_owned());
                } else if is_dir && seen.insert(n) {
                    areas.push(place(n));
                }
                n = get(bytes, table, n).into();
            }
        }
    }
    found
}

#[test]
fn a_damaged_volume_is_sound_after_a_repair_and_no_text_is_lost() {
    let mut random = Random(20_261_224);
    for round in 0..3000 {
        let mut build = Builder::new();
        let mut places = Vec::new();
        let mut dirs = vec![(0, 0)];
        for i in 0..3 + random.below(12) {
            let which = random.below(dirs.len());
            let (dir, slot) = dirs[which];
            if slot == 15 {
                continue;
            }
            dirs[which].1 += 1;
            places.push(if dir == 0 { ROOT } else { place(dir) } + slot * 32);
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
        let is_full = random.below(4) == 0;
        if is_full {
            fill(&mut build, 63);
        }
        let Builder(mut bytes, next) = build;
        let mut damage = Vec::new();
        for _ in 0..=random.below(4) {
            let n = 2 + random.below(next);
            let at = places[random.below(places.len())];
            let value = [0, END, BAD, n as u16, 2 + random.below(next) as u16, 3000];
            let value = value[random.below(value.len())];
            match random.below(6) {
                0 | 1 => (0..2).for_each(|table| set(&mut bytes, table, n, value)),
                2 => set(&mut bytes, random.below(2), n, value),
                3 => bytes[at + 26..at + 28].copy_from_slice(&value.to_le_bytes()),
                4 => bytes[at + 28 + random.below(3)] ^= 1 << random.below(8),
                _ => bytes[at] = 0xe5,
            }
            damage.push((n, at, value));
        }
        let before: Vec<_> = (0..2).map(|table| texts(&bytes, table)).collect();
        let bytes = Rc::new(RefCell::new(bytes));
        let (status, said) = run(&["-a"], &bytes, 0..0);
        assert!(status.is_ok(), "{round} {damage:?} {status:?}\n{said}");
        let after = texts(&bytes.borrow(), 0);
        for old in before {
            let gone: Vec<_> = old.difference(&after).collect();
            assert!(gone.is_empty(), "{round} {damage:?} lost {gone:?}\n{said}");
        }
        let (status, again) = run(&["-n"], &bytes, 0..0);
        // Without room for copies, the same is found again.
        let expected = u8::from(is_full && again.contains("There is no room for a copy"));
        assert_eq!(
            status.unwrap(),
            expected,
            "{round} {damage:?}\n{said}\n{again}"
        );
    }
}
