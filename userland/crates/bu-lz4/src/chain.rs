//! Levels 3 to 12: earlier places with the same start are linked to one another. Up to
//! level 9 a match gives way to a longer one just after it. From level 10, the sizes of
//! all ways through a block are compared.
use crate::block::{common, finish, sequence, word, LAST, LEAST, TAIL};
use crate::WINDOW;

const BITS: u32 = 15;

pub struct Finder {
    /// The latest place by the hash of its first four bytes, counted from the start of
    /// the input.
    heads: Box<[u32; 1 << BITS]>,
    /// How far back the one before is, by the last 16 bits of a place. Zero is the end.
    links: Box<[u16; WINDOW + 1]>,
    /// The next place to add.
    next: u32,
    /// How many places to try.
    depth: u32,
    /// A match this long is taken without a look at others.
    enough: usize,
    ways: Option<Vec<Way>>,
}

/// The best way found to a place.
#[derive(Clone, Copy)]
struct Way {
    size: u32,
    /// Literals since the last match, if this is one.
    literals: u32,
    /// The match that ends here, or a length of 1 for a literal.
    length: u32,
    distance: u32,
}

#[derive(Clone, Copy, Default)]
struct Match {
    length: usize,
    distance: usize,
}

#[inline(always)]
fn slot(data: &[u8], at: usize) -> usize {
    (word(data, at).wrapping_mul(0x9e37_79b1) >> (32 - BITS)) as usize
}

impl Finder {
    pub fn new(level: i32) -> Self {
        let (depth, enough) = match level {
            ..=3 => (4, 64),
            4 => (10, 64),
            5 => (16, 128),
            6 => (24, 128),
            7 => (48, 256),
            8 => (56, 256),
            9 => (64, 256),
            10 => (20, 48),
            11 => (96, 96),
            _ => (384, 256),
        };
        Self {
            heads: Box::new([0; 1 << BITS]),
            links: Box::new([0; WINDOW + 1]),
            next: 0,
            depth,
            enough,
            ways: (level >= 10).then(Vec::new),
        }
    }

    pub fn pack(&mut self, data: &[u8], start: usize, base: u32, out: &mut Vec<u8>) {
        let anchor = match data.len().checked_sub(LAST).filter(|&last| last >= start) {
            Some(last) => match self.ways.take() {
                Some(mut ways) => {
                    let anchor = self.compare(data, start, last, base, out, &mut ways);
                    self.ways = Some(ways);
                    anchor
                }
                None => self.choose(data, start, last, base, out),
            },
            None => start,
        };
        finish(out, &data[anchor..]);
    }

    /// Add the places before `at`.
    #[inline]
    fn add(&mut self, data: &[u8], at: usize, base: u32) {
        let mut place = self.next;
        let end = base.wrapping_add(at as u32);
        while place != end {
            let head = &mut self.heads[slot(data, place.wrapping_sub(base) as usize)];
            let distance = place.wrapping_sub(*head);
            self.links[place as usize & WINDOW] = u16::try_from(distance).unwrap_or(0);
            *head = place;
            place = place.wrapping_add(1);
        }
        self.next = end;
    }

    /// The longest match at a place that is longer than `least`, or an empty one.
    #[inline]
    fn find(&mut self, data: &[u8], at: usize, base: u32, least: usize) -> Match {
        self.add(data, at, base);
        let end = data.len() - TAIL;
        let place = base.wrapping_add(at as u32);
        let mut best = Match {
            length: least,
            distance: 0,
        };
        let start = word(data, at);
        // The places tried are those where the bytes from `at + ahead` on came before.
        let mut ahead = least.saturating_sub(LEAST - 1);
        let mut distance = self.latest(data, at, place, ahead);
        for _ in 0..self.depth {
            if distance.wrapping_sub(1) >= WINDOW || distance > at || at + best.length >= end {
                break;
            }
            let early = at - distance;
            if data[early + best.length] == data[at + best.length] && word(data, early) == start {
                let length = LEAST + common(data, early + LEAST, at + LEAST, end);
                if length > best.length {
                    best = Match { length, distance };
                    if length >= self.enough || at + length >= end {
                        break;
                    }
                    // A longer one has the last bytes of this one and the next byte too.
                    // Mostly these come less often than the first bytes.
                    let nearest = self.latest(data, at, place, length + 1 - LEAST);
                    if nearest > distance {
                        (distance, ahead) = (nearest, length + 1 - LEAST);
                        continue;
                    }
                    // The links go on from what the two have in common, and what was added.
                    ahead = (length - LEAST).min(distance - 1);
                }
            }
            let link = self.links[(early + ahead).wrapping_add(base as usize) & WINDOW];
            if link == 0 {
                break;
            }
            distance += usize::from(link);
        }
        if best.distance == 0 {
            best.length = 0;
        }
        best
    }

    /// How far back the bytes `ahead` of a place came last.
    #[inline(always)]
    fn latest(&self, data: &[u8], at: usize, place: u32, ahead: usize) -> usize {
        let head = self.heads[slot(data, at + ahead)];
        place.wrapping_add(ahead as u32).wrapping_sub(head) as usize
    }

    /// Write matches, and return where the literals after the last one start.
    fn choose(&mut self, data: &[u8], start: usize, last: usize, base: u32, out: &mut Vec<u8>) -> usize {
        let (mut anchor, mut at) = (start, start);
        let mut misses = 0;
        while at <= last {
            let mut found = self.find(data, at, base, LEAST - 1);
            if found.length == 0 {
                // Data without repeats are not worth a look at every place.
                misses += 1;
                at += 1 + misses / 256;
                continue;
            }
            misses = 0;
            // A literal more is worth it for a match that reaches further.
            while found.length < self.enough && at < last {
                let later = self.find(data, at + 1, base, found.length);
                if later.length <= found.length {
                    break;
                }
                (found, at) = (later, at + 1);
            }
            let mut early = at - found.distance;
            while at > anchor && early > 0 && data[early - 1] == data[at - 1] {
                (early, at) = (early - 1, at - 1);
                found.length += 1;
            }
            sequence(out, &data[anchor..at], found.length, found.distance);
            at += found.length;
            anchor = at;
        }
        anchor
    }

    /// The same, from a comparison of all ways through the block.
    fn compare(
        &mut self,
        data: &[u8],
        start: usize,
        last: usize,
        base: u32,
        out: &mut Vec<u8>,
        ways: &mut Vec<Way>,
    ) -> usize {
        let more = |count: usize| match count.checked_sub(15) {
            Some(rest) => 1 + rest as u32 / 255,
            None => 0,
        };
        let count = data.len() - start;
        ways.clear();
        ways.resize(
            count + 1,
            Way {
                size: u32::MAX,
                literals: 0,
                length: 1,
                distance: 0,
            },
        );
        ways[0].size = 0;
        // Before this place, only a long match goes on.
        let mut skip = 0;
        let mut found = Match::default();
        for i in 0..count {
            let way = ways[i];
            if way.size == u32::MAX {
                continue;
            }
            let literals = way.literals as usize + 1;
            let size = way.size + 1 + more(literals) - more(literals - 1);
            if size < ways[i + 1].size {
                ways[i + 1] = Way {
                    size,
                    literals: literals as u32,
                    length: 1,
                    distance: 0,
                };
            }
            if start + i > last || i < skip {
                continue;
            }
            // What is left of the match one place before is known.
            found.length = found.length.saturating_sub(1);
            let other = self.find(data, start + i, base, found.length.max(LEAST - 1));
            if other.length != 0 {
                found = other;
            }
            if found.length < LEAST {
                continue;
            }
            let most = found.length;
            let shortest = if found.length >= self.enough {
                let length = std::mem::take(&mut found.length);
                skip = i + length;
                length
            } else {
                LEAST
            };
            for length in shortest..=most {
                let size = way.size + 3 + more(length - LEAST);
                let end = &mut ways[i + length];
                if size <= end.size {
                    *end = Way {
                        size,
                        literals: 0,
                        length: length as u32,
                        distance: found.distance as u32,
                    };
                }
            }
        }
        // Turn the way around: each place gets what starts there.
        let mut at = count;
        let mut step = (1, 0);
        while at > 0 {
            let way = ways[at];
            (ways[at].length, ways[at].distance) = step;
            step = (way.length, way.distance);
            at -= way.length as usize;
        }
        (ways[0].length, ways[0].distance) = step;
        let (mut anchor, mut at) = (0, 0);
        while at < count {
            let (length, distance) = (ways[at].length as usize, ways[at].distance as usize);
            if distance != 0 {
                sequence(out, &data[start + anchor..start + at], length, distance);
                anchor = at + length;
            }
            at += length;
        }
        start + anchor
    }
}
