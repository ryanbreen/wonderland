//! What a check keeps of a volume in memory: which blocks something uses, and
//! what is known of each inode. A group takes room as its use demands, so that
//! an empty disk of many TiB costs little.
use std::collections::BTreeMap;
use std::ops::Range;

/// The most runs that a group keeps before it turns to a bitmap.
const RUNS: usize = 200;

enum Set {
    /// Where each run begins and ends, in order, with room between them.
    Runs(Vec<(u32, u32)>),
    Bits(Box<[u8]>),
}
/// Blocks that something uses.
pub(super) struct Blocks {
    first: usize,
    per: usize,
    groups: Vec<Set>,
}
/// Set the bits of a range.
pub(super) fn fill(map: &mut [u8], range: Range<usize>) {
    let mut at = range.start;
    while at < range.end {
        if at % 8 == 0 && range.end - at >= 8 {
            let bytes = (range.end - at) / 8;
            map[at / 8..at / 8 + bytes].fill(255);
            at += bytes * 8;
        } else {
            map[at / 8] |= 1 << (at % 8);
            at += 1;
        }
    }
}
/// The first bit from `at` on that has the value, or the end.
pub(super) fn seek(map: &[u8], mut at: usize, end: usize, value: bool) -> usize {
    let other = if value { 0 } else { 255 };
    while at < end {
        if at.is_multiple_of(8) && map[at / 8] == other {
            at += 8;
        } else if (map[at / 8] >> (at % 8) & 1 != 0) == value {
            return at;
        } else {
            at += 1;
        }
    }
    end
}
impl Blocks {
    pub fn new(first: usize, per: usize, count: usize) -> Self {
        Self {
            first,
            per,
            groups: (0..count).map(|_| Set::Runs(Vec::new())).collect(),
        }
    }
    /// Add blocks, and give `twice` the runs of those that were there before.
    pub fn claim(&mut self, block: usize, count: usize, mut twice: impl FnMut(Range<usize>)) {
        let (mut at, end) = (block - self.first, block - self.first + count);
        while at < end {
            let g = at / self.per;
            let base = g * self.per;
            let stop = end.min(base + self.per);
            let (a, b) = (at - base, stop - base);
            at = stop;
            let first = self.first + base;
            let set = &mut self.groups[g];
            if let Set::Runs(runs) = set {
                // The runs from `low` to `high` touch the new one.
                let low = runs.partition_point(|r| (r.1 as usize) < a);
                let high = runs.partition_point(|r| r.0 as usize <= b);
                let mut whole = (a as u32, b as u32);
                for run in &runs[low..high] {
                    let both = a.max(run.0 as usize)..b.min(run.1 as usize);
                    if !both.is_empty() {
                        twice(first + both.start..first + both.end);
                    }
                    whole = (whole.0.min(run.0), whole.1.max(run.1));
                }
                runs.splice(low..high, [whole]);
                if runs.len() > RUNS {
                    let mut bits = vec![0; self.per.div_ceil(8)].into_boxed_slice();
                    for run in runs.iter() {
                        fill(&mut bits, run.0 as usize..run.1 as usize);
                    }
                    *set = Set::Bits(bits);
                }
            } else if let Set::Bits(bits) = set {
                let mut i = seek(bits, a, b, true);
                while i < b {
                    let end = seek(bits, i, b, false);
                    twice(first + i..first + end);
                    i = seek(bits, end, b, true);
                }
                fill(bits, a..b);
            }
        }
    }
    pub fn has(&self, block: usize) -> bool {
        let at = block - self.first;
        let i = at % self.per;
        match &self.groups[at / self.per] {
            Set::Runs(runs) => {
                let next = runs.partition_point(|r| r.1 as usize <= i);
                runs.get(next).is_some_and(|r| r.0 as usize <= i)
            }
            Set::Bits(bits) => bits[i / 8] >> (i % 8) & 1 != 0,
        }
    }
    /// How many blocks there are.
    pub fn len(&self) -> usize {
        let count = |set: &Set| match set {
            Set::Runs(runs) => runs.iter().map(|r| (r.1 - r.0) as usize).sum(),
            Set::Bits(bits) => bits.iter().map(|b| b.count_ones() as usize).sum::<usize>(),
        };
        self.groups.iter().map(count).sum()
    }
    /// The runs of a range that are there, in order.
    pub fn within(&self, range: Range<usize>) -> Vec<Range<usize>> {
        let last = self.first + self.groups.len() * self.per;
        let (mut at, end) = (range.start.max(self.first), range.end.min(last));
        let mut found: Vec<Range<usize>> = Vec::new();
        while at < end {
            let g = (at - self.first) / self.per;
            let base = self.first + g * self.per;
            let (a, b) = (at - base, end.min(base + self.per) - base);
            let mut add = |a: usize, b: usize| match found.last_mut() {
                Some(run) if run.end == base + a => run.end = base + b,
                _ => found.push(base + a..base + b),
            };
            match &self.groups[g] {
                Set::Runs(runs) => runs[runs.partition_point(|r| r.1 as usize <= a)..]
                    .iter()
                    .take_while(|r| (r.0 as usize) < b)
                    .for_each(|r| add(a.max(r.0 as usize), b.min(r.1 as usize))),
                Set::Bits(bits) => {
                    let mut i = seek(bits, a, b, true);
                    while i < b {
                        let end = seek(bits, i, b, false);
                        add(i, end);
                        i = seek(bits, end, b, true);
                    }
                }
            }
            at = base + b;
        }
        found
    }
    /// The bitmap of a group, of as many bytes as asked.
    pub fn map(&self, g: usize, bytes: usize) -> Vec<u8> {
        let mut map = vec![0; bytes];
        match &self.groups[g] {
            Set::Runs(runs) => runs
                .iter()
                .for_each(|run| fill(&mut map, run.0 as usize..run.1 as usize)),
            Set::Bits(bits) => map[..bits.len()].copy_from_slice(bits),
        }
        map
    }
    /// The next blocks that nothing uses, from one on and then from the start, as
    /// many as follow each other and are wanted.
    pub fn gap(&self, from: usize, blocks: usize, want: usize) -> Option<Range<usize>> {
        let count = self.groups.len();
        let (start, i) = (
            (from - self.first) / self.per % count,
            (from - self.first) % self.per,
        );
        (0..=count).find_map(|k| {
            let g = (start + k) % count;
            let base = self.first + g * self.per;
            let end = self.per.min(blocks.saturating_sub(base));
            let map = self.map(g, self.per.div_ceil(8));
            let at = seek(&map, if k == 0 { i } else { 0 }, end, false);
            let last = seek(&map, at, end, true).min(at.saturating_add(want));
            (at < end).then_some(base + at..base + last)
        })
    }
    /// Take the blocks of a range out.
    pub fn remove(&mut self, range: Range<usize>) {
        for run in self.within(range) {
            for g in (run.start - self.first) / self.per..=(run.end - 1 - self.first) / self.per {
                let base = self.first + g * self.per;
                let (a, b) = (run.start.max(base) - base, (run.end - base).min(self.per));
                match &mut self.groups[g] {
                    Set::Runs(runs) => {
                        let low = runs.partition_point(|r| r.1 as usize <= a);
                        let high = runs.partition_point(|r| (r.0 as usize) < b);
                        let left = [(runs[low].0, a as u32), (b as u32, runs[high - 1].1)];
                        runs.splice(low..high, left.into_iter().filter(|r| r.0 < r.1));
                    }
                    Set::Bits(bits) => (a..b).for_each(|i| bits[i / 8] &= !(1 << (i % 8))),
                }
            }
        }
    }
    /// Take a block out.
    pub fn release(&mut self, block: usize) {
        let at = block - self.first;
        let i = at % self.per;
        match &mut self.groups[at / self.per] {
            Set::Runs(runs) => {
                let next = runs.partition_point(|r| r.1 as usize <= i);
                if let Some(&(a, b)) = runs.get(next).filter(|r| r.0 as usize <= i) {
                    let i = i as u32;
                    let left = [(a, i), (i + 1, b)].into_iter().filter(|r| r.0 < r.1);
                    runs.splice(next..=next, left);
                }
            }
            Set::Bits(bits) => bits[i / 8] &= !(1 << (i % 8)),
        }
    }
}

/// The lowest bits hold the type of an inode, as directory entries give it.
pub(super) const KIND: u8 = 7;
/// Something links to the inode, or did.
pub(super) const USED: u8 = 8;
/// Its fields hold what only its names can tell about.
pub(super) const ODD: u8 = 16;
/// It holds nothing, so that nothing is lost with it.
pub(super) const HOLLOW: u8 = 32;

/// How many links a count holds before it goes elsewhere.
const MANY: u8 = 255;
#[derive(Default)]
struct Nodes {
    state: Vec<u8>,
    /// How many links an inode says it has, and how many were found.
    said: Vec<u8>,
    found: Vec<u8>,
}
/// What is known of each inode.
pub(super) struct Inodes {
    per: usize,
    groups: Vec<Nodes>,
    many: [BTreeMap<usize, usize>; 2],
}
impl Inodes {
    pub fn new(per: usize, count: usize) -> Self {
        Self {
            per,
            groups: (0..count).map(|_| Nodes::default()).collect(),
            many: Default::default(),
        }
    }
    fn at(&self, n: usize) -> (usize, usize) {
        ((n - 1) / self.per, (n - 1) % self.per)
    }
    /// The state of an inode, and nothing for one that there is none of.
    pub fn state(&self, n: usize) -> u8 {
        if !(1..=self.per * self.groups.len()).contains(&n) {
            return 0;
        }
        let (g, i) = self.at(n);
        self.groups[g].state.get(i).copied().unwrap_or(0)
    }
    pub fn set(&mut self, n: usize, state: u8) {
        let (g, i) = self.at(n);
        let nodes = &mut self.groups[g];
        if i >= nodes.state.len() {
            for list in [&mut nodes.state, &mut nodes.said, &mut nodes.found] {
                list.resize(i + 1, 0);
            }
        }
        nodes.state[i] = state;
    }
    fn count(&self, n: usize, found: bool) -> usize {
        if !(1..=self.per * self.groups.len()).contains(&n) {
            return 0;
        }
        let (g, i) = self.at(n);
        let nodes = &self.groups[g];
        let list = if found { &nodes.found } else { &nodes.said };
        match list.get(i) {
            Some(&MANY) => self.many[usize::from(found)][&n],
            count => count.map_or(0, |&count| usize::from(count)),
        }
    }
    fn put(&mut self, n: usize, found: bool, count: usize) {
        if !(1..=self.per * self.groups.len()).contains(&n) {
            return;
        }
        let (g, i) = self.at(n);
        let state = self.state(n);
        self.set(n, state);
        let nodes = &mut self.groups[g];
        let list = if found {
            &mut nodes.found
        } else {
            &mut nodes.said
        };
        if count >= usize::from(MANY) {
            list[i] = MANY;
            self.many[usize::from(found)].insert(n, count);
        } else {
            list[i] = count as u8;
        }
    }
    pub fn said(&self, n: usize) -> usize {
        self.count(n, false)
    }
    pub fn found(&self, n: usize) -> usize {
        self.count(n, true)
    }
    pub fn say(&mut self, n: usize, count: usize) {
        self.put(n, false, count);
    }
    pub fn link(&mut self, n: usize) {
        self.put(n, true, self.found(n) + 1);
    }
    pub fn unlink(&mut self, n: usize) {
        self.put(n, true, self.found(n).saturating_sub(1));
    }
    /// How many inodes of a group something is known of.
    pub fn known(&self, g: usize) -> usize {
        self.groups[g].state.len()
    }
    /// The bitmap of a group, of as many bytes as asked.
    pub fn map(&self, g: usize, bytes: usize) -> Vec<u8> {
        let mut map = vec![0; bytes];
        for (i, state) in self.groups[g].state.iter().enumerate() {
            if state & USED != 0 {
                map[i / 8] |= 1 << (i % 8);
            }
        }
        map
    }
}

#[test]
fn claimed_blocks_are_told_from_free_ones() {
    let mut blocks = Blocks::new(1, 1000, 3);
    let mut twice = Vec::new();
    for (block, count) in [(1, 10), (20, 5), (11, 9), (995, 10), (24, 3)] {
        blocks.claim(block, count, |run| twice.push(run));
    }
    assert_eq!(twice, [24..25]);
    assert!(blocks.has(26) && !blocks.has(27) && blocks.has(1004) && !blocks.has(1005));
    assert_eq!(blocks.gap(30, 2500, 2000), Some(30..995));
    assert_eq!(blocks.gap(995, 1005, 3), Some(27..30));
    assert_eq!(blocks.len(), 36);
    assert_eq!(blocks.within(5..2000), [5..27, 995..1005]);
    // Single blocks turn the group into a bitmap.
    (100..700)
        .step_by(2)
        .for_each(|b| blocks.claim(b, 1, |run| twice.push(run)));
    blocks.claim(100, 2, |run| twice.push(run));
    assert_eq!(twice, [24..25, 100..101]);
    assert_eq!(blocks.within(26..105), [26..27, 100..103, 104..105]);
    assert_eq!(blocks.len(), 337);
    assert!(blocks.has(101) && blocks.has(698) && !blocks.has(699) && blocks.has(995));
    blocks.release(101);
    blocks.release(1000);
    assert!(!blocks.has(101) && blocks.has(102) && !blocks.has(1000));
    assert_eq!(blocks.within(990..1010), [995..1000, 1001..1005]);
    blocks.remove(600..1002);
    assert_eq!(
        blocks.within(590..1010),
        [590..591, 592..593, 594..595, 596..597, 598..599, 1002..1005]
    );
    blocks.claim(1010, 20, |_| {});
    blocks.remove(1012..1014);
    blocks.remove(1004..1011);
    assert_eq!(
        blocks.within(1000..2000),
        [1002..1004, 1011..1012, 1014..1030]
    );
}
#[test]
fn many_links_are_counted() {
    let mut nodes = Inodes::new(16, 2);
    nodes.set(20, USED | 1);
    (0..300).for_each(|_| nodes.link(20));
    nodes.say(20, 254);
    assert_eq!((nodes.found(20), nodes.said(20)), (300, 254));
    (0..100).for_each(|_| nodes.unlink(20));
    nodes.say(20, 70000);
    assert_eq!((nodes.found(20), nodes.said(20)), (200, 70000));
    assert_eq!((nodes.state(20), nodes.state(3)), (USED | 1, 0));
}
