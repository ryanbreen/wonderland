use super::*;
use std::collections::{BTreeMap, VecDeque};
use std::io::ErrorKind;

/// The most inodes that a check keeps track of.
const LIMIT: usize = 262144;

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Read,
    Yes,
    Preen,
    Ask,
}
/// What a checked filesystem has.
pub struct Counts {
    pub blocks: usize,
    pub inodes: usize,
    pub free: usize,
    pub unused: usize,
}
pub struct Report {
    pub label: Vec<u8>,
    pub stats: Counts,
    pub skipped: bool,
    pub errors: bool,
    pub modified: bool,
    /// The volume was marked as damaged or in use, or damage was repaired.
    pub repaired: bool,
    pub fragmented: usize,
}
fn bitmap(size: usize, count: usize, used: usize) -> Vec<u8> {
    let mut b = vec![255; size];
    for i in used..count {
        b[i / 8] &= !(1 << (i % 8))
    }
    b
}
fn inode(size: usize, block: usize, time: usize, root: bool) -> [u8; 128] {
    let mut b = [0; 128];
    put(&mut b, 0, if root { 0o40755 } else { 0o40700 });
    for off in [8, 12, 16] {
        put32(&mut b, off, time)
    }
    put32(&mut b, 4, size);
    put(&mut b, 26, if root { 3 } else { 2 });
    put32(&mut b, 28, size / 512);
    put32(&mut b, 40, block);
    b
}
fn dirent(b: &mut [u8], n: usize, name: &[u8]) {
    let len = b.len();
    put32(b, 0, n);
    put(b, 4, len);
    b[6] = name.len() as u8;
    b[7] = 2;
    b[8..8 + name.len()].copy_from_slice(name);
}
fn directory(size: usize, n: usize) -> Vec<u8> {
    let mut b = vec![0; size];
    dirent(&mut b[..12], n, b".");
    if n == 2 {
        dirent(&mut b[12..24], 2, b"..");
        dirent(&mut b[24..], 11, b"lost+found")
    } else {
        dirent(&mut b[12..], 2, b"..")
    }
    b
}
/// What the check reports while it runs, in the order of its passes.
pub enum Event<'a> {
    /// Why a check that was not asked for runs all the same.
    Forced(&'a str),
    Pass(u8),
    /// A repair too small to ask about. The answer says whether to make it.
    Note(&'a str),
    /// Something is wrong. The answer says whether to repair it.
    Problem {
        text: &'a str,
        repair: Repair,
    },
}
/// How a problem asks to be repaired.
#[derive(Clone, Copy, PartialEq)]
pub enum Repair {
    /// On the line of the problem, after this many spaces.
    Fix(usize),
    /// On a line of its own. A check that asks nothing keeps these to itself.
    Totals,
    /// The same, but a check that asks nothing must stop here.
    Unsafe,
    /// The missing directory lost+found.
    Create,
}
/// Tells the caller what the check finds, and remembers what was left.
struct Talk<F> {
    tell: F,
    label: Vec<u8>,
    errors: bool,
}
/// What is wrong with an inode itself: which one, what to say, how to ask, and
/// the bytes that repair it.
struct Fault {
    order: (usize, bool, usize, usize),
    /// The inode, if its type decides what is wrong with it.
    by_type: Option<usize>,
    text: String,
    edits: Vec<(usize, Vec<u8>)>,
}
/// A directory entry whose type is not the one its inode has.
struct Mistyped {
    node: usize,
    dir: usize,
    name: Vec<u8>,
    at: usize,
    was: u8,
    now: u8,
}
impl<F: FnMut(&[u8], Event) -> Result<bool>> Talk<F> {
    fn pass(&mut self, n: u8) -> Result<()> {
        (self.tell)(&self.label, Event::Pass(n)).map(|_| ())
    }
    /// Ask whether to repair a problem.
    fn ask(&mut self, text: &str, repair: Repair) -> Result<bool> {
        (self.tell)(&self.label, Event::Problem { text, repair })
    }
    /// The same for a problem that is an error while it stays.
    fn must(&mut self, text: &str, repair: Repair) -> Result<bool> {
        let fixed = self.ask(text, repair)?;
        self.errors |= !fixed;
        Ok(fixed)
    }
}
struct Scan {
    size: usize,
    blocks: usize,
    used: Vec<u8>,
    links: Vec<usize>,
    parents: Vec<usize>,
    children: VecDeque<usize>,
    dirs: Vec<bool>,
    /// The type of each inode, as directory entries give it.
    kinds: Vec<u8>,
    typed: bool,
    mistyped: Vec<Mistyped>,
    /// The name of each directory in its parent.
    names: BTreeMap<usize, Vec<u8>>,
    /// The number of data blocks of the current file, and the place after the
    /// last of them.
    data: usize,
    end: usize,
    /// The blocks of a group, the first block, and the places in a group that
    /// are kept for the group table to grow.
    room: Option<(usize, usize, std::ops::Range<usize>)>,
    root_space: Option<(usize, usize)>,
    lost: bool,
    dots: u8,
    fragmented: usize,
}
impl Scan {
    fn claim(&mut self, b: usize) -> Result<()> {
        if b >= self.blocks || bit(&self.used, b) {
            return Err(bad());
        }
        mark(&mut self.used, b);
        Ok(())
    }
    fn entries(&mut self, no: usize, block: usize, b: &[u8]) -> Result<()> {
        let mut off = 0;
        while off < b.len() {
            let e = &b[off..];
            if e.len() < 8 {
                return Err(bad());
            }
            let n = long(e, 0);
            let len = word(e, 4);
            let bytes = e[6] as usize;
            if len < 8 + bytes || len > e.len() || len % 4 != 0 || n >= self.links.len() {
                return Err(bad());
            }
            // Without the feature the type is the high byte of the length.
            if !self.typed && e[7] != 0 {
                return Err(bad());
            }
            if n != 0 {
                let name = &e[8..8 + bytes];
                if name.is_empty() || name.contains(&0) || name.contains(&b'/') {
                    return Err(bad());
                }
                self.links[n] += 1;
                if self.typed && e[7] != self.kinds[n] {
                    self.mistyped.push(Mistyped {
                        node: n,
                        dir: no,
                        name: name.to_vec(),
                        at: block * self.size + off + 7,
                        was: e[7],
                        now: self.kinds[n],
                    });
                }
                // The names of the directory itself and its parent end in a zero.
                if matches!(name, b"." | b"..") && e[8 + bytes] != 0 {
                    return Err(bad());
                }
                match name {
                    b"." => {
                        if n != no || self.dots != 0 || off != 0 {
                            return Err(bad());
                        }
                        self.dots = 1;
                    }
                    b".." => {
                        if self.parents[no] != n || self.dots != 1 {
                            return Err(bad());
                        }
                        self.dots = 2;
                    }
                    _ => {
                        if self.dots != 2 || n < 11 {
                            return Err(bad());
                        }
                        if no == 2 && name == b"lost+found" {
                            self.lost = true
                        }
                        if self.dirs[n] {
                            if self.parents[n] != 0 {
                                return Err(bad());
                            }
                            self.parents[n] = no;
                            self.children.push_back(n);
                            self.names.insert(n, name.to_vec());
                        }
                    }
                }
            }
            // An entry of no inode is free as a whole.
            let min = if n == 0 {
                0
            } else {
                (8 + bytes).next_multiple_of(4)
            };
            if no == 2 && self.root_space.is_none() && len >= min + 20 {
                self.root_space = Some((block * self.size + off, min))
            }
            off += len;
        }
        Ok(())
    }
    fn walk(
        &mut self,
        f: &mut File,
        no: usize,
        b: usize,
        (depth, first): (usize, usize),
        last: &mut Option<usize>,
    ) -> Result<usize> {
        if b == 0 {
            return Ok(0);
        }
        self.claim(b)?;
        // Blocks of pointers count as part of the run, as they do in the
        // original. The file with inode 7 only holds room to grow.
        if no == 7 {
            let (per, first, room) = self.room.as_ref().ok_or_else(bad)?;
            let at = b.checked_sub(*first).ok_or_else(bad)?;
            if depth < 2 && (!room.contains(&(at % per)) || (at < *per) != (depth == 1)) {
                return Err(bad());
            }
        } else {
            if let Some(prev) = *last {
                if prev != usize::MAX && prev + 1 != b {
                    self.fragmented += 1;
                    *last = Some(usize::MAX)
                }
            }
            if *last != Some(usize::MAX) {
                *last = Some(b)
            }
        }
        let mut count = 1;
        if depth > 0 {
            let span = (self.size / 4).pow(depth as u32 - 1);
            let pointers = read(f, b * self.size, self.size)?;
            for (i, c) in pointers.chunks_exact(4).enumerate() {
                let place = (depth - 1, first + i * span);
                count += self.walk(f, no, long(c, 0), place, last)?
            }
        } else {
            self.data += 1;
            self.end = first + 1;
            if self.dirs[no] {
                self.entries(no, b, &read(f, b * self.size, self.size)?)?;
                if self.dots != 2 {
                    return Err(bad());
                }
            }
        }
        Ok(count)
    }
    /// The data blocks of a directory whose map was walked before.
    fn blocks_of(&self, f: &mut File, node: &[u8], list: &mut Vec<usize>) -> Result<()> {
        fn follow(
            f: &mut File,
            size: usize,
            block: usize,
            depth: usize,
            list: &mut Vec<usize>,
        ) -> Result<()> {
            if block == 0 {
                return Ok(());
            }
            if depth == 0 {
                list.push(block);
                return Ok(());
            }
            for c in read(f, block * size, size)?.chunks_exact(4) {
                follow(f, size, long(c, 0), depth - 1, list)?
            }
            Ok(())
        }
        (0usize..15).try_for_each(|i| {
            let block = long(node, 40 + i * 4);
            follow(f, self.size, block, i.saturating_sub(11), list)
        })
    }
    /// The path of a directory.
    fn path(&self, dir: usize) -> String {
        let mut path = String::new();
        let mut n = dir;
        while n != 2 {
            let name = self.names.get(&n).map_or(String::new(), |v| visible(v));
            path = format!("/{name}{path}");
            n = self.parents[n];
        }
        if path.is_empty() {
            path.push('/');
        }
        path
    }
}
/// A name with its control characters and high bytes spelled out.
pub fn visible(name: &[u8]) -> String {
    let mut text = String::new();
    for &c in name {
        if c >= 128 {
            text += "M-";
        }
        match c & 127 {
            c @ (0..=31 | 127) => {
                text.push('^');
                text.push((c ^ 64) as char)
            }
            c => text.push(c as char),
        }
    }
    text
}
/// Whether the index of a large directory leads to each of its blocks once,
/// with hashes that ascend. The names behind them are not hashed again.
fn indexed(f: &mut File, size: usize, blocks: &[usize]) -> Result<bool> {
    let Some((&root, _)) = blocks.split_first() else {
        return Ok(false);
    };
    let root = read(f, root * size, size)?;
    let levels = root[30];
    if word(&root, 4) != 12
        || word(&root, 16) != size - 12
        || long(&root, 24) != 0
        || root[28] > 5
        || root[29] != 8
        || root[31] != 0
        || levels > 1
    {
        return Ok(false);
    }
    let mut seen = vec![false; blocks.len()];
    seen[0] = true;
    // Read the entries of one node, which begin at `at`.
    let mut node = |b: &[u8], at: usize, hashes: &mut Vec<usize>| {
        let (limit, count) = (word(b, at), word(b, at + 2));
        if limit != (size - at) / 8 || !(1..=limit).contains(&count) {
            return None;
        }
        let mut found = Vec::new();
        for i in 0..count {
            let block = long(b, at + 8 * i + 4);
            if i > 0 {
                hashes.push(long(b, at + 8 * i));
            }
            if block >= seen.len() || std::mem::replace(&mut seen[block], true) {
                return None;
            }
            found.push(block);
        }
        Some(found)
    };
    let mut top = Vec::new();
    let Some(next) = node(&root, 32, &mut top) else {
        return Ok(false);
    };
    let mut hashes = Vec::new();
    if levels == 0 {
        hashes = top;
    } else {
        for (i, &block) in next.iter().enumerate() {
            if i > 0 {
                hashes.push(top[i - 1]);
            }
            let b = read(f, blocks[block] * size, size)?;
            if long(&b, 0) != 0 || word(&b, 4) != size || node(&b, 8, &mut hashes).is_none() {
                return Ok(false);
            }
        }
    }
    // The lowest bit marks a hash that goes on from the block before.
    let ordered = hashes.windows(2).all(|w| w[0] & !1 <= w[1] & !1);
    Ok(ordered && seen.iter().all(|&s| s))
}
struct Group {
    base: usize,
    n: usize,
    bm: usize,
    im: usize,
    table: usize,
    blocks: Vec<u8>,
    /// The inode bitmap as stored, and what it should hold.
    nodes: Vec<u8>,
    live: Vec<u8>,
    /// The inodes of this group that are directories, counted from zero.
    dirs: Vec<usize>,
    /// What the block bitmap should hold.
    space: Vec<u8>,
}
impl Group {
    /// The count of directories among the inodes that `map` marks.
    fn directories(&self, map: &[u8]) -> usize {
        self.dirs.iter().filter(|&&i| bit(map, i)).count()
    }
}
/// Name what two bitmaps disagree on: a plus for what `live` alone holds, a
/// minus for what `stored` alone holds, and runs in parentheses.
fn differences(list: &mut String, base: usize, n: usize, stored: &[u8], live: &[u8]) {
    let sign = |i: usize| match (i < n && bit(live, i), i < n && bit(stored, i)) {
        (true, false) => Some('+'),
        (false, true) => Some('-'),
        _ => None,
    };
    let mut i = 0;
    while i < n {
        let Some(c) = sign(i) else {
            i += 1;
            continue;
        };
        let start = i;
        while sign(i + 1) == Some(c) {
            i += 1;
        }
        *list += &if start == i {
            format!(" {c}{}", base + i)
        } else {
            format!(" {c}({}--{})", base + start, base + i)
        };
        i += 1;
    }
}
fn has_super(mut g: usize) -> bool {
    if g <= 1 {
        return true;
    }
    for p in [3, 5, 7] {
        if g % p == 0 {
            while g % p == 0 {
                g /= p
            }
            return g == 1;
        }
    }
    false
}
/// Whether the other fields of a superblock can belong to a volume with only
/// the features that this check knows. One of them that cannot is damage, or
/// what a later format left there.
fn settled(sb: &[u8], blocks: usize, size: usize) -> bool {
    // Clusters are of one block.
    long(sb, 28) == long(sb, 24)
        && long(sb, 36) == long(sb, 32)
        && long(sb, 8) <= blocks / 2
        && (long(sb, 76) == 0 || long(sb, 84) == 11)
        // The room for the group table to grow belongs to inode 7.
        && word(sb, 206) <= if long(sb, 92) & 16 == 0 { 0 } else { size / 4 }
        // A journal, on another device or in an inode.
        && sb[208..228].iter().all(|&b| b == 0)
        && matches!(word(sb, 254), 0..=1024 if word(sb, 254).count_ones() < 2)
        && sb[372] < 32
        // The inodes of the quotas and of the list of orphans.
        && [576, 580, 620, 640].iter().all(|&at| long(sb, at) == 0)
}
pub fn check(
    f: &mut File,
    force: bool,
    mode: Mode,
    time: usize,
    tell: impl FnMut(&[u8], Event) -> Result<bool>,
) -> Result<Report> {
    let mut sb = read(f, 1024, 1024)?;
    let blocks = long(&sb, 4);
    let nodes = long(&sb, 0);
    let shift = long(&sb, 24);
    if word(&sb, 56) != 0xef53 {
        let text = "Bad magic number in super-block";
        return Err(Error::new(ErrorKind::InvalidData, text));
    }
    if long(&sb, 76) > 1
        || shift > 2
        || long(&sb, 96) & !2 != 0
        || long(&sb, 100) & !3 != 0
        || long(&sb, 92) & !0x38 != 0
    {
        return Err(bad());
    }
    let size = 1024 << shift;
    let per = long(&sb, 32);
    let first = long(&sb, 20);
    let ipg = long(&sb, 40);
    let isize = if long(&sb, 76) == 0 {
        128
    } else {
        word(&sb, 88)
    };
    if !(11..=LIMIT).contains(&nodes)
        || blocks < 8
        || blocks * size > 1usize << 32
        || blocks * size > bu_probe::size(f)? as usize
        || first != usize::from(size == 1024)
        || !(8..=size * 8).contains(&per)
        || !(8..=size * 8).contains(&ipg)
        || !isize.is_power_of_two()
        || !(128..=size).contains(&isize)
        || !settled(&sb, blocks, size)
    {
        return Err(bad());
    }
    let groups = (blocks - first).div_ceil(per);
    if groups > 512 || groups * ipg != nodes {
        return Err(bad());
    }
    let mut desc = read(f, (first + 1) * size, groups * 32)?;
    // Only a later format leaves the maps of a group unwritten.
    if desc.chunks_exact(32).any(|d| word(d, 18) & 3 != 0) {
        return Err(bad());
    }
    let mut report = Report {
        label: sb[120..136].split(|&b| b == 0).next().unwrap().to_vec(),
        stats: Counts {
            inodes: nodes,
            blocks,
            free: long(&sb, 12),
            unused: long(&sb, 16),
        },
        skipped: false,
        errors: false,
        modified: false,
        repaired: false,
        fragmented: 0,
    };
    let mut talk = Talk {
        tell,
        label: report.label.clone(),
        errors: false,
    };
    if !force {
        let state = word(&sb, 58);
        let (mounts, most) = (word(&sb, 52), word(&sb, 54));
        let (last, interval) = (long(&sb, 64), long(&sb, 68));
        // A mounted kernel keeps the groups' counts, and only sometimes the
        // volume's.
        let sum = |at| -> usize { desc.chunks_exact(32).map(|d| word(d, at)).sum() };
        let (free, unused) = (sum(12), sum(14));
        let odd = free.max(report.stats.free) > blocks
            || unused.max(report.stats.unused) > nodes
            || desc.chunks_exact(32).any(|d| word(d, 14) > ipg);
        let why = if state & 2 != 0 || odd {
            "contains a file system with errors".to_owned()
        } else if state & 1 == 0 {
            "was not cleanly unmounted".to_owned()
        } else if (1..32768).contains(&most) && mounts >= most {
            format!("has been mounted {mounts} times without being checked")
        } else if interval != 0 && time >= last + interval {
            let days = (time - last) / 86400;
            format!("has gone {days} days without being checked")
        } else {
            String::new()
        };
        if !why.is_empty() {
            (talk.tell)(&talk.label, Event::Forced(&why))?;
        } else {
            if mode != Mode::Read && (free, unused) != (report.stats.free, report.stats.unused) {
                put32(&mut sb, 12, free);
                put32(&mut sb, 16, unused);
                put32(&mut sb, 48, time);
                write(f, 1024, &sb)?;
                report.stats.free = free;
                report.stats.unused = unused;
            }
            report.skipped = true;
            return Ok(report);
        }
    }
    report.repaired = mode != Mode::Read && word(&sb, 58) & 1 == 0;
    let mut scan = Scan {
        size,
        blocks,
        used: vec![0; blocks.div_ceil(8)],
        links: vec![0; nodes + 1],
        parents: vec![0; nodes + 1],
        children: VecDeque::new(),
        dirs: vec![false; nodes + 1],
        kinds: vec![0; nodes + 1],
        typed: long(&sb, 96) & 2 != 0,
        mistyped: Vec::new(),
        names: BTreeMap::new(),
        data: 0,
        end: 0,
        room: None,
        root_space: None,
        lost: false,
        dots: 0,
        fragmented: 0,
    };
    let mut all = Vec::new();
    let mut addresses = vec![0; nodes + 1];
    let mut order = VecDeque::new();
    let mut faults = Vec::new();
    for g in 0..groups {
        let base = first + g * per;
        let n = per.min(blocks - base);
        let d = &desc[g * 32..];
        let (bm, im, table) = (long(d, 0), long(d, 4), long(d, 8));
        let len = (ipg * isize).div_ceil(size);
        if bm < base
            || im < base
            || table < base
            || bm >= base + n
            || im >= base + n
            || table + len > base + n
        {
            return Err(bad());
        }
        if long(&sb, 100) & 1 == 0 || has_super(g) {
            let copies = 1 + desc.len().div_ceil(size);
            if copies > n {
                return Err(bad());
            }
            for i in 0..copies {
                scan.claim(base + i)?
            }
        }
        scan.claim(bm)?;
        scan.claim(im)?;
        for i in 0..len {
            scan.claim(table + i)?
        }
        let nodes_map = read(f, im * size, size)?;
        let inodes = read(f, table * size, ipg * isize)?;
        let mut used = vec![0; size];
        let mut dirs = Vec::new();
        for (i, node) in inodes.chunks_exact(isize).enumerate() {
            let no = g * ipg + i + 1;
            let addr = table * size + i * isize;
            if no <= 10 {
                mark(&mut used, i);
            }
            let mode = word(node, 0) & 0xf000;
            if no <= 10 && no != 2 && (no != 7 || word(node, 0) == 0) {
                // Stop before changing allocations held by an unknown reserved
                // inode. Only its times may be set.
                if long(node, 0) != 0
                    || long(node, 4) != 0
                    || (1..=nodes).contains(&long(node, 20))
                    || node[24..120].iter().any(|&b| b != 0)
                {
                    return Err(bad());
                }
                continue;
            }
            // An inode is in use while something links to it, whatever its bit
            // says. The time of its deletion tells that it is not.
            let deleted = long(node, 20) != 0;
            if no > 10 && word(node, 26) == 0 {
                if !bit(&nodes_map, i) && !deleted && word(node, 0) != 0 {
                    faults.push(Fault {
                        order: (g, false, 0, no),
                        by_type: None,
                        text: format!("Deleted inode {no} has zero dtime."),
                        edits: vec![(addr + 20, (time as u32).to_le_bytes().to_vec())],
                    });
                    continue;
                }
                if !bit(&nodes_map, i) || deleted || node.iter().all(|&v| v == 0) {
                    continue;
                }
                return Err(bad());
            }
            // A small number there chains deleted files that are still open.
            if mode == 0 || deleted && long(node, 20) <= nodes {
                return Err(bad());
            }
            let extra = if isize > 128 { word(node, 128) } else { 0 };
            if extra % 4 != 0 || extra > isize - 128 {
                return Err(bad());
            }
            mark(&mut used, i);
            scan.kinds[no] = match mode {
                0x8000 => 1,
                0x4000 => 2,
                0x2000 => 3,
                0x6000 => 4,
                0x1000 => 5,
                0xc000 => 6,
                0xa000 => 7,
                _ => return Err(bad()),
            };
            addresses[no] = addr;
            if mode == 0x4000 {
                scan.dirs[no] = true;
                dirs.push(i)
            } else {
                order.push_back(no)
            }
        }
        all.push(Group {
            base,
            n,
            bm,
            im,
            table,
            blocks: read(f, bm * size, size)?,
            nodes: nodes_map,
            live: used,
            dirs,
            space: Vec::new(),
        })
    }
    if !scan.dirs[2] {
        return Err(bad());
    }
    scan.parents[2] = 2;
    order.push_front(2);
    let table = 1 + (groups * 32).div_ceil(size);
    let room = table..table + word(&sb, 206);
    scan.room = Some((per, first, room.clone()));
    // Traverse directories parent first. Each directory can enter the queue once.
    while let Some(no) = order.pop_front() {
        let addr = addresses[no];
        let node = read(f, addr, 128)?;
        let kind = word(&node, 0) & 0xf000;
        let ea = long(&node, 104);
        if ea != 0 {
            scan.claim(ea)?;
            let h = read(f, ea * size, 12)?;
            if long(&sb, 92) & 8 == 0
                || long(&h, 0) != 0xea020000
                || long(&h, 4) != 1
                || long(&h, 8) != 1
            {
                return Err(bad());
            }
        }
        // Extents, data inside the inode, encryption, and names without case
        // are of a later format, and the rest was never used. A value kept in
        // an inode of its own is a file, and an index belongs to a directory.
        let flags = long(&node, 32);
        if flags & 0x5008_2800 != 0
            || flags & 0x20_0000 != 0 && kind != 0x8000
            || flags & 0x1000 != 0 && kind != 0x4000
            || node[112..120].iter().any(|&b| b != 0)
        {
            return Err(bad());
        }
        let ind = (12..15).map(|i| long(&node, 40 + i * 4)).find(|&b| b != 0);
        let mut fault = |by_type: bool, text: String, edits: Vec<(usize, Vec<u8>)>| {
            // The original looks at files with blocks of pointers after the
            // others of their group, in the order of those blocks.
            let order = ((no - 1) / ipg, ind.is_some(), ind.unwrap_or(0), no);
            faults.push(Fault {
                order,
                by_type: by_type.then_some(no),
                text,
                edits,
            });
        };
        let edit = |at: usize, value: usize| (addr + at, (value as u32).to_le_bytes().to_vec());
        if long(&node, 20) != 0 {
            fault(
                false,
                format!("Inode {no} is in use, but has dtime set."),
                vec![edit(20, 0)],
            );
        }
        let stored = long(&node, 4);
        let own = usize::from(ea != 0) * size / 512;
        if !matches!(kind, 0x4000 | 0x8000 | 0xa000) {
            if stored != 0 || long(&node, 108) != 0 {
                fault(
                    true,
                    format!("Special (device/socket/fifo) inode {no} has non-zero size."),
                    vec![edit(4, 0), edit(108, 0)],
                );
            }
            let before = long(&node, 28);
            if before != own {
                fault(
                    true,
                    format!("Inode {no}, i_blocks is {before}, should be {own}."),
                    vec![edit(28, own)],
                );
            }
            continue;
        }
        if kind == 0xa000 {
            if long(&node, 108) != 0 {
                return Err(bad());
            }
            let fast = long(&node, 28) == own;
            let text = if fast {
                node[40..100].to_vec()
            } else {
                let block = long(&node, 40);
                if block == 0 || block >= blocks || node[44..100].iter().any(|&b| b != 0) {
                    return Err(bad());
                }
                read(f, block * size, size)?
            };
            // The target ends where the size says.
            // One that fits in the inode belongs there.
            if !fast && stored < 60 {
                return Err(bad());
            }
            if stored == 0 || text.iter().position(|&b| b == 0) != Some(stored) {
                return Err(bad());
            }
            if fast {
                continue;
            }
        }
        scan.dots = 0;
        scan.data = 0;
        scan.end = 0;
        let mut last = None;
        let mut count = usize::from(ea != 0);
        let mut first = 0;
        for i in 0usize..15 {
            let block = long(&node, 40 + i * 4);
            let depth = i.saturating_sub(11);
            count += scan.walk(f, no, block, (depth, first), &mut last)?;
            first += (size / 4).pow(depth as u32);
        }
        // A directory has no holes, and fills its last block. The end of a file
        // is not before its last block.
        let high = long(&node, 108);
        let whole = scan.end * size;
        let wrong = if kind == 0x4000 {
            if scan.data == 0 || scan.data != scan.end || high != 0 {
                return Err(bad());
            }
            stored != whole
        } else {
            let length = stored | high << 32;
            let short = scan.end > 0 && length / size < scan.end - 1;
            kind == 0x8000 && no != 7 && (short || length > first * size)
        };
        if wrong {
            let length = stored | high << 32;
            fault(
                true,
                format!("Inode {no}, i_size is {length}, should be {whole}."),
                vec![edit(4, whole & 0xffff_ffff), edit(108, whole >> 32)],
            );
        }
        let (before, sectors) = (long(&node, 28), count * size / 512);
        if no == 7 {
            // It holds the room after each group table for the table to grow,
            // and nothing else: one block of pointers to the first of them,
            // which in turn point to their copies.
            let copies = (1..groups)
                .filter(|&g| long(&sb, 100) & 1 == 0 || has_super(g))
                .count();
            let whole = 1 + room.len() * (1 + copies);
            if before != sectors || count - usize::from(ea != 0) != whole {
                return Err(bad());
            }
            continue;
        }
        if before != sectors {
            fault(
                true,
                format!("Inode {no}, i_blocks is {before}, should be {sectors}."),
                vec![edit(28, sectors)],
            );
        }
        if flags & 0x1000 != 0 {
            let mut list = Vec::new();
            scan.blocks_of(f, &node, &mut list)?;
            if !indexed(f, size, &list)? {
                return Err(bad());
            }
        }
        order.append(&mut scan.children);
    }
    report.fragmented = scan.fragmented;
    // Everything must be accounted for before the first question.
    for (no, &addr) in addresses.iter().enumerate() {
        if (no >= 11 || no == 2) && ((addr == 0) != (scan.links[no] == 0) || scan.links[no] > 65535)
        {
            return Err(bad());
        }
    }
    // One wrong bit turns a file into a socket, whose size and blocks would be
    // cleared, and its data freed. What the type of a special file decides is
    // repaired only if every name confirms the type. Of the others, a file and
    // a symbolic link can stand for each other, whose blocks mean different
    // things.
    for no in faults.iter().filter_map(|fault| fault.by_type) {
        let kind = scan.kinds[no];
        let special = (3..=6).contains(&kind);
        let doubt = |entry: &Mistyped| {
            entry.node == no && (special || entry.was == 7 || kind == 7 && entry.was != 0)
        };
        if special && !scan.typed || scan.mistyped.iter().any(doubt) {
            return Err(Error::other(format!(
                "Inode {no} may have the wrong type: its size or its blocks do not fit, and its name does not confirm the type. Nothing was repaired."
            )));
        }
    }
    let mut edits: Vec<(usize, Vec<u8>)> = Vec::new();
    let mut types: Vec<(usize, Vec<u8>)> = Vec::new();
    talk.pass(1)?;
    faults.sort_by_key(|fault| fault.order);
    for mut fault in faults {
        if talk.must(&fault.text, Repair::Fix(2))? {
            edits.append(&mut fault.edits)
        }
    }
    talk.pass(2)?;
    let mut mistyped = std::mem::take(&mut scan.mistyped);
    mistyped.sort_by_key(|entry| entry.dir);
    // The type of an entry is optional, and setting it is no repair.
    let mut noted = false;
    for Mistyped {
        dir,
        name,
        at,
        was,
        now,
        ..
    } in mistyped
    {
        let entry = format!("entry '{}' in {} ({dir})", visible(&name), scan.path(dir));
        let fixed = if was == 0 {
            let text = format!("Setting filetype for {entry} to {now}.");
            let made = (talk.tell)(&talk.label, Event::Note(&text))?;
            noted |= made;
            made
        } else {
            let answer = talk.must(
                &format!(
                    "E{} has an incorrect filetype (was {was}, should be {now}).",
                    &entry[1..]
                ),
                Repair::Unsafe,
            );
            match answer {
                Ok(fixed) => fixed,
                // A check without questions stops. It keeps what it said it
                // repaired, and leaves the volume marked for the next check.
                Err(e) if mode == Mode::Preen => {
                    let state = word(&sb, 58) | 2;
                    put(&mut sb, 58, state);
                    write(f, 1024, &sb)?;
                    for (pos, b) in edits.iter().chain(&types) {
                        write(f, *pos, b)?
                    }
                    f.sync_all()?;
                    return Err(e);
                }
                Err(e) => return Err(e),
            }
        };
        if fixed {
            let list = if was == 0 { &mut types } else { &mut edits };
            list.push((at, vec![now]));
        }
    }
    talk.pass(3)?;
    // Links the root gains here count on both sides below.
    let mut gained = 0;
    if !scan.lost && mode != Mode::Read && talk.ask("/lost+found not found.", Repair::Create)? {
        // Directory slack can contain the index or belong to a different hash range.
        if long(&read(f, addresses[2] + 32, 4)?, 0) & 0x1000 != 0 {
            return Err(Error::other(
                "cannot insert /lost+found into an indexed root",
            ));
        }
        if scan.links[2] >= 65535 || long(&sb, 96) & 2 == 0 {
            return Err(bad());
        }
        let (off, min) = scan.root_space.ok_or_else(bad)?;
        let group = &mut all[0];
        let no = (10..ipg)
            .find(|&i| !bit(&group.nodes, i) && !bit(&group.live, i))
            .ok_or_else(bad)?
            + 1;
        let b = (first..first + group.n)
            .find(|i| !bit(&scan.used, *i) && !bit(&group.blocks, *i - first))
            .ok_or_else(bad)?;
        let len = word(&read(f, off, 8)?, 4);
        let mut record = vec![0; len - min];
        dirent(&mut record, no, b"lost+found");
        edits.push((off + 4, (min as u16).to_le_bytes().to_vec()));
        edits.push((off + min, record));
        gained = 1;
        let links = word(&read(f, addresses[2] + 26, 2)?, 0);
        edits.push((
            addresses[2] + 26,
            (links.wrapping_add(1) as u16).to_le_bytes().to_vec(),
        ));
        edits.push((b * size, directory(size, no)));
        let mut node = vec![0; isize];
        node[..128].copy_from_slice(&inode(size, b, time, false));
        if isize >= 160 {
            // The fields past the first 128 bytes, and the time of creation.
            put(&mut node, 128, 32);
            put32(&mut node, 144, time);
        }
        edits.push((group.table * size + (no - 1) * isize, node));
        scan.claim(b)?;
        mark(&mut group.nodes, no - 1);
        mark(&mut group.live, no - 1);
        mark(&mut group.blocks, b - first);
        group.dirs.push(no - 1);
        // Account for the approved allocation before checking for pre-existing drift.
        for p in [12, 14, 16] {
            let old = word(&desc, p);
            let value = if p == 16 {
                old.saturating_add(1).min(u16::MAX as usize)
            } else {
                old.saturating_sub(1)
            };
            put(&mut desc, p, value);
            edits.push(((first + 1) * size + p, desc[p..p + 2].to_vec()));
        }
        edits.push((group.im * size, group.nodes.clone()));
        edits.push((group.bm * size, group.blocks.clone()));
        for p in [12, 16] {
            let v = long(&sb, p).saturating_sub(1);
            put32(&mut sb, p, v)
        }
    }
    talk.pass(4)?;
    for (no, &addr) in addresses.iter().enumerate() {
        if addr == 0 || no < 11 && no != 2 {
            continue;
        }
        let gained = if no == 2 { gained } else { 0 };
        let before = word(&read(f, addr + 26, 2)?, 0) + gained;
        let links = scan.links[no] + gained;
        if before != links
            && talk.must(
                &format!("Inode {no} ref count is {before}, should be {links}."),
                Repair::Fix(2),
            )?
        {
            edits.push((addr + 26, (links as u16).to_le_bytes().to_vec()))
        }
    }
    talk.pass(5)?;
    // The totals below are of what the bitmaps say once each was repaired or
    // left as it is.
    let mut list = String::new();
    for group in &mut all {
        let mut live = bitmap(size, group.n, 0);
        for i in (0..group.n).filter(|&i| bit(&scan.used, group.base + i)) {
            mark(&mut live, i)
        }
        differences(&mut list, group.base, group.n, &group.blocks, &live);
        group.space = live;
    }
    if !list.is_empty()
        && talk.must(&format!("Block bitmap differences: {list}"), Repair::Totals)?
    {
        for group in all.iter_mut().filter(|g| g.blocks != g.space) {
            group.blocks.clone_from(&group.space);
            edits.push((group.bm * size, group.space.clone()))
        }
    }
    let mut count = |talk: &mut Talk<_>, name: &str, g: usize, at: usize, found: usize| {
        let p = 32 * g + at;
        if word(&desc, p) != found
            && talk.must(
                &format!(
                    "{name} count wrong for group #{g} ({}, counted={found}).",
                    word(&desc, p)
                ),
                Repair::Totals,
            )?
        {
            put(&mut desc, p, found);
            edits.push(((first + 1) * size + p, desc[p..p + 2].to_vec()));
        }
        Ok::<(), Error>(())
    };
    let mut free = 0;
    for (g, group) in all.iter().enumerate() {
        let left = (0..group.n).filter(|&i| !bit(&group.blocks, i)).count();
        count(&mut talk, "Free blocks", g, 12, left)?;
        free += left;
    }
    let mut total = |talk: &mut Talk<_>, name: &str, at: usize, found: usize| {
        let text = format!("{name} count wrong ({}, counted={found}).", long(&sb, at));
        // The original does not call a total left wrong an error.
        if long(&sb, at) != found && talk.ask(&text, Repair::Totals)? {
            put32(&mut sb, at, found);
            report.modified = true;
        }
        Ok::<(), Error>(())
    };
    total(&mut talk, "Free blocks", 12, free)?;
    let mut list = String::new();
    for (g, group) in all.iter().enumerate() {
        differences(&mut list, g * ipg + 1, ipg, &group.nodes, &group.live);
    }
    let mut unused = 0;
    let mut maps = Vec::new();
    let fixed = !list.is_empty()
        && talk.must(&format!("Inode bitmap differences: {list}"), Repair::Totals)?;
    for (g, group) in all.iter_mut().enumerate() {
        if fixed && group.nodes != group.live {
            for i in 0..ipg {
                if bit(&group.live, i) != bit(&group.nodes, i) {
                    group.nodes[i / 8] ^= 1 << (i % 8);
                }
            }
            maps.push((group.im * size, group.nodes.clone()));
        }
        let left = (0..ipg).filter(|&i| !bit(&group.nodes, i)).count();
        count(&mut talk, "Free inodes", g, 14, left)?;
        count(
            &mut talk,
            "Directories",
            g,
            16,
            group.directories(&group.nodes),
        )?;
        unused += left;
    }
    total(&mut talk, "Free inodes", 16, unused)?;
    edits.append(&mut maps);
    // The bits past the last inode and the last block are set.
    let padded = |map: &[u8], n: usize| (n..size * 8).all(|i| bit(map, i));
    if all.iter().any(|g| !padded(&g.nodes, ipg))
        && talk.must("Padding at end of inode bitmap is not set.", Repair::Fix(1))?
    {
        for group in all.iter_mut().filter(|g| !padded(&g.nodes, ipg)) {
            (ipg..size * 8).for_each(|i| mark(&mut group.nodes, i));
            edits.push((group.im * size, group.nodes.clone()))
        }
    }
    if all.iter().any(|g| !padded(&g.blocks, g.n))
        && talk.must("Padding at end of block bitmap is not set.", Repair::Fix(1))?
    {
        for group in all.iter_mut().filter(|g| !padded(&g.blocks, g.n)) {
            (group.n..size * 8).for_each(|i| mark(&mut group.blocks, i));
            edits.push((group.bm * size, group.blocks.clone()))
        }
    }
    report.errors = talk.errors;
    report.modified |= !edits.is_empty();
    report.repaired |= report.modified;
    report.modified |= noted;
    edits.append(&mut types);
    report.stats.free = long(&sb, 12);
    report.stats.unused = long(&sb, 16);
    if mode != Mode::Read && (!report.errors || report.modified) {
        // The questions wait for answers, and the image can be mounted meanwhile.
        if let Some(how) = bu_probe::image_in_use(f)? {
            let text = format!("The image {}, and is not changed", how.text());
            return Err(Error::other(text));
        }
        put(&mut sb, 58, 0);
        write(f, 1024, &sb)?;
        f.sync_all()?;
        for (pos, b) in edits {
            write(f, pos, &b)?
        }
        f.sync_all()?;
        // Accepted edits persist even when another repair was declined.
        if report.errors {
            return Ok(report);
        }
        put(&mut sb, 58, 1);
        put(&mut sb, 52, 0);
        put32(&mut sb, 48, time);
        put32(&mut sb, 64, time);
        write(f, 1024, &sb)?;
        f.sync_all()?;
    }
    Ok(report)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{Format, Medium};

    const TIME: usize = 1700000000;

    /// Check without questions, and say yes to every repair.
    fn repair(f: &mut File) -> Result<Report> {
        check(f, true, Mode::Yes, TIME, |_, _| Ok(true))
    }

    fn all(f: &mut File) -> Vec<u8> {
        read(f, 0, 4 << 20).unwrap()
    }

    /// A volume of 4 MiB with one file of two blocks, /file, inode 12. Gives
    /// the place of the inode and that of the type in the directory entry.
    pub(crate) fn volume(name: &str) -> (File, usize, usize) {
        let path = std::env::temp_dir().join(format!("bu-ext2-{name}-{}", std::process::id()));
        let mut f = std::fs::OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        std::fs::remove_file(path).unwrap();
        f.set_len(4 << 20).unwrap();
        let options = Format {
            blocks: 4096,
            count: Some(128),
            uuid: bu_uuid::Uuid([1; 16]),
            time: TIME,
            ..Format::default()
        };
        let plan = options.plan().unwrap();
        plan.write(&mut f, Medium::Fresh).unwrap();
        let sb = read(&mut f, 1024, 1024).unwrap();
        let table = long(&read(&mut f, 2048, 32).unwrap(), 8) * 1024;
        let root = long(&read(&mut f, table + word(&sb, 88) + 40, 4).unwrap(), 0) * 1024;
        // The entry of lost+found gives its slack to the one of the file.
        write(&mut f, root + 24 + 4, &20u16.to_le_bytes()).unwrap();
        let mut entry = vec![0; 1024 - 44];
        dirent(&mut entry, 12, b"file");
        entry[7] = 1;
        write(&mut f, root + 44, &entry).unwrap();
        let node = table + 11 * word(&sb, 88);
        let mut inode = vec![0; 128];
        put(&mut inode, 0, 0o100644);
        put(&mut inode, 26, 1);
        put32(&mut inode, 4, 2000);
        put32(&mut inode, 28, 4);
        put32(&mut inode, 40, 3000);
        put32(&mut inode, 44, 3001);
        write(&mut f, node, &inode).unwrap();
        write(&mut f, 3000 * 1024, &[b'x'; 2000]).unwrap();
        assert!(repair(&mut f).unwrap().repaired);
        assert!(!repair(&mut f).unwrap().repaired);
        (f, node, root + 44 + 7)
    }

    #[test]
    fn what_no_feature_explains_is_refused() {
        let (mut f, node, _) = volume("settled");
        let sb = read(&mut f, 1024, 1024).unwrap();
        let root = node - 10 * word(&sb, 88);
        let root = long(&read(&mut f, root + 40, 4).unwrap(), 0) * 1024;
        for (at, value) in [
            // The superblock: reserved blocks, clusters, the first inode, the
            // room for groups, a journal, the group's size, and quotas.
            (1024 + 8, 2049),
            (1024 + 28, 1),
            (1024 + 36, 100),
            (1024 + 84, 12),
            (1024 + 204, 0x0101_0000),
            (1024 + 208, 1),
            (1024 + 224, 12),
            (1024 + 252, 48 << 16),
            (1024 + 372, 32),
            (1024 + 576, 12),
            // The group: a map that was not written.
            (2048 + 16, 1 << 16),
            // The inode: an index, encryption, and names without case.
            (node + 32, 0x1000),
            (node + 32, 0x800),
            (node + 32, 0x4000_0000),
            // The entry of the directory itself does not end in a zero.
            (root + 8, 0x0100_012e),
        ] {
            let was = read(&mut f, at, 4).unwrap();
            write(&mut f, at, &(value as u32).to_le_bytes()).unwrap();
            let before = all(&mut f);
            assert!(repair(&mut f).is_err(), "{at} {value:x}");
            assert!(all(&mut f) == before);
            write(&mut f, at, &was).unwrap();
        }
        assert!(!repair(&mut f).unwrap().repaired);
    }

    #[test]
    fn a_file_with_a_damaged_type_keeps_its_data() {
        let (mut f, node, kind) = volume("type");
        let mut refused = |mode: u16, typed| {
            write(&mut f, node, &mode.to_le_bytes()).unwrap();
            write(&mut f, kind, &[typed]).unwrap();
            let before = all(&mut f);
            let e = repair(&mut f).map(|_| ()).unwrap_err();
            assert!(e.to_string().starts_with("Inode 12 may"), "{e}");
            assert!(all(&mut f) == before);
        };
        // A socket, also when the entry has no type to compare.
        refused(0o140644, 1);
        refused(0o140644, 0);
        // A socket by both, whose size is damaged, is repaired as before.
        write(&mut f, node, &0o140644u16.to_le_bytes()).unwrap();
        write(&mut f, node + 28, &[0; 72]).unwrap();
        write(&mut f, kind, &[6]).unwrap();
        assert!(repair(&mut f).unwrap().modified);
        assert_eq!(read(&mut f, node + 4, 4).unwrap(), [0; 4]);
        assert!(!repair(&mut f).unwrap().repaired);
    }
}
