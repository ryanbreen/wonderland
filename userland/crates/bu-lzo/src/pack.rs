//! Packs one block. Rules S1 to S7 of docs/lzop-format.md say what may be
//! written. Which copies to write is a choice of ours: the lower levels take
//! the first that they find, and levels 7 to 9 count the bytes of every way.
use crate::stream::{MIDDLE, NEAR, WINDOW};

const NONE: usize = usize::MAX;

/// The block as it is written. `bytes` has room for the worst case.
struct Out<'a> {
    plain: &'a [u8],
    bytes: &'a mut [u8],
    at: usize,
    /// The byte whose two low bits count up to three literals after a copy.
    tag: usize,
}

impl Out<'_> {
    #[inline(always)]
    fn push(&mut self, byte: usize) {
        self.bytes[self.at] = byte as u8;
        self.at += 1;
    }

    #[cold]
    fn extended(&mut self, mut n: usize) {
        while n > 255 {
            self.push(0);
            n -= 255;
        }
        self.push(n);
    }

    /// Write `n` literals. The result says that they are a run of S6.
    #[inline(always)]
    fn literals(&mut self, from: usize, n: usize) -> bool {
        if n <= 3 && self.tag != NONE {
            // None, too, which costs less than to ask.
            self.bytes[self.tag] |= n as u8;
        } else if self.tag == NONE && n <= 238 {
            if n == 0 {
                return false;
            }
            self.push(17 + n);
        } else if n <= 18 {
            self.push(n - 3);
        } else {
            self.push(0);
            self.extended(n - 18);
        }
        // A fixed size copies faster. What it writes past the run is replaced.
        let whole = self.plain[from..].first_chunk::<16>();
        match (whole, self.bytes[self.at..].first_chunk_mut::<16>()) {
            (Some(whole), Some(room)) if n <= 16 => *room = *whole,
            _ => self.bytes[self.at..][..n].copy_from_slice(&self.plain[from..][..n]),
        }
        self.at += n;
        n > 3
    }

    /// Write a copy. `run` says that a run of literals comes right before it.
    #[inline(always)]
    fn copy(&mut self, distance: usize, n: usize, run: bool) {
        if distance <= NEAR && n <= 8 {
            let d = distance - 1;
            self.tag = self.at;
            if n == 2 {
                // Only after one to three literals, and within 1,024 bytes.
                self.push((d & 3) << 2);
                self.push(d >> 2);
            } else {
                self.push((n - 1) << 5 | (d & 7) << 2);
                self.push(d >> 3);
            }
            return;
        }
        if run && n == 3 && distance > NEAR && distance <= NEAR + 1024 {
            let d = distance - NEAR - 1;
            self.tag = self.at;
            self.push((d & 3) << 2);
            self.push(d >> 2);
            return;
        }
        let (op, longest, d) = if distance <= MIDDLE {
            (0x20, 33, distance - 1)
        } else {
            let d = distance - MIDDLE;
            (0x10 | (d >> 14) << 3, 9, d & 0x3fff)
        };
        if n <= longest {
            self.push(op | (n - 2));
        } else {
            self.push(op);
            self.extended(n - longest);
        }
        self.tag = self.at;
        self.push(d << 2);
        self.push(d >> 6);
    }
}

#[inline(always)]
fn word(plain: &[u8], at: usize) -> u32 {
    plain[at..]
        .first_chunk()
        .map_or(0, |bytes| u32::from_le_bytes(*bytes))
}

/// How many bytes are the same from `a` and from the later `b`.
#[inline(always)]
fn common(plain: &[u8], a: usize, b: usize) -> usize {
    let (left, right) = (&plain[a..], &plain[b..]);
    let mut n = 0;
    while let (Some(x), Some(y)) = (left[n..].first_chunk(), right[n..].first_chunk()) {
        let differ = u64::from_le_bytes(*x) ^ u64::from_le_bytes(*y);
        if differ != 0 {
            return n + differ.trailing_zeros() as usize / 8;
        }
        n += 8;
    }
    while right.get(n).is_some_and(|b| left[n] == *b) {
        n += 1;
    }
    n
}

const BITS: u32 = 12;
type Heads = [u32; 1 << BITS];

#[inline(always)]
fn hash(word: u32) -> usize {
    (word.wrapping_mul(0x9e37_79b1) >> (32 - BITS)) as usize
}

/// Take the first copy of four bytes or more that the last place with the same
/// hash offers.
fn fast(out: &mut Out, heads: &mut Heads) {
    let plain = out.plain;
    heads.fill(0);
    // The first literal not yet written.
    let mut from = 0;
    let mut at = 1;
    // The last place with the hash of `at`, and whether it can be copied.
    let mut look = |at: usize| {
        let here = word(plain, at);
        let old = std::mem::replace(&mut heads[hash(here)], at as u32) as usize;
        (old, at - old <= WINDOW && word(plain, old) == here)
    };
    while at + 9 <= plain.len() {
        let (mut old, mut same) = look(at);
        if !same {
            // The next place is worth as much.
            at += 1;
            (old, same) = look(at);
        }
        if !same {
            // Go faster through bytes that have not matched for a while.
            at += 1 + ((at - from) / 16).min(63);
            continue;
        }
        let end = at + 4 + common(plain, old + 4, at + 4);
        while at > from && old > 0 && plain[at - 1] == plain[old - 1] {
            at -= 1;
            old -= 1;
        }
        let run = out.literals(from, at - from);
        out.copy(at - old, end - at, run);
        from = end;
        at = end;
    }
    out.literals(from, plain.len() - from);
}

/// Bytes that `n` literals take after a copy.
#[inline(always)]
fn run_cost(n: usize) -> usize {
    match n {
        0..=3 => n,
        4..=18 => n + 1,
        _ => n + 2 + (n - 19) / 255,
    }
}

/// The best way to a place: a run of literals after the place `start`, and
/// then a copy of `len` bytes that ends here.
#[derive(Clone, Copy, Default)]
struct Way {
    cost: u32,
    start: u32,
    len: u32,
    distance: u32,
}

const FAR: Way = Way {
    cost: u32::MAX,
    start: 0,
    len: 0,
    distance: 0,
};

struct Best {
    ways: Vec<Way>,
    /// The last place, from 1, with the same three bytes, or 0.
    threes: Box<Roots>,
    twos: Box<Roots>,
    /// The same for four bytes, where a tree of places begins: what follows
    /// the ones on its left sorts before, and on its right after.
    roots: Box<Roots>,
    links: Vec<[u32; 2]>,
    /// How many places a search tries, and how long a copy ends it and is
    /// taken.
    depth: usize,
    enough: usize,
}

const ROOTS: u32 = 16;
type Roots = [u32; 1 << ROOTS];
/// Links are kept for so many places, which is more than `WINDOW`.
const KEPT: usize = 1 << 16;

#[inline(always)]
fn root(word: u32) -> usize {
    (word.wrapping_mul(0x9e37_79b1) >> (32 - ROOTS)) as usize
}

/// Make `at` the root of the tree that began at `next`, a place from 1. Say
/// each length, up to the end of `plain`, that no nearer place has.
///
/// The order of the tree tells how many bytes need no comparison. So `plain` has
/// to end as far after `at` each time, except at the end of the block.
#[inline(always)]
fn descend(
    plain: &[u8],
    links: &mut [[u32; 2]; KEPT],
    at: usize,
    next: u32,
    depth: usize,
    mut found: impl FnMut(usize, usize),
) {
    let mut next = next as usize;
    // The two links to fill, and what the places beyond each have in common.
    let mut open = [at % KEPT; 2];
    let mut sides = [0, 1];
    let mut same = [0, 0];
    let mut longest = 3;
    for _ in 0..depth {
        if next == 0 || at + 1 - next > WINDOW {
            break;
        }
        let old = next - 1;
        let mut n = same[0].min(same[1]);
        n += common(plain, old + n, at + n);
        if n > longest {
            longest = n;
            found(n, at - old);
        }
        let (Some(a), Some(b)) = (plain.get(old + n), plain.get(at + n)) else {
            let both = links[old % KEPT];
            links[open[0]][sides[0]] = both[0];
            links[open[1]][sides[1]] = both[1];
            return;
        };
        let side = usize::from(a > b);
        links[open[side]][sides[side]] = next as u32;
        open[side] = old % KEPT;
        sides[side] = 1 - side;
        same[side] = n;
        next = links[old % KEPT][1 - side] as usize;
    }
    links[open[0]][sides[0]] = 0;
    links[open[1]][sides[1]] = 0;
}

/// The same through a list of the places from the newest on.
#[inline(always)]
fn follow(
    plain: &[u8],
    links: &mut [[u32; 2]; KEPT],
    at: usize,
    next: u32,
    depth: usize,
    mut found: impl FnMut(usize, usize),
) {
    links[at % KEPT][0] = next;
    let mut next = next as usize;
    let mut longest = 3;
    for _ in 0..depth {
        if next == 0 || at + 1 - next > WINDOW {
            return;
        }
        let old = next - 1;
        let Some(end) = plain.get(at + longest) else {
            return;
        };
        if plain[old + longest] == *end {
            let n = common(plain, old, at);
            if n > longest {
                longest = n;
                found(n, at - old);
            }
        }
        next = links[old % KEPT][0] as usize;
    }
}

/// Find the way through the block that takes the fewest bytes.
fn best<const TREE: bool>(out: &mut Out, best: &mut Best) {
    let plain = out.plain;
    let size = plain.len();
    best.roots.fill(0);
    best.threes.fill(0);
    best.twos.fill(0);
    best.ways.clear();
    best.ways.resize(size + 1, FAR);
    best.links.resize(KEPT, [0; 2]);
    let ways = &mut best.ways[..];
    let links = best.links.first_chunk_mut().expect("KEPT links");
    ways[0].cost = 0;
    // Where the best run of four or more begins.
    let mut long = 0;
    let mut skip = 0;
    for at in 0..size {
        if at >= 4 {
            let cost = |start: usize| ways[start].cost.saturating_add(run_cost(at - start) as u32);
            if cost(at - 4) <= cost(long) {
                long = at - 4;
            }
        }
        if at + 4 > size {
            continue;
        }
        let here = word(plain, at);
        let now = at as u32 + 1;
        let next = std::mem::replace(&mut best.roots[root(here)], now);
        let near = std::mem::replace(&mut best.threes[root(here << 8)], now) as usize;
        let pair = std::mem::replace(&mut best.twos[here as u16 as usize], now) as usize;
        if at < skip {
            let end = size.min(at + best.enough);
            if TREE {
                descend(&plain[..end], links, at, next, best.depth, |_, _| {});
            } else {
                links[at % KEPT][0] = next;
            }
            continue;
        }
        // The literals before a copy from here.
        let (mut short, mut few) = (at, u32::MAX);
        for n in 1..=at.min(3) {
            let other = ways[at - n].cost.saturating_add(n as u32);
            if other < few {
                (short, few) = (at - n, other);
            }
        }
        let (mut start, mut cost) = (at, ways[at].cost);
        if few < cost {
            (start, cost) = (short, few);
        }
        let run = if at >= 4 {
            ways[long].cost.saturating_add(run_cost(at - long) as u32)
        } else {
            u32::MAX
        };
        if run < cost {
            (start, cost) = (long, run);
        }
        let mut take = |len: usize, distance: usize, start: usize, cost: u32| {
            let way = &mut ways[at + len];
            if cost < way.cost {
                *way = Way {
                    cost,
                    start: start as u32,
                    len: len as u32,
                    distance: distance as u32,
                };
            }
        };
        let distance = now as usize - pair;
        if pair > 0 && distance <= 1024 && few != u32::MAX {
            // It saves nothing by itself, but it can keep a run short.
            take(2, distance, short, few + 2);
        }
        let mut longest = 2;
        let distance = now as usize - near;
        if near > 0 && distance <= NEAR + 1024 && word(plain, near - 1) << 8 == here << 8 {
            longest = 3;
            if distance <= NEAR {
                take(3, distance, start, cost + 2);
            } else if run != u32::MAX {
                take(3, distance, long, run + 2);
            }
        }
        let end = size.min(at + best.enough);
        let mut found = |n: usize, distance: usize| {
            let most = if distance <= MIDDLE { 33 } else { 9 };
            let mut last = n;
            if n == best.enough {
                last += common(plain, at - distance + n, at + n);
                skip = at + last;
            }
            // To cut a long copy short saves nothing worth the time.
            for len in (longest + 1..n.min(40)).chain([last]) {
                let price = match len {
                    ..=8 if distance <= NEAR => 2,
                    _ if len <= most => 3,
                    _ => 4 + (len - most - 1) / 255,
                };
                take(len, distance, start, cost + price as u32);
            }
            longest = n;
        };
        if TREE {
            descend(&plain[..end], links, at, next, best.depth, &mut found);
        } else {
            follow(&plain[..end], links, at, next, best.depth, &mut found);
        }
    }
    // Walk back from the end, and leave each step where the next one looks.
    let mut last = size;
    let mut least = ways[size].cost;
    for start in (0..size).rev() {
        let cost = ways[start]
            .cost
            .saturating_add(run_cost(size - start) as u32);
        if cost < least {
            (last, least) = (start, cost);
        }
    }
    let mut at = last;
    let mut after = size;
    while at > 0 {
        let way = &mut ways[at];
        let before = way.start as usize;
        // From here on it says where the next copy ends.
        way.start = after as u32;
        after = at;
        at = before;
    }
    let mut end = 0;
    let mut next = after;
    while end != last {
        let way = ways[next];
        let (len, distance) = (way.len as usize, way.distance as usize);
        let run = out.literals(end, next - len - end);
        out.copy(distance, len, run);
        end = next;
        next = way.start as usize;
    }
    out.literals(last, size - last);
}

/// Packs blocks at one level, and keeps its tables between them.
pub struct Packer {
    heads: Box<Heads>,
    /// Room for a block, which `encode` uses again.
    pub(crate) plain: Vec<u8>,
    out: Vec<u8>,
    level: u8,
    /// For the levels that look for the best way.
    best: Option<Best>,
}

impl Packer {
    pub fn new(level: u8) -> Self {
        let best = |depth, enough| {
            Some(Best {
                ways: Vec::new(),
                threes: Box::new([0; 1 << ROOTS]),
                twos: Box::new([0; 1 << ROOTS]),
                roots: Box::new([0; 1 << ROOTS]),
                links: Vec::new(),
                depth,
                enough,
            })
        };
        Self {
            level,
            heads: Box::new([0; 1 << BITS]),
            plain: Vec::new(),
            out: Vec::new(),
            best: match level {
                0..=6 => None,
                7 => best(6, 48),
                8 => best(16, 128),
                _ => best(64, 128),
            },
        }
    }

    /// Pack one block, if that makes it shorter.
    pub fn pack(&mut self, plain: &[u8]) -> Option<&[u8]> {
        // A run takes at most a byte in 255 more, and three. No copy takes
        // more bytes than it stands for.
        let room = plain.len() + plain.len() / 128 + 16;
        if self.out.len() < room {
            self.out.resize(room, 0);
        }
        let mut out = Out {
            plain,
            bytes: &mut self.out,
            at: 0,
            tag: NONE,
        };
        match &mut self.best {
            None => fast(&mut out, &mut self.heads),
            Some(tables) if self.level == 7 => best::<false>(&mut out, tables),
            Some(tables) => best::<true>(&mut out, tables),
        }
        for byte in [0x11, 0, 0] {
            out.push(byte);
        }
        let n = out.at;
        (n < plain.len()).then(|| &self.out[..n])
    }
}
