//! Search all earlier text with binary trees, and choose the sequences that
//! take the fewest bits.
//!
//! Each hash of a position's first bytes leads to a tree of the positions that
//! share it, which is ordered by the text that follows them. A new position
//! becomes the root, and the way down to its place meets longer and longer
//! matches.
//!
//! The choice is a shortest path. Every byte of a stretch of text is a node,
//! a literal is a step to the next one, and a match is a step across its
//! length. The price of a step is what its codes will take, by the counts of
//! what the block has used so far.
use crate::{
    matcher::{
        before, common, gain, grow, half, hash, word, Find, Found, Part, Sequence, Sequences,
    },
    params::Params,
    write::{count, entropy, len_code, run_code, EXTRA_LL, EXTRA_ML, LOG2},
};

/// Matches in the order of their lengths, each longer than the one before.
type Matches = Vec<(u32, u32)>;

#[derive(Clone)]
struct Trees {
    heads: Vec<u32>,
    /// The next smaller and the next greater position of each one.
    links: Vec<[u32; 2]>,
    /// The last position of each three bytes, when those are worth a match.
    short: Vec<u32>,
    /// The bits of the hashes in `heads` and in `short`, and of a number in
    /// `links`. The tables can be larger.
    log: u32,
    three: Option<u32>,
    mask: u32,
    width: u32,
    depth: u32,
    /// A match of this length ends a search.
    nice: usize,
    /// Everything before this position is in the trees.
    next: u32,
}
impl Trees {
    fn new(p: &Params) -> Self {
        let mut trees = Self {
            heads: Vec::new(),
            links: Vec::new(),
            short: Vec::new(),
            log: 0,
            three: None,
            mask: 0,
            width: 0,
            depth: 0,
            nice: 0,
            next: 0,
        };
        trees.retune(p);
        trees
    }
    fn retune(&mut self, p: &Params) {
        self.log = p.hash;
        grow(&mut self.heads, 1 << self.log);
        self.mask = (1 << (p.chain - 1)) - 1;
        grow(&mut self.links, self.mask as usize + 1);
        self.three = (p.min_match == 3).then_some(p.hash.min(17));
        if let Some(log) = self.three {
            grow(&mut self.short, 1 << log);
        }
        self.width = p.min_match.clamp(4, 6);
        self.depth = 1 << p.search.min(16);
        self.nice = (p.target as usize).clamp(16, LONG);
    }

    /// Make the position at `at` the root of its tree, and collect the
    /// matches on the way down.
    #[inline(always)]
    fn visit<const COLLECT: bool>(&mut self, part: &Part, at: usize, found: &mut Matches) {
        let data = part.data;
        let v = word(data, at);
        let now = part.position(at);
        let slot = hash(v, self.width, self.log);
        let mut old = std::mem::replace(&mut self.heads[slot], now);
        let mask = self.mask;
        let oldest = part.oldest(at);
        // An older position has lost its links, and ends the way down.
        let linked = now.saturating_sub(mask);
        // Other positions need no matches beyond the length that ends a search.
        let end = if COLLECT {
            part.end
        } else {
            part.end.min(at + self.nice)
        };
        let mut best = 3;
        if let Some(log) = self.three {
            let slot = hash(v, 3, log);
            let old = std::mem::replace(&mut self.short[slot], now);
            if COLLECT && old >= part.oldest(at) && (word(data, part.index(old)) ^ v) << 40 == 0 {
                found.push((now - old, common(data, part.index(old), at, end) as u32));
                best = found[0].1 as usize;
            }
        }
        let links = self.links.as_flattened_mut();
        // The links that still wait for a smaller and for a greater position.
        let mut holes = [0, 1].map(|side| 2 * (now & mask) as usize + side);
        // What the text shares with the nearest smaller and greater ones. All
        // that is left between them shares at least the shorter of the two.
        let mut bounds = [0; 2];
        for _ in 0..self.depth {
            if old < oldest {
                break;
            }
            let node = 2 * (old & mask) as usize;
            let next = [links[node], links[node + 1]];
            let from = part.index(old);
            let (len, greater) = compare(data, from, at, bounds[0].min(bounds[1]), end);
            if COLLECT && len > best {
                best = len;
                found.push((now - old, len as u32));
            }
            if old < linked {
                break;
            }
            if at + len == end {
                // Its order is not known yet. One that is as long as any
                // search looks can take the place of the old one.
                let same = len >= self.nice;
                for (hole, next) in holes.into_iter().zip(next) {
                    links[hole] = if same { next } else { 0 };
                }
                return;
            }
            if len >= self.nice {
                for (hole, next) in holes.into_iter().zip(next) {
                    links[hole] = next;
                }
                return;
            }
            let side = usize::from(greater);
            links[holes[side]] = old;
            holes[side] = node + (side ^ 1);
            bounds[side] = len;
            old = next[side ^ 1];
        }
        links[holes[0]] = 0;
        links[holes[1]] = 0;
    }

    /// Add the positions up to `at`.
    fn fill(&mut self, part: &Part, at: usize) {
        let mut i = part.index(self.next.max(part.position(part.low)));
        let at = at.min(part.end.saturating_sub(8));
        while i < at {
            self.visit::<false>(part, i, &mut Vec::new());
            i += 1;
            // The middle of a long match is known already.
            if i > part.start && at - i > 1024 {
                i = at - 512;
            }
        }
        self.next = self.next.max(part.position(at));
    }

    /// All matches at `at`.
    #[inline(always)]
    fn matches(&mut self, part: &Part, at: usize, found: &mut Matches) {
        found.clear();
        self.fill(part, at);
        if self.next == part.position(at) {
            self.next += 1;
            self.visit::<true>(part, at, found);
        }
    }
}

/// How far two texts agree, given that they do for `len` bytes, and whether the
/// one at `old` is the greater. The words are compared from their first byte.
#[inline(always)]
fn compare(data: &[u8], old: usize, at: usize, mut len: usize, end: usize) -> (usize, bool) {
    while at + len < end {
        let x = word(data, old + len).swap_bytes();
        let y = word(data, at + len).swap_bytes();
        if x != y {
            let n = len + ((x ^ y).leading_zeros() / 8) as usize;
            return (n.min(end - at), x > y);
        }
        len += 8;
    }
    (end - at, false)
}

/// The most nodes of a path, and the longest match within one. A longer match
/// ends the path.
const SPAN: usize = 4096;
const LONG: usize = 1024;
const NODES: usize = SPAN + LONG + 1;

/// How often each code was used, and what it costs, in 256ths of a bit.
#[derive(Clone)]
struct Prices {
    bytes: [u32; 256],
    runs: [u32; 64],
    offsets: [u32; 64],
    lens: [u32; 64],
    byte: [u32; 256],
    run: [u32; 64],
    offset: [u32; 64],
    /// By length, with the extra bits.
    len: Vec<u32>,
}
/// The logarithm of a count, in 256ths.
fn log(n: u32) -> u32 {
    let shift = (n.ilog2() + 1).saturating_sub(9);
    u32::from(LOG2[(n >> shift) as usize]) + 256 * shift
}
impl Prices {
    fn new() -> Self {
        Self {
            bytes: [0; 256],
            runs: [0; 64],
            offsets: [0; 64],
            lens: [0; 64],
            byte: [0; 256],
            run: [0; 64],
            offset: [0; 64],
            len: vec![0; LONG + 1],
        }
    }
    fn counts(&mut self) -> [&mut [u32]; 4] {
        [
            &mut self.bytes,
            &mut self.runs,
            &mut self.offsets,
            &mut self.lens,
        ]
    }
    fn add(&mut self, literals: &[u8], s: Sequence) {
        for &byte in literals {
            self.bytes[usize::from(byte)] += 2;
        }
        self.runs[usize::from(run_code(s.run)) & 63] += 1;
        self.offsets[s.offset.ilog2() as usize] += 1;
        self.lens[usize::from(len_code(s.len)) & 63] += 1;
    }
    /// The block has another shape than what was added.
    fn replace(&mut self, old: &Shape, new: &Shape) {
        let change = |counts: &mut [u32], old: &[u32], new: &[u32], by: u32| {
            for ((n, old), new) in counts.iter_mut().zip(old).zip(new) {
                *n = (*n + by * new).saturating_sub(by * old);
            }
        };
        change(&mut self.bytes, &old.bytes, &new.bytes, 2);
        change(&mut self.runs, &old.runs, &new.runs, 1);
        change(&mut self.lens, &old.lens, &new.lens, 1);
    }
    /// Let the counts of a new block outweigh those of the ones before.
    fn fade(&mut self) {
        for (counts, most) in self
            .counts()
            .into_iter()
            .zip([1 << 12, 1 << 10, 1 << 10, 1 << 10])
        {
            let sum: u32 = counts.iter().sum();
            let shift = (sum / most).checked_ilog2().map_or(0, |n| n + 1);
            counts.iter_mut().for_each(|n| *n >>= shift);
        }
    }
    fn update(&mut self) {
        let price = |counts: &[u32], used: usize| {
            let total = log(counts[..used].iter().map(|n| n + 1).sum());
            move |n: u32| total - log(n + 1)
        };
        let of = price(&self.bytes, 256);
        for (price, &n) in self.byte.iter_mut().zip(&self.bytes) {
            // A Huffman code has between 1 and 11 bits.
            *price = of(n).clamp(160, 11 * 256);
        }
        let of = price(&self.runs, 36);
        for ((price, &n), extra) in self.run.iter_mut().zip(&self.runs).zip(EXTRA_LL) {
            *price = of(n) + 256 * u32::from(extra);
        }
        let of = price(&self.offsets, 32);
        for (code, (price, &n)) in self.offset.iter_mut().zip(&self.offsets).enumerate() {
            *price = of(n) + 256 * code as u32;
        }
        let of = price(&self.lens, 53);
        for (len, price) in self.len.iter_mut().enumerate().skip(3) {
            let code = usize::from(len_code(len as u32)) & 63;
            *price = of(self.lens[code]) + 256 * u32::from(EXTRA_ML[code]);
        }
    }
    #[inline(always)]
    fn run(&self, run: u32) -> u32 {
        self.run[usize::from(run_code(run)) & 63]
    }
}

/// How the cheapest path reaches a node.
#[derive(Clone, Copy, Default)]
struct Node {
    /// The match that ends here, or a length of 0 for a literal.
    offset: u32,
    len: u32,
    /// The literals since the last match.
    run: u32,
    recent: [u32; 3],
}

#[derive(Clone)]
pub struct Optimal {
    trees: Trees,
    strategy: u32,
    prices: Prices,
    /// The prices are for this piece of text.
    seeded: bool,
    nodes: Vec<Node>,
    price: Vec<u32>,
    matches: Matches,
    path: Vec<(usize, u32, u32)>,
    /// Another way to describe a block.
    other: Sequences,
}

/// How often each byte, run, and length occurs in a block, and the bits that
/// follow their codes.
struct Shape {
    bytes: [u32; 256],
    runs: [u32; 64],
    lens: [u32; 64],
    extra: u32,
}
impl Shape {
    fn of(found: &Sequences) -> Self {
        let mut shape = Self {
            bytes: count(found.literals()),
            runs: [0; 64],
            lens: [0; 64],
            extra: 0,
        };
        for s in &found.list {
            let run = usize::from(run_code(s.run)) & 63;
            let len = usize::from(len_code(s.len)) & 63;
            shape.runs[run] += 1;
            shape.lens[len] += 1;
            shape.extra += u32::from(EXTRA_LL[run]) + u32::from(EXTRA_ML[len]);
        }
        shape
    }
    fn price(&self) -> u32 {
        entropy(&self.bytes, 5) + entropy(&self.runs, 7) + entropy(&self.lens, 7) + self.extra
    }
}

/// The same matches, but each starts as early as it can behind one literal.
/// Returns whether that changes any.
fn stretch(part: &Part, mut recent: [u32; 3], found: &Sequences, out: &mut Sequences) -> bool {
    out.clear();
    let mut anchor = part.start;
    let mut changed = false;
    for s in &found.list {
        recent = after(recent, s.offset, s.run == 0);
        let at = anchor + s.run as usize;
        let old = at - recent[0] as usize;
        let most = (s.run as usize).saturating_sub(1).min(old - part.low);
        let back = before(part.data, old, at, most);
        changed |= back != 0;
        out.push(
            part.data,
            anchor,
            at - back,
            s.offset,
            s.len as usize + back,
        );
        anchor = at + s.len as usize;
    }
    changed
}

impl Find for Trees {
    #[inline(always)]
    fn find(&mut self, part: &Part, at: usize, best: &mut Found) {
        let mut found = Vec::new();
        self.matches(part, at, &mut found);
        for (dist, len) in found {
            let gain = gain(len as usize, dist);
            if gain > best.gain {
                let len = len as usize;
                *best = Found { len, dist, gain };
            }
        }
    }
    fn leave(&mut self, part: &Part, at: usize, to: usize) {
        self.fill(part, at + 1);
        self.next = self.next.max(part.position(to));
    }
}

impl Optimal {
    pub fn new(p: &Params) -> Self {
        Self {
            trees: Trees::new(p),
            strategy: p.strategy,
            prices: Prices::new(),
            seeded: false,
            nodes: vec![Node::default(); NODES],
            price: vec![0; NODES],
            matches: Vec::new(),
            path: Vec::new(),
            other: Sequences::default(),
        }
    }
    pub fn retune(&mut self, p: &Params) {
        self.trees.retune(p);
        self.strategy = p.strategy;
    }
    pub fn tables(&mut self) -> [&mut [u32]; 4] {
        let t = &mut self.trees;
        [
            &mut t.heads,
            t.links.as_flattened_mut(),
            &mut t.short,
            std::slice::from_mut(&mut t.next),
        ]
    }
    /// Another piece of text starts, or the same one goes on elsewhere.
    pub fn reset(&mut self) {
        self.seeded = false;
    }
    pub fn learn(&mut self, part: &Part) {
        // The order of the trees must not depend on what follows, as they can
        // serve again before another text.
        let end = part.start;
        self.trees.next = part.position(part.low);
        self.trees.fill(&Part { end, ..*part }, end);
    }

    /// First counts for the prices: what a fast search finds in the block.
    fn seed(&mut self, part: Part) {
        self.seeded = true;
        self.prices = Prices::new();
        let quick = Params {
            hash: 15,
            chain: 14,
            min_match: 5,
            strategy: 2,
            ..Params::new(3, None)
        };
        let mut quick = crate::matcher::Matcher::new(quick, None);
        quick.block(part);
        let mut rest = quick.found.literals();
        for &s in &quick.found.list {
            let (run, after) = rest.split_at(s.run as usize);
            rest = after;
            self.prices.add(run, s);
        }
        for &byte in rest {
            self.prices.bytes[usize::from(byte)] += 1;
        }
    }

    pub fn block(
        &mut self,
        recent: &mut [u32; 3],
        part: Part,
        mut anchor: usize,
        distant: &[(usize, usize, u32)],
        out: &mut Sequences,
    ) -> usize {
        if self.strategy == 6 {
            return crate::matcher::lazy::<_, 2>(&mut self.trees, recent, part, anchor, out);
        }
        if !self.seeded {
            self.seed(part);
        }
        self.prices.fade();
        self.prices.update();
        let last = part.end.saturating_sub(8);
        let known = *recent;
        let mut at = part.start + usize::from(part.start == part.low);
        let mut priced = at;
        let mut distant = distant.iter().copied().peekable();
        while at < last {
            let Some((end, offsets)) = self.path(&part, at, anchor, recent, &mut distant) else {
                let step = 1 + ((at - anchor) >> 8);
                if step > 4 {
                    self.trees.leave(&part, at, at + step);
                }
                at += step;
                continue;
            };
            for &(to, offset, len) in self.path.iter().rev() {
                let from = to - len as usize;
                debug_assert!(
                    offset <= 3 || {
                        let old = from - (offset - 3) as usize;
                        common(part.data, old, from, part.end) >= len as usize
                    }
                );
                out.push(part.data, anchor, from, offset, len as usize);
                let run = (from - anchor) as u32;
                let s = Sequence { run, offset, len };
                self.prices.add(&part.data[anchor..from], s);
                anchor = to;
            }
            *recent = offsets;
            at = end;
            if at - priced > 1024 {
                priced = at;
                self.prices.update();
            }
        }
        // By the prices, what a block does often is cheap, so it goes on to do
        // that. Starting each match early can take less, once all do it.
        if stretch(&part, known, out, &mut self.other) {
            let (these, those) = (Shape::of(out), Shape::of(&self.other));
            if those.price() < these.price() {
                self.prices.replace(&these, &those);
                std::mem::swap(out, &mut self.other);
            }
        }
        anchor
    }

    /// Find the cheapest path from `at` to a place where a new one can start,
    /// and return that and the recent offsets there. None means that nothing
    /// repeats at `at`.
    #[inline(never)]
    fn path(
        &mut self,
        part: &Part,
        at: usize,
        anchor: usize,
        recent: &[u32; 3],
        distant: &mut std::iter::Peekable<impl Iterator<Item = (usize, usize, u32)>>,
    ) -> Option<(usize, [u32; 3])> {
        let Self {
            trees,
            prices,
            nodes,
            price,
            matches,
            path,
            ..
        } = self;
        let nodes: &mut [Node; NODES] = nodes.first_chunk_mut()?;
        let price: &mut [u32; NODES] = price.first_chunk_mut()?;
        let nice = trees.nice;
        let quick = self.strategy == 7;
        nodes[0] = Node {
            offset: 0,
            len: 0,
            run: (at - anchor) as u32,
            recent: *recent,
        };
        price[0] = prices.run(nodes[0].run);
        let mut reached = 0;
        let mut cur = 0;
        loop {
            let here = at + cur;
            if cur != 0 {
                let before = nodes[cur - 1];
                let literal = price[cur - 1] + prices.byte[usize::from(part.data[here - 1])]
                    - prices.run(before.run)
                    + prices.run(before.run + 1);
                if literal < price[cur] {
                    price[cur] = literal;
                    nodes[cur] = Node {
                        offset: 0,
                        len: 0,
                        run: before.run + 1,
                        recent: before.recent,
                    };
                } else {
                    let from = nodes[cur - nodes[cur].len as usize];
                    nodes[cur].run = 0;
                    nodes[cur].recent = after(from.recent, nodes[cur].offset, from.run == 0);
                }
                if cur == reached || cur >= SPAN {
                    break;
                }
                // A match that costs no more than being here ends a byte on.
                if quick && price[cur + 1] <= price[cur] + 128 {
                    cur += 1;
                    continue;
                }
            }
            if here + 8 > part.end {
                if reached == 0 {
                    return None;
                }
                cur += 1;
                continue;
            }
            trees.matches(part, here, matches);
            while distant.next_if(|m| m.0 + m.1 <= here + 3).is_some() {}
            if let Some(&(start, len, dist)) = distant.peek() {
                let len = (start + len).wrapping_sub(here) as u32;
                if start <= here && matches.last().is_none_or(|m| m.1 < len) {
                    matches.push((dist, len));
                }
            }
            let node = nodes[cur];
            let base = price[cur] + prices.run[0];
            let mut longest = matches.last().map_or(0, |m| m.1 as usize);
            let mut far = matches.last().map_or(0, |m| m.0 + 3);
            let [one, two, three] = node.recent;
            let known = if node.run == 0 {
                [two, three, one.wrapping_sub(1)]
            } else {
                [one, two, three]
            };
            let v = half(part.data, here) << 8;
            let mut seen = 2;
            for (value, dist) in (1..).zip(known) {
                if !part.reaches(here, dist) || half(part.data, here - dist as usize) << 8 != v {
                    continue;
                }
                let len = common(part.data, here - dist as usize, here, part.end);
                if len > longest {
                    longest = len;
                    far = value;
                }
                if len <= seen {
                    continue;
                }
                let most = len.min(LONG);
                extend(price, &mut reached, cur + most);
                let base = base + prices.offset[value.ilog2() as usize];
                for len in 3..=most {
                    let cost = base + prices.len[len];
                    if cost < price[cur + len] {
                        price[cur + len] = cost;
                        nodes[cur + len].offset = value;
                        nodes[cur + len].len = len as u32;
                    }
                }
                seen = len;
            }
            if longest >= nice || cur + longest >= SPAN {
                // Nothing beats a match of this length.
                path.clear();
                path.push((here + longest, far, longest as u32));
                trace(nodes, at, cur, path);
                let recent = after(node.recent, far, node.run == 0);
                return Some((here + longest, recent));
            }
            if longest == 0 && cur == 0 {
                return None;
            }
            let mut least = 3;
            for &(dist, len) in matches.iter() {
                let len = len as usize;
                extend(price, &mut reached, cur + len);
                let base = base + prices.offset[(dist + 3).ilog2() as usize];
                for len in least..=len {
                    let cost = base + prices.len[len];
                    if cost < price[cur + len] {
                        price[cur + len] = cost;
                        nodes[cur + len].offset = dist + 3;
                        nodes[cur + len].len = len as u32;
                    }
                }
                least = len + 1;
            }
            cur += 1;
        }
        path.clear();
        trace(nodes, at, cur, path);
        Some((at + cur, nodes[cur].recent))
    }
}

/// Add the matches of the path to node `cur`, the last one first: where each
/// ends, its offset value, and its length.
fn trace(nodes: &[Node; NODES], at: usize, mut cur: usize, path: &mut Vec<(usize, u32, u32)>) {
    while cur != 0 {
        let node = nodes[cur];
        if node.len == 0 {
            cur -= 1;
        } else {
            path.push((at + cur, node.offset, node.len));
            cur -= node.len as usize;
        }
    }
}

/// Make the nodes up to `to` reachable, at no price that is known yet.
#[inline(always)]
fn extend(price: &mut [u32; NODES], reached: &mut usize, to: usize) {
    if to > *reached {
        price[*reached + 1..=to].fill(u32::MAX);
        *reached = to;
    }
}

/// The recent offsets after an offset value, section 3.1.1.5.
pub fn after([one, two, three]: [u32; 3], value: u32, at_once: bool) -> [u32; 3] {
    if value > 3 {
        return [value - 3, one, two];
    }
    match value + u32::from(at_once) {
        1 => [one, two, three],
        2 => [two, one, three],
        3 => [three, one, two],
        _ => [one - 1, one, two],
    }
}
