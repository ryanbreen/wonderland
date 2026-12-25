//! The fast mode: take the match that seems to save the most, unless one that
//! starts a byte or two later saves more. Nothing is priced exactly.
//!
//! Each position is filed under a hash of its first bytes, in chains, and
//! under a hash of its first three. The tables keep the low 32 bits of a
//! one-based position. The bytes themselves say whether a position repeats, so
//! an entry that is too old does no harm.
use super::{finder::length, parser::again, *};

/// Bytes that a search may read from its position on.
const WORD: usize = 8;
/// The hashes are made, and their entries read, this long before they are
/// needed, as most entries are not in a near cache.
const AHEAD: usize = 8;
const SHORT: u32 = 16;

pub(super) struct Quick {
    heads: Vec<u32>,
    short: Vec<u32>,
    /// The position before each one that has the same hash.
    links: Vec<u32>,
    dict: usize,
    depth: usize,
    nice: usize,
    /// How much of a word the hash covers.
    mask: u32,
    hashes: [[u32; 2]; AHEAD],
    /// The hashes start at this position, and the one before is filed.
    next: usize,
    /// What was read ahead, so that the compiler keeps the reads.
    seen: u32,
}

/// A match, and an estimate of the half bits that it saves.
#[derive(Clone, Copy)]
struct Found {
    len: usize,
    /// One-based, or below four the number of a repeat.
    from: u32,
    gain: i32,
}
const NOTHING: Found = Found {
    len: 0,
    from: 0,
    gain: 0,
};
const REPS: u32 = 4;

#[inline(always)]
fn word(data: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(*data[at..].first_chunk().unwrap())
}
#[inline(always)]
fn half(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(*data[at..].first_chunk().unwrap())
}
/// How far two texts agree. `end - at` is at most the longest match.
#[inline(always)]
fn common(data: &[u8], old: usize, at: usize, end: usize) -> usize {
    let mut n = 0;
    while at + n + WORD <= end {
        let x = word(data, old + n) ^ word(data, at + n);
        if x != 0 {
            return n + (x.trailing_zeros() / 8) as usize;
        }
        n += WORD;
    }
    while at + n < end && data[old + n] == data[at + n] {
        n += 1;
    }
    n
}

impl Quick {
    pub(super) fn new(o: Options) -> Option<Self> {
        let (fast, nice, finder, depth) = o.settings();
        let mask = match finder {
            FinderKind::Hc3 => 0xff_ffff,
            FinderKind::Hc4 => u32::MAX,
            _ => return None,
        };
        let dict = o.dict();
        fast.then(|| Self {
            heads: vec![0; (dict / 2).next_power_of_two().clamp(1 << 15, 1 << 22)],
            short: vec![0; 1 << SHORT],
            links: vec![0; dict.next_power_of_two()],
            dict,
            depth: if depth == 0 { 48 } else { depth },
            nice,
            mask,
            hashes: [[0; 2]; AHEAD],
            next: usize::MAX,
            seen: 0,
        })
    }

    /// The input has no more than this, and nothing is filed yet.
    pub(super) fn fit(&mut self, len: usize) {
        let size = len.next_power_of_two().max(1 << 10);
        self.heads.truncate(size);
        self.short.truncate(size);
        self.links.truncate(size);
    }
    #[inline(always)]
    fn see(&mut self, data: &[u8], at: usize) -> [u32; 2] {
        let v = half(data, at);
        let long = (v & self.mask).wrapping_mul(0x9e37_79b9) >> (32 - self.heads.len().ilog2());
        let short = (v << 8).wrapping_mul(0x9e37_79b9) >> (32 - self.short.len().ilog2());
        self.seen ^= self.heads[long as usize] ^ self.short[short as usize];
        [long, short]
    }
    /// File the position, and return the last ones with its hashes.
    #[inline(always)]
    fn file(&mut self, data: &[u8], at: usize, base: usize) -> [u32; 2] {
        let pos = base + at;
        let [long, short] = self.hashes[pos % AHEAD];
        self.hashes[pos % AHEAD] = self.see(data, at + AHEAD);
        self.next = pos + 1;
        let now = (pos as u32).wrapping_add(1);
        let old = std::mem::replace(&mut self.heads[long as usize], now);
        let slot = pos & (self.links.len() - 1);
        self.links[slot] = old;
        let near = std::mem::replace(&mut self.short[short as usize], now);
        [old, near]
    }

    /// The best match at a position, and how long the longest one is.
    #[inline(always)]
    fn find(&mut self, data: &[u8], at: usize, base: usize, reps: &[usize; 4]) -> Found {
        let [mut old, near] = self.file(data, at, base);
        let now = ((base + at) as u32).wrapping_add(1);
        let end = data.len().min(at + MAX_LEN);
        let reach = at.min(self.dict);
        let v = half(data, at);
        let mut best = NOTHING;
        for (i, &dist) in reps.iter().enumerate() {
            if dist > reach || (half(data, at - dist) ^ v) as u16 != 0 {
                continue;
            }
            let len = common(data, at - dist, at, end);
            let gain = LITERAL * len as i32 - REPEAT - i as i32;
            if gain > best.gain {
                let from = i as u32;
                best = Found { len, from, gain };
            }
        }
        if best.len >= self.nice {
            return best;
        }
        let mut longest = 2;
        let mut offer = |dist: usize, len: usize| {
            let gain = LITERAL * len as i32 - MATCH - 2 * dist.ilog2() as i32;
            if gain > best.gain {
                let from = dist as u32 + REPS - 1;
                best = Found { len, from, gain };
            }
        };
        let dist = now.wrapping_sub(near) as usize;
        if dist.wrapping_sub(1) < reach && (half(data, at - dist) ^ v) << 8 == 0 {
            longest = common(data, at - dist, at, end);
            offer(dist, longest);
        }
        for _ in 0..self.depth {
            let dist = now.wrapping_sub(old) as usize;
            if dist.wrapping_sub(1) >= reach || longest >= self.nice || at + longest >= end {
                break;
            }
            let from = at - dist;
            old = self.links[(base + from) & (self.links.len() - 1)];
            // A longer match must agree in the bytes that end past the last.
            let tail = longest.max(3) - 3;
            if half(data, from + tail) != half(data, at + tail) {
                continue;
            }
            let len = common(data, from, at, end);
            if len > longest {
                longest = len;
                offer(dist, len);
            }
        }
        best
    }

    /// Encode until `rc` has `most` bytes, or the data end, but one step at least.
    pub(super) fn parse(
        &mut self,
        (model, state): (&mut Model, &mut State),
        (rc, most): (&mut Range, usize),
        data: &[u8],
        mut at: usize,
        base: usize,
    ) -> Result<usize> {
        let last = data.len().saturating_sub(AHEAD + WORD);
        if at < last && self.next != base + at {
            for i in at..at + AHEAD {
                self.hashes[(base + i) % AHEAD] = self.see(data, i);
            }
        }
        let mut known = None;
        let start = at;
        while at < last && (at == start || rc.len() < most) {
            let mut best = match known.take() {
                Some(found) => found,
                None => self.find(data, at, base, &state.reps),
            };
            if best.len == 0 {
                let token = single(model, state, data, at);
                symbol(model, rc, *state, data, at, token)?;
                state.advance(token);
                at += 1;
                continue;
            }
            let mut filed = at + 1;
            if best.len < self.nice && filed < last {
                let next = self.find(data, filed, base, &state.reps);
                if next.gain > best.gain + LATER {
                    known = Some(next);
                    best = NOTHING;
                }
                filed += 1;
            }
            if best.len == 0 {
                let token = single(model, state, data, at);
                symbol(model, rc, *state, data, at, token)?;
                state.advance(token);
                at += 1;
                continue;
            }
            let token = match best.from {
                i @ 0..REPS => Token::Rep(i as usize, best.len),
                from => Token::Match((from - REPS) as usize + 1, best.len),
            };
            symbol(model, rc, *state, data, at, token)?;
            state.advance(token);
            at += best.len;
            for i in filed..at.min(last) {
                self.file(data, i, base);
            }
        }
        // The last bytes are too few to read ahead.
        while at >= last && at < data.len() {
            let limit = (data.len() - at).min(MAX_LEN);
            let len = length(data, at, state.reps[0], limit);
            let token = if len < 2 {
                Token::Literal(data[at])
            } else {
                Token::Rep(0, len)
            };
            symbol(model, rc, *state, data, at, token)?;
            state.advance(token);
            at += token.len();
        }
        Ok(at)
    }
}

/// Two half bits for each bit that a byte costs as a literal, and those that a
/// match and a repeat cost beside their distance.
const LITERAL: i32 = 11;
const MATCH: i32 = 16;
const REPEAT: i32 = 12;
/// What a match that starts a byte later must save on top.
const LATER: i32 = 6;

/// A literal, or the repeat of a single byte where that is cheaper.
#[inline(always)]
fn single(model: &Model, state: &State, data: &[u8], at: usize) -> Token {
    let byte = data[at];
    if state.reps[0] <= at && data[at - state.reps[0]] == byte && again(model, state, data, at) {
        return Token::Rep(0, 1);
    }
    Token::Literal(byte)
}
