//! The encoding of a character can only start on a unit boundary, so bytes
//! find a required prefix. Folding is for ASCII alone. Keep the
//! comparison bounded even for long literals with many near matches.
use super::{Inst, Prog, Unit};
use bu_bytes::{ByteSlice, Charset};
use bu_sys::places::{in_block, pair_in, BLOCK, PAIRS, PAIR_BITS};
use std::ops::Range;

#[test]
fn exact_search_checks_short_tails_and_overlapping_candidates() {
    for len in 1..=32 {
        let mut key = vec![b'a'; len];
        key[len - 1] = b'b';
        let literal = Prefix::literal(key.clone());
        for pad in 0..32 {
            let mut text = vec![b'a'; pad];
            text.extend_from_slice(&key);
            assert_eq!(literal.find(&text), Some(pad..text.len()));
            text.pop();
            assert_eq!(literal.find(&text), None);
            text.push(0xff);
            assert_eq!(literal.find(&text), None);
        }
    }
}

pub(super) struct Prefix {
    bytes: Vec<u8>,
    first: u64,
    second: u64,
    end: u64,
    /// Either case will do, in the characters of the text.
    fold: Option<(Charset, fn(char) -> char)>,
    pub(super) complete: bool,
    /// The bytes, and nothing else, lead to the rest of the program.
    pub(super) bare: bool,
}

impl Prefix {
    pub(super) fn literal(bytes: Vec<u8>) -> Self {
        let first = splat(bytes[0]);
        let second = splat(bytes[1.min(bytes.len() - 1)]);
        let end = splat(bytes[bytes.len() - 1]);
        Self {
            bytes,
            first,
            second,
            end,
            fold: None,
            complete: true,
            bare: true,
        }
    }

    pub(super) fn new(p: &Prog) -> Option<Self> {
        let mut bytes = Vec::new();
        let mut complete = true;
        let mut bare = !p.icase;
        for (pc, inst) in p.insts.iter().enumerate() {
            match *inst {
                Inst::Save(_) | Inst::Reset(_) => {}
                Inst::Jmp(to) if to as usize == pc + 1 => {}
                Inst::Assert(_) => (complete, bare) = (false, false),
                Inst::Rune(Unit::Scalar(c)) if (c.is_ascii() || !p.icase) && bytes.len() < 32 => {
                    bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                }
                Inst::Rune(Unit::Invalid(b)) if p.exact(b) && bytes.len() < 32 => {
                    bytes.push(b);
                }
                Inst::Match => break,
                _ => {
                    complete = false;
                    break;
                }
            }
        }
        (!bytes.is_empty()).then(|| Self {
            complete,
            bare,
            fold: p.icase.then_some((p.charset, p.folding())),
            ..Self::literal(bytes)
        })
    }

    pub(super) fn len(&self) -> usize {
        self.bytes.len()
    }
    /// Whether these are its bytes, in the same case.
    pub(super) fn is(&self, bytes: &[u8]) -> bool {
        self.fold.is_none() && self.bytes == bytes
    }

    #[inline]
    pub(super) fn find(&self, text: &[u8]) -> Option<Range<usize>> {
        match self.fold {
            Some((charset, fold)) => self.folded(text, charset, fold),
            None => self.exact(text),
        }
    }

    fn folded(
        &self,
        text: &[u8],
        charset: Charset,
        fold: fn(char) -> char,
    ) -> Option<Range<usize>> {
        let key = &self.bytes;
        let last = key.len() - 1;
        let count = text.len().checked_sub(last)?;
        let verify = |pos: usize| {
            let first = text[pos];
            if first.is_ascii() && !first.eq_ignore_ascii_case(&key[0]) {
                return None;
            }
            let part = &text[pos..pos + key.len()];
            if charset == Charset::Bytes || part.is_ascii() {
                return part
                    .eq_ignore_ascii_case(key)
                    .then_some(pos..pos + key.len());
            }
            // Compare units only at a candidate. Checking the entire tail
            // for ASCII on successive matches would be quadratic.
            let mut units = text[pos..].units();
            let mut end = pos;
            for &byte in key {
                let c = units.next()?.scalar()?;
                if fold(c) != char::from(byte.to_ascii_lowercase()) {
                    return None;
                }
                end += c.len_utf8();
            }
            Some(pos..end)
        };
        // A folded scalar can change width. In that case filter on
        // the first byte only and admit non-ASCII candidates.
        let first = self.first;
        let end = self.end;
        scan(
            count,
            |i| {
                let word = chunk(text, i);
                // If the two windows cover the intervening bytes
                // and both are ASCII, folding preserves the width.
                if last <= 8 {
                    let tail = chunk(text, i + last);
                    if (word | tail) & splat(0x80) == 0 {
                        return zeros(((word ^ first) | (tail ^ end)) & !splat(0x20));
                    }
                }
                zeros((word ^ first) & !splat(0x20)) | (word & splat(0x80))
            },
            verify,
        )
    }

    #[inline]
    fn exact(&self, text: &[u8]) -> Option<Range<usize>> {
        let len = self.bytes.len();
        let last = text.len().checked_sub(len)?;
        if len == 1 {
            return find_byte(text, self.bytes[0]).map(|i| i..i + 1);
        }
        if let Some(end) = text.len().checked_sub(PAIRS + 1) {
            let mut i = 0;
            loop {
                let part = text[i..].first_chunk().unwrap_or(&[0; PAIRS + 1]);
                let mut hits = pair_in(part, self.first as u8, self.second as u8);
                while hits != 0 {
                    let pos = i + (hits.trailing_zeros() / PAIR_BITS) as usize;
                    if text[pos..].starts_with(&self.bytes) {
                        return Some(pos..pos + len);
                    }
                    hits &= hits - 1;
                }
                if i >= end {
                    return None;
                }
                // What the last part has in common with the one before it is no match.
                i = (i + PAIRS).min(end);
            }
        }
        let mut i = 0;
        // Adjacent probes cover eight starts with only nine bytes,
        // even when fewer than eight full literals would fit.
        while let Some(block) = text[i..].first_chunk::<9>() {
            let diff = (chunk(block, 0) ^ self.first) | (chunk(block, 1) ^ self.second);
            // A zero byte borrows from its neighbor. This may also flag
            // a following 01 byte, but every candidate is verified below.
            let mut hits = diff.wrapping_sub(splat(1)) & !diff & splat(0x80);
            while hits != 0 {
                let pos = i + hits.trailing_zeros() as usize / 8;
                if text[pos..].starts_with(&self.bytes) {
                    return Some(pos..pos + len);
                }
                hits &= hits - 1;
            }
            i += 8;
            if i > last {
                return None;
            }
        }
        while i <= last {
            if text[i] == self.first as u8 && text[i..].starts_with(&self.bytes) {
                return Some(i..i + len);
            }
            i += 1;
        }
        None
    }
}

pub(super) fn splat(b: u8) -> u64 {
    u64::from_le_bytes([b; 8])
}

pub(super) fn chunk(text: &[u8], pos: usize) -> u64 {
    u64::from_le_bytes(text[pos..pos + 8].try_into().unwrap())
}

pub(super) fn zeros(diff: u64) -> u64 {
    // Clear the high bits before adding so lanes cannot carry.
    let low = splat(0x7f);
    !(((diff & low) + low) | diff | low)
}

pub(super) fn scan(
    count: usize,
    mask: impl Fn(usize) -> u64,
    verify: impl Fn(usize) -> Option<Range<usize>>,
) -> Option<Range<usize>> {
    if count < 8 {
        return (0..count).find_map(verify);
    }
    let mut i = 0;
    loop {
        let mut hits = mask(i);
        while hits != 0 {
            let pos = i + hits.trailing_zeros() as usize / 8;
            if let Some(hit) = verify(pos) {
                return Some(hit);
            }
            hits &= hits - 1;
        }
        if i == count - 8 {
            return None;
        }
        // Overlap the last word. Any earlier candidates in it already
        // failed verification, so the first success is still leftmost.
        i = (i + 8).min(count - 8);
    }
}

/// The last place of B in S.
pub(super) fn find_last_byte(s: &[u8], b: u8) -> Option<usize> {
    let mut end = s.len();
    for block in s.rchunks_exact(32) {
        if block.iter().fold(false, |hit, &x| hit | (x == b)) {
            break;
        }
        end -= block.len();
    }
    while let Some(word) = s[..end].last_chunk::<8>() {
        let hits = zeros(u64::from_le_bytes(*word) ^ splat(b));
        if hits != 0 {
            return Some(end - 1 - hits.leading_zeros() as usize / 8);
        }
        end -= word.len();
    }
    s[..end].iter().rposition(|&x| x == b)
}

#[test]
fn bytes_are_found_from_both_ends() {
    for len in 0..80 {
        for (i, j) in (0..len).flat_map(|i| (i..len).map(move |j| (i, j))) {
            let mut text = vec![b'\n' + 1; len];
            assert_eq!(find_last_byte(&text, b'\n'), None);
            text[i] = b'\n';
            text[j] = b'\n';
            assert_eq!(find_byte(&text, b'\n'), Some(i));
            assert_eq!(find_last_byte(&text, b'\n'), Some(j));
        }
    }
}

/// How many bytes of S are B.
pub fn count_byte(s: &[u8], b: u8) -> usize {
    const LANES: usize = 64;
    let mut count = 0;
    // A lane holds a sum of 255 at most.
    for part in s.chunks(255 * LANES) {
        let mut lanes = [0u8; LANES];
        let blocks = part.chunks_exact(LANES);
        count += blocks.remainder().iter().filter(|&&x| x == b).count();
        for block in blocks {
            for (lane, &x) in lanes.iter_mut().zip(block) {
                *lane = lane.wrapping_add(u8::from(x == b));
            }
        }
        count += lanes.iter().map(|&n| usize::from(n)).sum::<usize>();
    }
    count
}

/// The place of B in S. Whole blocks are compared at a time, after two words at the start, as the
/// end of a short line is there.
pub fn find_byte(s: &[u8], b: u8) -> Option<usize> {
    if s.len() >= 16 {
        for at in [0, 8] {
            let places = zeros(chunk(s, at) ^ splat(b));
            if places != 0 {
                return Some(at + places.trailing_zeros() as usize / 8);
            }
        }
    }
    for (i, block) in s.as_chunks::<BLOCK>().0.iter().enumerate() {
        let places = in_block(block, b);
        if places != 0 {
            return Some(i * BLOCK + places.trailing_zeros() as usize);
        }
    }
    let mut at = s.len() - s.len() % BLOCK;
    const ONES: u64 = u64::from_le_bytes([1; 8]);
    while let Some(word) = s[at..].first_chunk::<8>() {
        // The lowest byte that is zero is also the lowest that borrows.
        let diff = u64::from_le_bytes(*word) ^ (ONES * u64::from(b));
        let hits = diff.wrapping_sub(ONES) & !diff & (ONES << 7);
        if hits != 0 {
            return Some(at + hits.trailing_zeros() as usize / 8);
        }
        at += word.len();
    }
    s[at..].iter().position(|&x| x == b).map(|i| at + i)
}
