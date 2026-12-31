//! Fast commits as Linux writes them, made up here from a model that changes at random: the
//! replay gives the volume that the model has, also when it is cut short, and it does no harm
//! where the log is damaged.
use super::super::files::Use;
use super::super::layout::*;
use super::super::*;
use super::cuts::{cut, kept, made, Case, Chance, Folder, Image, Thing, Tree};
use super::fast::{ADD, CUT, END, HEAD, INODE, LINK, MAKE, PAD, UNLINK};
use super::journal::{put_high, Log};
use super::tests::asks;
use super::{check, Event, Halt, Mode};
use crate::crc::crc32c;
use crate::features::{CLUSTERS, DIR_INDEX, DIR_NLINK, EXTRA_ISIZE, EXT_ATTR, FAST_COMMIT};
use crate::tape::record;
use crate::Format;
use std::collections::BTreeSet;

const FOLDERS: [&[u8]; 5] = [
    b"",
    b"/a folder/deep/deeper",
    b"/many",
    b"/zone",
    b"/zone/inner",
];
const TIME: usize = 1_750_000_000;
const EXTENT_LIST: usize = 0x8_0000;

/// The blocks of a file: from which one on, how many, where, and whether they were never written.
type Range = (usize, usize, Option<(usize, bool)>);
#[derive(Clone)]
struct Node {
    raw: Vec<u8>,
    /// Where each block lies, and whether it was never written.
    lay: BTreeMap<usize, (usize, bool)>,
    data: Vec<u8>,
}
struct Model<'a> {
    f: &'a mut File,
    size: usize,
    ratio: usize,
    chance: Chance,
    log: Log,
    tree: Tree,
    numbers: BTreeMap<Vec<u8>, usize>,
    nodes: BTreeMap<usize, Node>,
    inodes: Vec<usize>,
    clusters: Vec<usize>,
    /// What was given back since the last commit.
    waiting: (Vec<usize>, Vec<usize>),
    /// The blocks of the area so far, the one that is being filled, and the checksum of those
    /// that are full.
    pages: Vec<Vec<u8>>,
    page: Vec<u8>,
    sum: u32,
    /// The files without a name that are open, and the directories that were made.
    open: Vec<(usize, Thing)>,
    folders: Vec<Vec<u8>>,
}

/// The volume of a case, with a log of one transaction, and the model of it.
fn begin<'a>(image: &'a mut Image, case: &Case, folder: &Folder, seed: u64) -> Model<'a> {
    let tree = made(case, folder, image);
    let f = &mut image.f;
    let disk = Disk::open(f, How::default()).unwrap();
    let inode = disk.inode(f, 8).unwrap();
    let mut places = Vec::new();
    for run in disk.map(f, 8, &inode).unwrap() {
        if let Use::Data(_) = run.place {
            places.extend(run.block..run.block + run.count);
        }
    }
    let mut head = disk.block(f, places[0]).unwrap();
    let sums = disk.restrict() & METADATA_SUMS != 0;
    // Its features, the number of the first transaction, and where that is.
    put_high(&mut head, 0x28, 1 | 32 | if sums { 16 } else { 0 });
    put_high(&mut head, 24, 1);
    put_high(&mut head, 28, 1);
    let mut log = Log::new(head, places);
    log.sign();
    assert!(log.fast > 1);
    write(f, log.places[0] * disk.size, &log.head).unwrap();
    let at = disk.group(f, 0).unwrap().table;
    let same = disk.block(f, at).unwrap();
    let pages = log.transaction(1, &[(at, same)], TIME).unwrap();
    for (page, place) in pages.iter().zip(&log.places[1..]) {
        write(f, place * disk.size, page).unwrap();
    }
    let mut sb = disk.sb.clone();
    let needs = disk.incompat() | NEEDS_RECOVERY;
    put32(&mut sb, 96, needs);
    if sums {
        let sum = crc32c(u32::MAX, &sb[..1020]);
        put32(&mut sb, 1020, sum as usize);
    }
    write(f, 1024, &sb).unwrap();
    let (mut inodes, mut clusters) = (Vec::new(), Vec::new());
    for g in 0..disk.count {
        let group = disk.group(f, g).unwrap();
        let map = disk.inode_map(f, g, &group).unwrap();
        let free = |map: &[u8], i: usize| map[i / 8] >> (i % 8) & 1 == 0;
        inodes.extend(
            (0..disk.ipg)
                .filter(|&i| free(&map, i))
                .map(|i| g * disk.ipg + i + 1),
        );
        let map = disk.block_map(f, g, &group).unwrap();
        let span = disk.span(g);
        let places = (0..span.len() / disk.ratio).filter(|&i| free(&map, i));
        clusters.extend(places.map(|i| span.start + i * disk.ratio));
    }
    let mut numbers = BTreeMap::new();
    for path in tree.keys() {
        let mut n = 2;
        for name in path.split(|&c| c == b'/').skip(1) {
            n = disk.find(f, n, name).unwrap().unwrap();
        }
        numbers.insert(path.clone(), n);
    }
    let mut chance = Chance(seed);
    for list in [&mut clusters, &mut inodes] {
        // The first ones get taken first, but not in order.
        for i in 1..list.len() {
            let j = i - chance.below(i.min(9) + 1);
            list.swap(i, j);
        }
        list.reverse();
    }
    let mut nodes = BTreeMap::new();
    for (path, &n) in &numbers {
        let raw = disk.inode(f, n).unwrap();
        if files::mode(&raw) >> 12 != 8 || nodes.contains_key(&n) {
            continue;
        }
        let mut lay = BTreeMap::new();
        for run in disk.map(f, n, &raw).unwrap() {
            if let Use::Data(first) = run.place {
                lay.extend((0..run.count).map(|i| (first + i, (run.block + i, run.unwritten))));
            }
        }
        let data = tree[path].data.clone();
        nodes.insert(n, Node { raw, lay, data });
    }
    let mut model = Model {
        size: disk.size,
        ratio: disk.ratio,
        f,
        chance,
        log,
        tree,
        numbers,
        nodes,
        inodes,
        clusters,
        waiting: Default::default(),
        pages: Vec::new(),
        page: Vec::new(),
        sum: 0,
        open: Vec::new(),
        folders: Vec::new(),
    };
    let mut head = vec![0; 8];
    head[4] = 2;
    model.say(HEAD, &head);
    model
}

impl Model<'_> {
    /// Add a record to the area.
    fn say(&mut self, kind: usize, value: &[u8]) {
        // The end of a commit must fit as well.
        if self.page.len() + value.len() + 16 > self.size {
            let left = self.size - self.page.len();
            if left >= 4 {
                self.tag(PAD, left - 4);
            }
            let end = self.page.len();
            self.page.resize(self.size, 0);
            // Bytes that are too few for a record can be left out of the sum.
            let summed = if left < 4 && self.chance.below(2) == 0 {
                end
            } else {
                self.size
            };
            self.sum = crc32c(self.sum, &self.page[..summed]);
            self.pages.push(std::mem::take(&mut self.page));
        }
        self.tag(kind, value.len());
        self.page.extend(value);
    }
    fn tag(&mut self, kind: usize, length: usize) {
        self.page.extend((kind as u16).to_le_bytes());
        self.page.extend((length as u16).to_le_bytes());
    }
    /// End a commit: from here on it counts.
    fn commit(&mut self) {
        let left = self.size - self.page.len();
        self.tag(END, left - 4);
        self.page.extend(2u32.to_le_bytes());
        let sum = crc32c(self.sum, &self.page);
        self.page.extend(sum.to_le_bytes());
        self.page.resize(self.size, 0);
        self.sum = 0;
        self.pages.push(std::mem::take(&mut self.page));
        let (inodes, clusters) = std::mem::take(&mut self.waiting);
        self.inodes.extend(inodes);
        self.clusters.extend(clusters);
    }
    /// Write the area, and give the files that there are then.
    fn end(self) -> Tree {
        assert!(self.page.is_empty());
        assert!(self.pages.len() < self.log.fast, "{}", self.pages.len());
        for (page, place) in self.pages.iter().zip(&self.log.places[self.log.end + 1..]) {
            write(self.f, place * self.size, page).unwrap();
        }
        self.tree
    }
    fn say_name(&mut self, kind: usize, path: &[u8], n: usize) {
        let (above, name) = parted(path);
        let above = if above.is_empty() {
            2
        } else {
            self.numbers[above]
        };
        let mut value = Vec::new();
        value.extend((above as u32).to_le_bytes());
        value.extend((n as u32).to_le_bytes());
        value.extend(name);
        self.say(kind, &value);
    }
    fn say_inode(&mut self, n: usize) {
        self.say_raw(n, &self.nodes[&n].raw.clone());
    }
    fn say_raw(&mut self, n: usize, raw: &[u8]) {
        let mut value = (n as u32).to_le_bytes().to_vec();
        value.extend(raw);
        // Where an index lies that was never written, and how many blocks there are with it.
        for at in (4 + 28..4 + 32).chain(4 + 48..4 + 100) {
            value[at] = self.chance.below(256) as u8;
        }
        self.say(INODE, &value);
    }
    fn say_range(&mut self, n: usize, (first, count, place): Range) {
        let mut value = Vec::new();
        value.extend((n as u32).to_le_bytes());
        value.extend((first as u32).to_le_bytes());
        match place {
            Some((at, unwritten)) => {
                let count = count + if unwritten { 32768 } else { 0 };
                value.extend((count as u16).to_le_bytes());
                value.extend([0; 2]);
                value.extend((at as u32).to_le_bytes());
                self.say(ADD, &value);
            }
            None => {
                value.extend((count as u32).to_le_bytes());
                self.say(CUT, &value);
            }
        }
    }
    /// Have the tree say what an inode is now.
    fn show(&mut self, n: usize) {
        let node = &self.nodes[&n];
        for (path, _) in self.numbers.iter().filter(|(_, &m)| m == n) {
            let thing = self.tree.entry(path.clone()).or_default();
            thing.inode = kept(&node.raw);
            thing.data.clone_from(&node.data);
        }
    }
    fn touch(&mut self, n: usize) {
        let now = TIME + self.chance.below(1000);
        put32(&mut self.nodes.get_mut(&n).unwrap().raw, 12, now);
    }
    /// The path of a file, and its number.
    fn some_file(&mut self) -> (Vec<u8>, usize) {
        let files = self.numbers.iter();
        let files: Vec<_> = files.filter(|(_, n)| self.nodes.contains_key(n)).collect();
        let (path, &n) = files[self.chance.below(files.len())];
        (path.clone(), n)
    }
    fn new_path(&mut self) -> Vec<u8> {
        let i = self.chance.below(FOLDERS.len() + self.folders.len());
        let new = |i: usize| self.folders[i - FOLDERS.len()].as_slice();
        let folder = FOLDERS.get(i).copied().unwrap_or_else(|| new(i));
        let folder = folder.to_vec();
        let i = self.chance.below(1 << 30);
        let more = "x".repeat(self.chance.below(40));
        [&folder, format!("/new {i} {more}").as_bytes()].concat()
    }
    fn create(&mut self) -> usize {
        let n = self.new_inode();
        let path = self.new_path();
        self.say_inode(n);
        self.say_name(MAKE, &path, n);
        self.say_inode(n);
        self.numbers.insert(path, n);
        self.show(n);
        n
    }
    /// Make a file that never had a name.
    fn nameless(&mut self) {
        let n = self.new_inode();
        put(&mut self.nodes.get_mut(&n).unwrap().raw, 26, 0);
        self.open.push((n, Thing::default()));
        self.fill(n, 0, 3, false);
    }
    /// Take the only name of a file that stays open.
    fn hold(&mut self, path: &[u8], n: usize) {
        self.numbers.remove(path);
        let thing = self.tree.remove(path).unwrap();
        self.say_name(UNLINK, path, n);
        put(&mut self.nodes.get_mut(&n).unwrap().raw, 26, 0);
        self.say_inode(n);
        self.open.push((n, thing));
    }
    /// Give a file without a name one.
    fn give_name(&mut self, n: usize, thing: Thing) {
        let path = self.new_path();
        put(&mut self.nodes.get_mut(&n).unwrap().raw, 26, 1);
        self.say_name(LINK, &path, n);
        self.say_inode(n);
        self.tree.insert(path.clone(), thing);
        self.numbers.insert(path, n);
        self.show(n);
    }
    fn make_folder(&mut self) {
        let (n, path) = (self.new_inode(), self.new_path());
        let mut raw = self.nodes.remove(&n).unwrap().raw;
        put(&mut raw, 0, 0o40750);
        put(&mut raw, 26, 2);
        put32(&mut raw, 4, self.size);
        self.say_raw(n, &raw);
        self.say_name(MAKE, &path, n);
        self.say_raw(n, &raw);
        let mut thing = self.tree[FOLDERS[1]].clone();
        thing.inode = kept(&raw);
        self.tree.insert(path.clone(), thing);
        self.numbers.insert(path.clone(), n);
        self.folders.push(path);
    }
    fn new_inode(&mut self) -> usize {
        let n = self.inodes.pop().unwrap();
        let any = self.nodes.values().next().unwrap();
        let mut raw = vec![0; any.raw.len()];
        put(&mut raw, 0, 0o100640);
        put(&mut raw, 26, 1);
        put32(&mut raw, 16, TIME);
        // The user, and the generation.
        put(&mut raw, 2, 1000);
        let generation = self.chance.below(1 << 30);
        put32(&mut raw, 100, generation);
        if any.raw.len() > 128 {
            put(&mut raw, 128, 32);
        }
        if long(&any.raw, 32) & EXTENT_LIST != 0 {
            put32(&mut raw, 32, EXTENT_LIST);
            put(&mut raw, 40, 0xf30a);
            put(&mut raw, 44, 4);
        }
        let node = Node {
            raw,
            lay: BTreeMap::new(),
            data: Vec::new(),
        };
        self.nodes.insert(n, node);
        self.touch(n);
        n
    }
    /// Write to some blocks of a file, or only give it the blocks.
    fn fill(&mut self, n: usize, first: usize, count: usize, unwritten: bool) {
        let node = &self.nodes[&n];
        let unwritten = unwritten && long(&node.raw, 32) & EXTENT_LIST != 0;
        let mut lay = node.lay.clone();
        let mut data = node.data.clone();
        let (size, ratio) = (self.size, self.ratio);
        let end = (first + count) * size;
        data.resize(data.len().max(end - self.chance.below(size)), 0);
        for i in first..first + count {
            let begin = i - i % ratio;
            let inside = (begin..begin + ratio).find_map(|k| Some(lay.get(&k)?.0 - (k - begin)));
            let place = inside.unwrap_or_else(|| self.clusters.pop().unwrap()) + i % ratio;
            let was = lay.get(&i).copied();
            if unwritten && was.is_some() {
                continue;
            }
            lay.insert(i, (place, unwritten));
            let mut block = vec![(self.chance.below(255) + 1) as u8; size];
            if !unwritten {
                let until = ((i + 1) * size).min(data.len());
                let part = &mut data[i * size..until];
                part.copy_from_slice(&block[..part.len()]);
                block[part.len()..].fill(0);
            }
            write(self.f, place * size, &block).unwrap();
        }
        self.set(n, lay, data);
    }
    /// Take a part out of a file, or all from there on.
    fn dig(&mut self, n: usize, first: usize, count: Option<usize>) {
        let node = &self.nodes[&n];
        let (mut lay, mut data) = (node.lay.clone(), node.data.clone());
        let size = self.size;
        match count {
            Some(count) => {
                lay.retain(|i, _| !(first..first + count).contains(i));
                let end = ((first + count) * size).min(data.len());
                data[(first * size).min(end)..end].fill(0);
            }
            None => {
                data.truncate(first * size);
                lay.retain(|&i, _| i < first);
            }
        }
        // A cluster goes with its last block.
        let of = |lay: &BTreeMap<usize, (usize, bool)>| -> BTreeSet<usize> {
            lay.iter().map(|(i, at)| at.0 - i % self.ratio).collect()
        };
        let gone: Vec<_> = of(&node.lay).difference(&of(&lay)).copied().collect();
        self.waiting.1.extend(gone);
        self.set(n, lay, data);
        let count = count.unwrap_or(0x7fff_ffff);
        self.say_range(n, (first, count, None));
        self.say_inode(n);
    }
    /// Give a file its blocks and what it holds, with the records for that.
    fn set(&mut self, n: usize, lay: BTreeMap<usize, (usize, bool)>, data: Vec<u8>) {
        let mut runs: Vec<(usize, usize, (usize, bool))> = Vec::new();
        let old = &self.nodes[&n].lay;
        for (&i, &(at, unwritten)) in lay.iter().filter(|(i, now)| old.get(i) != Some(now)) {
            match runs.last_mut() {
                Some((first, count, (place, same)))
                    if *first + *count == i && *place + *count == at && *same == unwritten =>
                {
                    *count += 1;
                }
                _ => runs.push((i, 1, (at, unwritten))),
            }
        }
        let node = self.nodes.get_mut(&n).unwrap();
        put32(&mut node.raw, 4, data.len());
        (node.lay, node.data) = (lay, data);
        self.touch(n);
        for (first, count, place) in runs {
            self.say_range(n, (first, count, Some(place)));
        }
        self.say_inode(n);
        self.show(n);
    }
    fn link(&mut self, n: usize) {
        let path = self.new_path();
        let raw = &mut self.nodes.get_mut(&n).unwrap().raw;
        let links = word(raw, 26);
        put(raw, 26, links + 1);
        self.touch(n);
        self.say_name(LINK, &path, n);
        self.say_inode(n);
        let old = self.numbers.iter().find(|(_, &m)| m == n).unwrap().0;
        let thing = self.tree[old].clone();
        self.tree.insert(path.clone(), thing);
        self.numbers.insert(path, n);
        self.show(n);
    }
    /// Take a name away. The answer is the inode that has more of them.
    fn unlink(&mut self, path: &[u8]) -> Option<usize> {
        let n = self.numbers.remove(path).unwrap();
        self.tree.remove(path);
        self.say_name(UNLINK, path, n);
        let node = self.nodes.get_mut(&n).unwrap();
        let links = word(&node.raw, 26) - 1;
        put(&mut node.raw, 26, links);
        if links > 0 {
            return Some(n);
        }
        let node = self.nodes.remove(&n).unwrap();
        let gone = node.lay.iter().map(|(i, at)| at.0 - i % self.ratio);
        let gone: BTreeSet<_> = gone.collect();
        self.waiting.1.extend(gone);
        self.waiting.0.push(n);
        None
    }
    fn rename(&mut self, from: &[u8], to: Vec<u8>) {
        let n = self.numbers[from];
        let old = self.numbers.get(&to).copied();
        if old == Some(n) {
            return;
        }
        if old.is_some() {
            if let Some(old) = self.unlink(&to) {
                self.touch(old);
                self.show(old);
                self.say_inode(old);
            }
        }
        self.say_name(LINK, &to, n);
        self.say_name(UNLINK, from, n);
        let thing = self.tree.remove(from).unwrap();
        self.numbers.remove(from);
        self.tree.insert(to.clone(), thing);
        self.numbers.insert(to, n);
        self.touch(n);
        self.say_inode(n);
        self.show(n);
    }
    /// Do one thing at random. Those that are `safe` write over nothing that is there already.
    fn step(&mut self, safe: bool) {
        let (path, n) = self.some_file();
        match self.chance.below(if safe { 6 } else { 15 }) {
            0 => {
                let n = self.create();
                let (first, count) = (self.chance.below(3), self.chance.below(9) + 1);
                self.fill(n, first, count, false);
            }
            1 => {
                self.create();
            }
            2 => self.link(n),
            3 => {
                if let Some(n) = self.unlink(&path) {
                    self.touch(n);
                    self.say_inode(n);
                    self.show(n);
                }
            }
            4 => {
                let to = self.new_path();
                self.rename(&path, to);
            }
            5 => {
                let (to, _) = self.some_file();
                self.rename(&path, to);
            }
            6 => {
                let bits = 0o100000 | self.chance.below(0o1000);
                put(&mut self.nodes.get_mut(&n).unwrap().raw, 0, bits);
                self.touch(n);
                self.say_inode(n);
                self.show(n);
            }
            // Many pieces, so that the list of them grows.
            7 => {
                for _ in 0..self.chance.below(20) {
                    let (first, count) = (self.chance.below(400), self.chance.below(4) + 1);
                    let unwritten = self.chance.below(4) == 0;
                    self.fill(n, first, count, unwritten);
                }
            }
            8 => {
                let end = self.nodes[&n].data.len().div_ceil(self.size);
                let count = self.chance.below(5) + 1;
                self.fill(n, end, count, false);
            }
            9 => {
                let end = self.nodes[&n].data.len().div_ceil(self.size);
                let first = self.chance.below(end + 1);
                self.dig(n, first, None);
            }
            10 => self.nameless(),
            11 if word(&self.nodes[&n].raw, 26) == 1 => self.hold(&path, n),
            12 if !self.open.is_empty() => {
                let n = self.open[self.chance.below(self.open.len())].0;
                self.fill(n, 1, 4, false);
            }
            13 if !self.open.is_empty() => {
                let (n, thing) = self.open.pop().unwrap();
                self.give_name(n, thing);
            }
            14 if self.folders.len() < 3 && self.chance.below(3) == 0 => self.make_folder(),
            _ => {
                let end = self.nodes[&n].data.len() / self.size;
                let first = self.chance.below(end + 1);
                let count = self.chance.below(9) + 1;
                self.dig(n, first, Some(count));
            }
        }
    }
}
/// The folder of a path, and the name in it.
fn parted(path: &[u8]) -> (&[u8], &[u8]) {
    let at = path.iter().rposition(|&c| c == b'/').unwrap();
    (&path[..at], &path[at + 1..])
}

fn volumes() -> Vec<Case> {
    let old = Format {
        blocks: 8192,
        count: Some(512),
        per: Some(4096),
        compat: EXT_ATTR | DIR_INDEX | JOURNAL | FAST_COMMIT,
        incompat: FILETYPE,
        restrict: SPARSE | LARGE_FILE,
        journal: Some(1024),
        fast: Some(200),
        ..Format::default()
    };
    let new = Format {
        inode: 256,
        flex: 4,
        incompat: FILETYPE | EXTENTS | WIDE | FLEX,
        restrict: SPARSE | LARGE_FILE | METADATA_SUMS | EXTRA_ISIZE | DIR_NLINK,
        ..old.clone()
    };
    let all = [
        ("log-old", old.clone()),
        ("log-new", new.clone()),
        (
            "log-plain",
            Format {
                inode: 128,
                compat: new.compat & !DIR_INDEX,
                restrict: SPARSE | LARGE_FILE | GROUP_SUMS,
                ..new.clone()
            },
        ),
        (
            "log-clusters",
            Format {
                cluster: 4,
                blocks: 16384,
                per: Some(8192),
                restrict: new.restrict | CLUSTERS,
                ..new.clone()
            },
        ),
        (
            "log-large",
            Format {
                size: 4096,
                blocks: 4096,
                per: None,
                ..new.clone()
            },
        ),
        (
            "log-quota",
            Format {
                restrict: new.restrict | QUOTA,
                quotas: [true, true, false],
                ..new
            },
        ),
    ];
    let case = |(name, format)| Case::of(name, format);
    all.into_iter().map(case).collect()
}

/// Repair without questions, as a start does.
pub(super) fn replay(image: &mut Image) -> (std::result::Result<super::Report, String>, String) {
    let mut said = String::new();
    let request = super::Request {
        force: false,
        ..asks(Mode::Preen)
    };
    let done = check(&mut image.f, request, |_, event| {
        match event {
            Event::Problem(problem) => said.push_str(&format!("{}; ", problem.text)),
            Event::Forced(text) | Event::About(text) | Event::Told(text) => {
                said.push_str(&format!("{text}; "));
            }
            _ => {}
        }
        Ok(true)
    });
    (done.map_err(|e| e.to_string()), said)
}

#[test]
fn fast_commits_are_done() {
    let folder = Folder::new();
    let keep = std::env::var_os("FAST_KEEP").map(PathBuf::from);
    let seeds = std::env::var("FAST_SEEDS").map_or(6, |n| n.parse().unwrap());
    for case in volumes() {
        for seed in 1..=seeds {
            let mut image = Image::new(case.name);
            let mut model = begin(&mut image, &case, &folder, seed * 0x9e37_79b9);
            for _ in 0..4 {
                for _ in 0..10 {
                    model.step(false);
                }
                if seed % 3 == 1 && model.pages.len() < 40 {
                    // Enough names for more blocks of a folder and of its index.
                    let n = model.create();
                    for _ in 0..150 {
                        model.link(n);
                    }
                }
                model.commit();
                if model.pages.len() > 120 {
                    break;
                }
            }
            let expected = model.end();
            if let Some(keep) = &keep {
                fs::write(keep.join(format!("{}-{seed}", case.name)), image.bytes()).unwrap();
            }
            let (done, said) = replay(&mut image);
            let name = format!("{} {seed}: {said}", case.name);
            let done = done.unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(done.halted.is_none() && !done.errors, "{name}");
            // The check finds nothing but the quota.
            let skips = case.name != "log-quota";
            assert_eq!(done.skipped, skips, "{name}");
            if skips {
                assert!(said.is_empty(), "{name}");
            }
            assert!(!said.contains("cannot be true"), "{name}");
            let whole = image.whole(&expected);
            whole.unwrap_or_else(|text| panic!("{name}: {text}"));
        }
    }
}

/// The replay writes to the log before it writes to any place, and a commit that was not
/// finished does not count. The start after a cut checks the volume, which the one with quota
/// shows: what its files count is wrong until then.
#[test]
fn a_replay_of_fast_commits_that_is_cut_short_goes_on() {
    let folder = Folder::new();
    for case in volumes() {
        if case.name == "log-large" {
            continue;
        }
        let mut image = Image::new(case.name);
        let mut model = begin(&mut image, &case, &folder, 0x1234_5678);
        for _ in 0..12 {
            model.step(false);
        }
        model.make_folder();
        model.commit();
        let expected = model.tree.clone();
        for _ in 0..5 {
            model.step(true);
        }
        let end = model.pages.len();
        model.commit();
        // The last block of it never got to the disk.
        model.pages.truncate(end);
        model.end();
        let start = image.bytes();
        let ((done, said), steps) = record(|| replay(&mut image));
        let clean = case.name != "log-quota";
        assert!(done.is_ok_and(|done| done.skipped == clean), "{said}");
        image.at_start = true;
        image.whole(&expected).unwrap();
        let (cuts, bad) = cut(&mut image, &start, &steps, &expected, 1);
        assert!(cuts > 60, "{}: {cuts}", case.name);
        assert!(
            bad.is_empty(),
            "{}: {}",
            case.name,
            bad[..bad.len().min(4)].join("\n")
        );
    }
}

/// Records that are not true, some of them with a checksum that is. The check ends, and what it
/// leaves is whole, or it writes nothing.
#[test]
fn damaged_fast_commits_do_no_harm() {
    let folder = Folder::new();
    let rounds = std::env::var("FAST_ROUNDS").map_or(60, |n| n.parse().unwrap());
    let mut ends = [0; 3];
    for case in volumes() {
        let mut image = Image::new(case.name);
        let mut model = begin(&mut image, &case, &folder, 0x0bad_5eed);
        for _ in 0..3 {
            for _ in 0..8 {
                model.step(false);
            }
            model.commit();
        }
        let size = model.size;
        let area = model.log.places[model.log.end + 1..][..model.pages.len()].to_vec();
        model.end();
        let start = image.bytes();
        let mut chance = Chance(0x5eed);
        for round in 0..rounds {
            let mut bytes = start.clone();
            for _ in 0..chance.below(4) + 1 {
                let at = area[chance.below(area.len())] * size;
                let (fields, _) = super::fast::fields(&bytes[at..at + size]);
                // Where a field of a record begins: those hold the numbers.
                let mut places = Vec::new();
                let mut p = at;
                for (_, value) in &fields {
                    places.extend((0..(4 + value.len()).min(40)).map(|i| p + i));
                    p += 4 + value.len();
                }
                if places.is_empty() {
                    continue;
                }
                let p = places[chance.below(places.len())];
                bytes[p] = match chance.below(3) {
                    0 => 0xff,
                    1 => bytes[p] ^ 1 << chance.below(8),
                    _ => chance.below(256) as u8,
                };
            }
            if round % 4 != 0 {
                sign(&mut bytes, &area, size);
            }
            image.hold(&bytes);
            for mode in [Mode::Read, Mode::Preen, Mode::Yes] {
                let done = check(&mut image.f, asks(mode), |_, _| Ok(true));
                match (mode, done) {
                    (Mode::Read, _) => assert!(image.bytes() == bytes, "it only looks"),
                    (Mode::Yes, Ok(report)) if report.halted.is_none() => {
                        ends[usize::from(report.errors)] += 1;
                        if report.errors {
                            // It says that it left something, such as a device that may be a file.
                            continue;
                        }
                        let mut left = String::new();
                        let again = check(&mut image.f, asks(Mode::Read), |_, event| {
                            if let Event::Problem(problem) = event {
                                left.push_str(&problem.text);
                            }
                            Ok(false)
                        });
                        assert!(
                            again.is_ok() && left.is_empty(),
                            "{} {round}: {left}",
                            case.name
                        );
                    }
                    (Mode::Yes, done) => {
                        ends[2] += 1;
                        let halt = done.map(|report| report.halted);
                        let halted = matches!(halt, Ok(Some(Halt::Journal)));
                        assert!(halted, "{} {round}", case.name);
                    }
                    _ => {}
                }
            }
        }
    }
    bu_sys::println!("{ends:?}");
    assert!(ends[0] > 100 && ends[1] < ends[0] / 10, "{ends:?}");
}
/// One record that cannot be true costs what hangs on it, and is not left out without a word.
#[test]
fn a_record_that_does_not_fit_costs_no_other() {
    let folder = Folder::new();
    for case in volumes() {
        let mut image = Image::new(case.name);
        let mut model = begin(&mut image, &case, &folder, 0x0dd_ba11);
        let n = model.create();
        model.fill(n, 0, 4, false);
        // Behind the end of the volume, of an inode that there is not, and in a file.
        model.say_range(n, (9, 2, Some((1 << 30, false))));
        model.say_range(1 << 30, (0, 1, None));
        model.say(
            MAKE,
            &[&(n as u32).to_le_bytes()[..], &[0xff; 4], b"name"].concat(),
        );
        let n = model.create();
        model.fill(n, 2, 3, false);
        model.commit();
        let expected = model.end();
        let (done, said) = replay(&mut image);
        let done = done.unwrap_or_else(|e| panic!("{}: {e}: {said}", case.name));
        assert!(done.halted.is_none() && !done.errors, "{said}");
        assert!(said.contains("3 records of the fast"), "{said}");
        image.whole(&expected).unwrap();
    }
}

/// Nothing is decided before the end: a file that has no name for a while is not gone, and it
/// needs no record of its inode for that.
#[test]
fn a_file_can_lose_its_last_name_and_get_another() {
    let folder = Folder::new();
    for case in volumes() {
        let mut image = Image::new(case.name);
        let mut model = begin(&mut image, &case, &folder, 0xface);
        let mut old = Vec::new();
        for i in 0..4 {
            // Those are on the disk, and have one name.
            let path = format!("/zone/y-{i}").into_bytes();
            old.push((model.numbers[&path], path));
        }
        // Another name, a name that comes back, and one in another commit.
        for (i, (n, path)) in old.into_iter().enumerate() {
            let new = [&b"/zone/again"[..], &path, b"/many/later", b""][i].to_vec();
            model.say_name(UNLINK, &path, n);
            if i == 2 {
                model.commit();
            }
            let thing = model.tree.remove(&path).unwrap();
            if new.is_empty() {
                // This one has no directory that there is, and the file is not freed for it.
                let name = [&[0xff; 4][..], &(n as u32).to_le_bytes(), b"lost"].concat();
                model.say(LINK, &name);
                continue;
            }
            model.say_name(LINK, &new, n);
            model.tree.insert(new, thing);
        }
        // The number of a file goes to a directory that is gone at the end.
        let (n, path) = (model.numbers[&b"/zone/y-4"[..]], b"/zone/y-4".to_vec());
        model.unlink(&path);
        let new = model.create();
        let raw = model.nodes[&new].raw.clone();
        let of = |dir: usize, name: &[u8]| {
            let dir = (dir as u32).to_le_bytes();
            [&dir[..], &(new as u32).to_le_bytes(), name].concat()
        };
        model.say(MAKE, &of(n, b"short"));
        model.say(LINK, &of(model.numbers[&b"/zone"[..]], b"stays"));
        model.say(UNLINK, &of(n, b"short"));
        let first = model.numbers.iter().find(|(_, &m)| m == new).unwrap().0;
        let thing = model.tree[&first.clone()].clone();
        model.tree.insert(b"/zone/stays".to_vec(), thing);
        put(&mut model.nodes.get_mut(&new).unwrap().raw, 26, 2);
        assert_eq!(word(&raw, 26), 1);
        model.say_inode(new);
        model.commit();
        let expected = model.end();
        let (done, said) = replay(&mut image);
        let done = done.unwrap_or_else(|e| panic!("{}: {e}: {said}", case.name));
        // Where the last one goes is nothing that a start decides.
        assert_eq!(done.halted, Some(Halt::Stopped), "{said}");
        assert!(said.contains("1 record of the fast"), "{said}");
        image
            .whole(&expected)
            .unwrap_or_else(|e| panic!("{}: {e}", case.name));
        // The one without a directory is in /lost+found.
        let disk = Disk::open(&mut image.f, How::default()).unwrap();
        let lost = disk.find(&mut image.f, 2, b"lost+found").unwrap().unwrap();
        let there = disk.entries(&mut image.f, lost, false).unwrap();
        assert_eq!(there.iter().filter(|e| e.name.starts_with(b"#")).count(), 1);
    }
}

/// A file that was open when it lost its name can be closed after the last transaction, and no
/// record says so. Its blocks can go to another file, so it is freed before that has them.
#[test]
fn the_blocks_of_a_closed_file_go_to_another() {
    let folder = Folder::new();
    // It has no checksums.
    let case = volumes().remove(0);
    let gone = b"/many/file-11".to_vec();
    for twice in [false, true] {
        let mut image = Image::new(case.name);
        let mut model = begin(&mut image, &case, &folder, 5);
        let n = model.numbers.remove(&gone).unwrap();
        model.tree.remove(&gone).unwrap();
        let node = model.nodes.remove(&n).unwrap();
        let (&first, &(place, _)) = node.lay.iter().next().unwrap();
        assert_eq!((first, model.ratio), (0, 1));
        model.clusters.push(place);
        let new = model.create();
        model.fill(new, 0, 1, false);
        assert_eq!(model.nodes[&new].lay[&0].0, place);
        model.commit();
        let expected = model.end();
        // The transaction before had it on the list, without its name.
        let disk = Disk::open(&mut image.f, How::default()).unwrap();
        let at = disk.inode_offset(&mut image.f, n).unwrap();
        let mut bytes = image.bytes();
        put(&mut bytes, at + 26, 0);
        // One that leads to itself is no list, and the check puts that right.
        put32(&mut bytes, at + 20, if twice { n } else { 0 });
        put32(&mut bytes, 1024 + 0xe8, n);
        // An older copy of the directory can be there as well.
        for i in 8..bytes.len() - 7 {
            if &bytes[i..i + 7] == b"file-11" && long(&bytes, i - 8) == n {
                put32(&mut bytes, i - 8, 0);
            }
        }
        image.hold(&bytes);
        let (done, said) = replay(&mut image);
        let done = done.unwrap_or_else(|e| panic!("{e}: {said}"));
        if twice {
            // The new file has a block that another still has: that is asked about.
            assert_eq!(done.halted, Some(Halt::Stopped), "{said}");
            let end = image.whole(&Tree::new()).unwrap_err();
            assert!(!end.starts_with("e2fsck"), "{end}");
            continue;
        }
        assert!(done.halted.is_none() && !done.errors, "{said}");
        assert!(!said.contains("cannot be true"), "{said}");
        image.whole(&expected).unwrap();
    }
}

/// Which letters are the same is not known here, so the log stays for Linux.
#[test]
fn a_directory_that_ignores_case_stops_the_replay() {
    let folder = Folder::new();
    for case in volumes() {
        let mut image = Image::new(case.name);
        let mut model = begin(&mut image, &case, &folder, 7);
        model.create();
        let n = model.numbers[&b"/zone"[..]];
        let mut raw = model.nodes.values().next().unwrap().raw.clone();
        put(&mut raw, 0, 0o40755);
        put32(&mut raw, 32, 1 << 30);
        model.say_raw(n, &raw);
        model.commit();
        model.end();
        for _ in 0..2 {
            let (done, said) = replay(&mut image);
            assert!(said.contains("ignores case"), "{said}");
            assert!(done.is_ok_and(|done| done.halted == Some(Halt::Journal)));
        }
        let report = check(&mut image.f, asks(Mode::Yes), |_, _| Ok(true));
        assert!(report.is_ok_and(|done| done.halted == Some(Halt::Journal)));
    }
}

/// A damaged directory can have an entry twice.
#[test]
fn a_name_that_is_there_twice_can_go() {
    let folder = Folder::new();
    // Its directories have no checksums, and no index.
    let case = volumes().remove(2);
    let mut image = Image::new(case.name);
    let mut model = begin(&mut image, &case, &folder, 3);
    let path = b"/many/file-11".to_vec();
    let n = model.numbers[&path];
    model.say_name(UNLINK, &path, n);
    model.commit();
    model.end();
    let mut bytes = image.bytes();
    let entry = |name: &[u8]| bytes.windows(7).position(|b| b == name).unwrap() - 8;
    let (from, to) = (entry(b"file-11"), entry(b"file-14"));
    bytes.copy_within(from..from + 4, to);
    bytes.copy_within(from + 8..from + 15, to + 8);
    image.hold(&bytes);
    let (done, said) = replay(&mut image);
    assert!(done.is_ok(), "{said}");
}

/// A log of any length could be made of one block.
#[test]
fn a_journal_does_not_have_a_block_twice() {
    let folder = Folder::new();
    let mut cases = volumes();
    // The inode of the journal has no checksum there, and its blocks are one extent.
    let case = cases.remove(2);
    let mut image = Image::new(case.name);
    let mut model = begin(&mut image, &case, &folder, 1);
    model.create();
    model.commit();
    model.end();
    let disk = Disk::open(&mut image.f, How::default()).unwrap();
    let mut inode = disk.inode(&mut image.f, 8).unwrap();
    let count = word(&inode, 56);
    assert_eq!((word(&inode, 42), word(&inode, 46), count % 2), (1, 0, 0));
    let half = count / 2;
    put(&mut inode, 42, 2);
    put(&mut inode, 56, half);
    let first: [u8; 12] = inode[52..64].try_into().unwrap();
    inode[64..76].copy_from_slice(&first);
    put32(&mut inode, 64, half);
    let at = disk.group(&mut image.f, 0).unwrap().table * disk.size + 7 * inode.len();
    let mut bytes = image.bytes();
    bytes[at..at + inode.len()].copy_from_slice(&inode);
    // The superblock has a copy of where the journal is.
    bytes[1024 + 0xfd] = 0;
    image.hold(&bytes);
    let (done, said) = replay(&mut image);
    let halted = done.map(|report| report.halted.is_some());
    assert!(halted != Ok(false), "{said}");
    assert!(image.bytes()[at..at + inode.len()] == inode[..]);
}

/// Give the commits the checksums that they had if this were true.
fn sign(bytes: &mut [u8], area: &[usize], size: usize) {
    let mut sum = 0;
    for at in area.iter().map(|at| at * size) {
        let block = &bytes[at..at + size];
        let (fields, end) = super::fast::fields(block);
        match fields.last() {
            Some(&(END, value)) => {
                let tail = end - value.len() + 4;
                sum = crc32c(sum, &block[..tail]);
                bytes[at + tail..at + tail + 4].copy_from_slice(&sum.to_le_bytes());
                sum = 0;
            }
            _ => sum = crc32c(sum, block),
        }
    }
}
