//! Find repeated text, as RFC 1951 section 4 suggests: chains of the positions
//! that share a hash, and a look one byte ahead before a match is taken.
use super::*;
use deflate::Block;

/// How hard a level looks.
pub(super) struct Effort {
    /// The most positions of a chain that a search visits, and the most while a
    /// match of `good` bytes is at hand.
    depth: usize,
    less: usize,
    good: usize,
    /// A match of this length ends a search.
    nice: usize,
    /// The longest match that leaves a look one byte ahead.
    lazy: usize,
}
const fn effort(depth: usize, less: usize, good: usize, nice: usize, lazy: usize) -> Effort {
    Effort {
        depth,
        less,
        good,
        nice,
        lazy,
    }
}
/// Level 0 has no use for a search.
pub(super) const EFFORT: [Effort; 10] = [
    effort(0, 0, 0, 0, 0),
    effort(3, 3, 258, 16, 0),
    effort(8, 4, 8, 64, 8),
    effort(16, 6, 8, 96, 16),
    effort(24, 8, 8, 128, 24),
    effort(40, 12, 8, 160, 32),
    effort(72, 20, 8, 224, 64),
    effort(144, 40, 8, 258, 96),
    effort(512, 128, 16, 258, 128),
    effort(2048, 512, 32, 258, 257),
];

/// The most that goes into one block. A stored one holds no more.
pub(super) const BLOCK: usize = 65535;
/// Room for the window, a block, one byte more, and a whole word after each.
const ROOM: usize = 1 << 17;
/// There is no room for a whole block behind this place.
pub(super) const FULL: usize = ROOM - BLOCK - 1;
const HASH: u32 = 15;
const SHORT: u32 = 13;
/// Matches of three bytes cost more than the bytes do from farther away.
const NEAR: u32 = 4096;

/// The text at hand, and where each part of it occurred before.
///
/// A position counts from the start of all text, modulo 2^32, so that nothing
/// has to be cleared before the next block or stream: what the heads hold of
/// another one is farther away than the window reaches. An old value that seems
/// to be near after 2^32 bytes leads to text that does not match.
pub(super) struct Text {
    data: Box<[u8; ROOM + 8]>,
    /// Where the text ends in `data`.
    pub end: usize,
    /// The position of the first byte in `data`, and the first index that the
    /// chains don't have.
    base: u32,
    next: usize,
    /// The last position of each hash of four bytes, and of three.
    heads: Box<[u32; 1 << HASH]>,
    shorts: Box<[u32; 1 << SHORT]>,
    /// From each position back to the one before with the same hash. Zero is none.
    chain: Box<[u16; ROOM]>,
    short: Box<[u16; ROOM]>,
}

fn zeros<T: Clone + Default, const N: usize>() -> Box<[T; N]> {
    let Ok(array) = vec![T::default(); N].into_boxed_slice().try_into() else {
        unreachable!("the size is the same")
    };
    array
}

#[inline(always)]
fn word(data: &[u8; ROOM + 8], at: usize) -> u32 {
    u32::from_le_bytes(*data[at & (ROOM - 1)..].first_chunk().unwrap())
}

/// How far the text at `at` agrees with the text at `old`, up to `most` bytes.
#[inline(always)]
fn common(data: &[u8; ROOM + 8], old: usize, at: usize, most: usize) -> usize {
    let long =
        |at: usize| -> u64 { u64::from_le_bytes(*data[at & (ROOM - 1)..].first_chunk().unwrap()) };
    let mut n = 0;
    while n < most {
        let other = long(old + n) ^ long(at + n);
        if other != 0 {
            return (n + (other.trailing_zeros() / 8) as usize).min(most);
        }
        n += 8;
    }
    most
}

impl Default for Text {
    fn default() -> Self {
        Self {
            data: zeros(),
            end: 0,
            base: WINDOW as u32 + 1,
            next: 0,
            heads: zeros(),
            shorts: zeros(),
            chain: zeros(),
            short: zeros(),
        }
    }
}

impl Text {
    pub fn bytes(&self) -> &[u8] {
        &self.data[..self.end]
    }
    /// The place for text that follows, up to a block's end after `start`.
    pub fn room(&mut self, start: usize) -> &mut [u8] {
        &mut self.data[self.end..start + BLOCK + 1]
    }
    /// Forget the text ahead of `from`.
    pub fn slide(&mut self, from: usize) {
        if from == 0 {
            return;
        }
        self.data.copy_within(from..self.end, 0);
        self.chain.copy_within(from..self.end, 0);
        self.end -= from;
        self.next = self.next.saturating_sub(from);
        self.base = self.base.wrapping_add(from as u32);
    }
    /// Forget the text ahead of `from`, and find nothing there again.
    pub fn cut(&mut self, from: usize) {
        self.slide(from);
        self.next = 0;
        // A stream is the same after any other, also far on.
        if self.base >= 1 << 31 {
            self.heads.fill(0);
            self.shorts.fill(0);
            self.base = 0;
        }
        self.base += WINDOW as u32 + 1;
    }
    /// Begin another stream, which has nothing in common with this one.
    pub fn restart(&mut self) {
        self.cut(self.end);
    }

    /// Add the positions up to `end` to the chains, as far as four bytes are there.
    fn index(&mut self, end: usize) {
        let data = &*self.data;
        let end = end.min(self.end).saturating_sub(3);
        let near = |distance: u32, most: u32| if distance <= most { distance as u16 } else { 0 };
        for at in self.next..end {
            let now = self.base.wrapping_add(at as u32);
            let v = word(data, at);
            // The factor is the golden ratio's fraction in 32 bits.
            let hash = (v.wrapping_mul(0x9e37_79b1) >> (32 - HASH)) as usize;
            let old = std::mem::replace(&mut self.heads[hash], now);
            self.chain[at & (ROOM - 1)] = near(now.wrapping_sub(old), WINDOW as u32);
            let hash = ((v << 8).wrapping_mul(0x9e37_79b1) >> (32 - SHORT)) as usize;
            let old = std::mem::replace(&mut self.shorts[hash], now);
            self.short[at & (ROOM - 1)] = near(now.wrapping_sub(old), NEAR);
        }
        self.next = self.next.max(end);
    }

    /// A match at `at` that is longer than `len`, and how far back it is, or two zeros.
    #[inline(always)]
    fn search(
        &self,
        at: usize,
        end: usize,
        mut len: usize,
        depth: usize,
        nice: usize,
    ) -> (usize, usize) {
        let data = &*self.data;
        let most = 258.min(end - at);
        if most <= len || most < 4 {
            return (0, 0);
        }
        let mut found = 0;
        if len < 3 {
            let back = usize::from(self.short[at & (ROOM - 1)]);
            if back != 0 && back <= at && (word(data, at - back) ^ word(data, at)) << 8 == 0 {
                len = 3;
                found = back;
            }
        }
        // A longer match agrees in the byte after the best one, and in those ahead of it.
        let mut ahead = len.max(3) - 3;
        let mut tail = word(data, at + ahead);
        let mut old = at;
        for _ in 0..depth {
            let step = usize::from(self.chain[old & (ROOM - 1)]);
            if step == 0 || step > old {
                break;
            }
            old -= step;
            if at - old > WINDOW {
                break;
            }
            if word(data, old + ahead) == tail {
                let n = common(data, old, at, most);
                if n > len {
                    len = n;
                    found = at - old;
                    if n >= nice || n == most {
                        break;
                    }
                    ahead = n - 3;
                    tail = word(data, at + ahead);
                }
            }
        }
        if found == 0 {
            (0, 0)
        } else {
            (len, found)
        }
    }

    /// Divide the text from `start` to `end` into bytes and matches.
    pub fn parse(&mut self, start: usize, end: usize, level: u8, block: &mut Block) {
        self.index(end);
        block.clear();
        let level = usize::from(level);
        // The first level looks neither far nor ahead. Its loop is one of its own.
        if level == 1 {
            self.tokens(start, end, &EFFORT[1], block);
        } else {
            self.tokens(start, end, &EFFORT[level], block);
        }
    }

    #[inline(always)]
    fn tokens(&self, start: usize, end: usize, effort: &Effort, block: &mut Block) {
        let mut at = start;
        let mut next = None;
        while at < end {
            let (len, distance) = next
                .take()
                .unwrap_or_else(|| self.search(at, end, 2, effort.depth, effort.nice));
            if len == 0 {
                block.byte(self.data[at]);
                at += 1;
                continue;
            }
            if len <= effort.lazy {
                let depth = if len >= effort.good {
                    effort.less
                } else {
                    effort.depth
                };
                // A tie keeps this match.
                let better = self.search(at + 1, end, len, depth, effort.nice);
                if better.0 != 0 {
                    block.byte(self.data[at]);
                    next = Some(better);
                    at += 1;
                    continue;
                }
            }
            block.copy(len, distance);
            at += len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deflate::Token;

    fn parse(data: &[u8], start: usize, level: u8) -> Vec<Token> {
        let mut text = Text::default();
        text.data[..data.len()].copy_from_slice(data);
        text.end = data.len();
        let mut block = Block::default();
        text.parse(start, data.len(), level, &mut block);
        block.tokens
    }

    #[test]
    fn a_match_reaches_back_over_the_whole_window() {
        let mut data = vec![0; WINDOW];
        data[..5].copy_from_slice(b"abcde");
        data.extend_from_slice(b"abcde");
        for level in [1, 6] {
            assert_eq!(parse(&data, WINDOW, level), [Token::copy(5, 32768)]);
        }
        data.insert(5, 0);
        assert_eq!(parse(&data, WINDOW + 1, 6).len(), 5);
    }

    #[test]
    fn the_look_ahead_must_beat_the_match() {
        // The first match is "abcd". The one at 'b' either ties it or wins by one
        // byte at the very end of the block.
        let prefix = b"abcd!bcdef?";
        let tie = [prefix.as_slice(), b"abcde"].concat();
        assert_eq!(
            parse(&tie, prefix.len(), 6),
            [Token::copy(4, 11), Token::byte(b'e')]
        );
        let win = [prefix.as_slice(), b"abcdef"].concat();
        assert_eq!(
            parse(&win, prefix.len(), 6),
            [Token::byte(b'a'), Token::copy(5, 7)]
        );
    }
}
