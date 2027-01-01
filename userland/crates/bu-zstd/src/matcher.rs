//! Find repeats in a sliding window, and describe them as RFC 8878 sequences.
//!
//! The strategies differ in how much they look at. The fastest file each
//! position under a hash of its first bytes, in one table or two, and take the
//! first match. The next three keep the last positions for each hash in a row,
//! with a byte of the hash that tells most of the wrong ones apart, and look
//! one or two bytes ahead for a better match before they settle. The others
//! are in `optimal`.
//!
//! The tables hold positions that go on counting when the text moves, so an
//! entry of an earlier piece of text is merely too old.
use crate::{
    optimal::Optimal,
    params::{Long, Params},
    BLOCK,
};
use bu_sys::Slots;

/// Literal bytes to copy, then a match. The offset is the value that section
/// 3.1.1.5 defines: 1 to 3 name a recent offset.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sequence {
    pub run: u32,
    pub offset: u32,
    pub len: u32,
}

/// The sequences of a block, and all of its literals. It is cleared before each block.
#[derive(Clone, Default)]
pub struct Sequences {
    pub list: Vec<Sequence>,
    /// Copies may write past the end of the literals.
    bytes: Vec<u8>,
    count: usize,
}
const CHUNK: usize = 16;
impl Sequences {
    pub fn literals(&self) -> &[u8] {
        &self.bytes[..self.count]
    }
    pub fn clear(&mut self) {
        self.list.clear();
        self.bytes.resize(BLOCK + CHUNK, 0);
        self.count = 0;
    }
    #[inline(always)]
    fn copy(&mut self, run: &[u8], after: &[u8]) {
        // `after` starts like `run`, and has a chunk more.
        let bytes: [u8; CHUNK] = *after.first_chunk().unwrap();
        *self.bytes[self.count..].first_chunk_mut().unwrap() = bytes;
        if run.len() > CHUNK {
            self.bytes[self.count..][..run.len()].copy_from_slice(run);
        }
        self.count += run.len();
    }
    /// Add the literals from `anchor` to `at`, and the match there.
    #[inline(always)]
    pub fn push(&mut self, data: &[u8], anchor: usize, at: usize, offset: u32, len: usize) {
        self.copy(&data[anchor..at], &data[anchor..]);
        self.list.push(Sequence {
            run: (at - anchor) as u32,
            offset,
            len: len as u32,
        });
    }
}

/// A block, with the text around it.
#[derive(Clone, Copy)]
pub struct Part<'a> {
    /// History, the block, and at least `PAD` bytes more.
    pub data: &'a [u8],
    /// The number of the position at the start of `data`, at least 1.
    pub base: u32,
    /// Nothing before this index may be used.
    pub low: usize,
    pub start: usize,
    pub end: usize,
    /// The largest offset.
    pub reach: usize,
}
/// How far past the end of a block a search may read.
pub const PAD: usize = 32;

impl Part<'_> {
    #[inline(always)]
    pub fn position(&self, at: usize) -> u32 {
        self.base.wrapping_add(at as u32)
    }
    /// The end of the block less `n` bytes, with `PAD` bytes after it. As this
    /// is checked, the compiler knows that reads before it are in range.
    #[inline(always)]
    fn last(&self, n: usize) -> usize {
        let last = self.end.saturating_sub(n);
        let size = self.data.len();
        assert!(size >= PAD && last <= size - PAD);
        last
    }
    /// The oldest position that the byte at `at` can repeat.
    #[inline(always)]
    pub fn oldest(&self, at: usize) -> u32 {
        self.position(self.low.max(at.saturating_sub(self.reach)))
    }
    /// The index of a position that is not older than the oldest.
    #[inline(always)]
    pub fn index(&self, position: u32) -> usize {
        position.wrapping_sub(self.base) as usize
    }
    /// Whether the byte at `at` can repeat the one at `old`.
    #[inline(always)]
    fn has(&self, at: usize, old: usize) -> bool {
        old >= self.low && at.wrapping_sub(old).wrapping_sub(1) < self.reach
    }
    /// Whether an offset leads into the text.
    #[inline(always)]
    pub fn reaches(&self, at: usize, dist: u32) -> bool {
        (dist as usize).wrapping_sub(1) < self.reach.min(at - self.low)
    }
}

#[inline(always)]
pub fn word(data: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(*data[at..].first_chunk().unwrap())
}
/// The four bytes at an index that can be any number, when it is before `last`.
#[inline(always)]
fn peek(data: &[u8], at: usize, last: usize) -> Option<u32> {
    (at < last).then(|| half(data, at))
}
#[inline(always)]
pub fn half(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(*data[at..].first_chunk().unwrap())
}

/// The length of the match between two positions, up to `end`.
#[inline(always)]
pub fn common(data: &[u8], old: usize, at: usize, end: usize) -> usize {
    // Whether a match has 8 bytes is hard to foresee, and 16 are rare.
    let first = word(data, old) ^ word(data, at);
    let second = word(data, old + 8) ^ word(data, at + 8);
    if first | second != 0 {
        let more = 64 + second.trailing_zeros();
        let bits = if first != 0 {
            first.trailing_zeros()
        } else {
            more
        };
        return ((bits / 8) as usize).min(end - at);
    }
    common_long(data, old, at, end)
}
fn common_long(data: &[u8], old: usize, at: usize, end: usize) -> usize {
    let data = &data[..end];
    let (a, b) = (&data[old..][..end - at], &data[at..]);
    let mut n = 0;
    while let (Some(x), Some(y)) = (a.get(n..n + 8), b.get(n..n + 8)) {
        let x = u64::from_le_bytes(x.try_into().unwrap());
        let y = u64::from_le_bytes(y.try_into().unwrap());
        if x != y {
            return n + ((x ^ y).trailing_zeros() / 8) as usize;
        }
        n += 8;
    }
    while n < b.len() && a[n] == b[n] {
        n += 1;
    }
    n.min(b.len())
}

/// How many bytes before two positions are equal, up to `most`.
#[inline(always)]
pub fn before(data: &[u8], old: usize, at: usize, most: usize) -> usize {
    if let (Some(a), Some(b)) = (old.checked_sub(8), at.checked_sub(8)) {
        let n = ((word(data, a) ^ word(data, b)).leading_zeros() / 8) as usize;
        if n < 8 || most <= 8 {
            return n.min(most);
        }
    }
    let (a, b) = (&data[old - most..old], &data[at - most..at]);
    a.iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(a, b)| a == b)
        .count()
}

/// A recent offset that is not known, and leads nowhere.
pub const UNKNOWN: u32 = u32::MAX;

pub const MIX: u64 = 0x9e37_79b9_7f4a_7c15;
/// A hash of the first `width` bytes of a word. The highest bits are the best.
#[inline(always)]
fn mix(word: u64, width: u32) -> u64 {
    word.wrapping_shl(64 - 8 * width).wrapping_mul(MIX)
}
/// The highest `log` bits of it.
#[inline(always)]
pub fn hash(word: u64, width: u32, log: u32) -> usize {
    mix(word, width).wrapping_shr(64 - log) as usize
}

/// The offset value that names `dist` after `run` literals, and the change it
/// makes to the recent offsets: section 3.1.1.5.
#[inline(always)]
pub fn name(recent: &mut [u32; 3], dist: u32, run: usize) -> u32 {
    let [one, two, three] = *recent;
    if run != 0 && dist == one {
        return 1;
    }
    let shift = u32::from(run == 0);
    if dist == two {
        *recent = [two, one, three];
        return 2 - shift;
    }
    *recent = [dist, one, two];
    if dist == three {
        3 - shift
    } else if run == 0 && one > 1 && one - 1 == dist {
        3
    } else {
        dist + 3
    }
}

/// How much faster a search goes through text without repeats: one byte more
/// for each 2^n bytes since the last match.
const HURRY: u32 = 6;

/// The recent offsets, the text, where the last match in it ended, and what the search has found.
type Rest<'a> = (&'a mut [u32; 3], Part<'a>, usize, &'a mut Sequences);

/// The last position of each hash.
///
/// Most of these positions have other text by the time that they are found, and to read it there
/// takes longest, since it is in no near cache. So the low byte of an entry is a mark that depends
/// on the text, and one that differs settles it. The same matches are found as without marks,
/// which is how it is once a position needs more bits than are left.
#[derive(Clone)]
struct Places {
    list: Vec<u32>,
    marked: bool,
}
impl Places {
    fn new(log: u32) -> Self {
        Self {
            list: vec![0; 1 << log],
            marked: true,
        }
    }
    /// Take `by` from all positions, as `Matcher::renumber` says.
    fn renumber(&mut self, by: u32) {
        let marked = self.marked;
        self.list.iter_mut().for_each(|e| {
            *e = if marked {
                (*e >> MARK).saturating_sub(by) << MARK | *e & 0xff
            } else {
                e.saturating_sub(by)
            }
        });
    }
    /// Have room for positions up to this one.
    fn reach(&mut self, last: u32) {
        if self.marked && last > MOST_MARKED {
            self.marked = false;
            self.list.iter_mut().for_each(|e| *e >>= MARK);
        }
    }
}
/// The bits of a mark, and the last position that leaves room for one.
const MARK: u32 = 8;
const MOST_MARKED: u32 = u32::MAX >> MARK;

/// An entry with (`M`) or without a mark.
#[inline(always)]
fn entry<const M: bool>(position: u32, mark: u32) -> u32 {
    if M {
        position << MARK | mark
    } else {
        position
    }
}
/// The same where a flag says it.
#[inline(always)]
fn either(marked: bool, position: u32, mark: u32) -> u32 {
    if marked {
        entry::<true>(position, mark)
    } else {
        position
    }
}
/// Whether the text at the position of an entry can be what has this mark.
#[inline(always)]
fn fits<const M: bool>(entry: u32, mark: u32) -> bool {
    !M || entry as u8 == mark as u8
}
/// The position of an entry.
#[inline(always)]
fn place<const M: bool>(entry: u32) -> u32 {
    if M {
        entry >> MARK
    } else {
        entry
    }
}
/// A mark that depends on the first four bytes, all that some matches have.
#[inline(always)]
fn mark(word: u64) -> u32 {
    (word as u32).wrapping_mul(0x9e37_79b1) >> 24
}

/// Each of these searches is a function of its own, so that it has all registers.
#[inline(never)]
fn fast_alone<const W: u32, const M: bool>(args: ((Slots, usize), Rest)) -> usize {
    bu_sys::newer_of(args, |(a, b)| fast::<W, M>(a, b))
}
#[inline(never)]
fn double_alone<const W: u32, const M: bool>(args: ((Slots, Slots), Rest)) -> usize {
    bu_sys::newer_of(args, |(a, b)| double::<W, M>(a, b))
}

/// One table, and the first match.
#[inline(always)]
fn fast<const W: u32, const M: bool>(
    (mut table, step): (Slots, usize),
    (recent, part, mut anchor, out): Rest,
) -> usize {
    let Part { data, end, .. } = part;
    let last = part.last(8);
    let mut at = part.start + usize::from(part.start == part.low);
    let hash = |v: u64| mix(v, W);
    while at < last {
        let v = word(data, at);
        let old = table.swap(hash(v), entry::<M>(part.position(at), mark(v)));
        let dist = recent[0];
        let mut len;
        let offset;
        // The bytes tell first, and then whether they may be used.
        let again = peek(data, (at + 2).wrapping_sub(dist as usize), last);
        if again == Some((v >> 16) as u32) && part.reaches(at + 2, dist) {
            at += 2;
            len = common(data, at - dist as usize, at, end);
            offset = 1;
            // The byte before can be a part of it too.
            let back = usize::from(data[at - 1] == data[at - 1 - dist as usize]);
            let back = back.min(at - dist as usize - part.low);
            at -= back;
            len += back;
        } else {
            let found = |old: u32, at: usize, v: u64| {
                let from = part.index(place::<M>(old));
                let found = fits::<M>(old, mark(v))
                    && peek(data, from, last) == Some(v as u32)
                    && part.has(at, from);
                found.then_some(from)
            };
            let mut from = found(old, at, v);
            if from.is_none() {
                // The next place is worth as much.
                let v = word(data, at + 1);
                let old = table.swap(hash(v), entry::<M>(part.position(at + 1), mark(v)));
                from = found(old, at + 1, v);
                at += 1;
            }
            let Some(from) = from else {
                at = at
                    .wrapping_add(step)
                    .wrapping_add((at - 1).wrapping_sub(anchor) >> HURRY);
                continue;
            };
            let back = before(data, from, at, (at - anchor).min(from - part.low));
            len = common(data, from, at, end) + back;
            offset = name(recent, (at - from) as u32, at - back - anchor);
            at -= back;
        }
        out.push(data, anchor, at, offset, len);
        let from = at + 2;
        at += len;
        anchor = at;
        if at >= last {
            break;
        }
        for at in [from, at - 2] {
            let v = word(data, at);
            table.put(hash(v), entry::<M>(part.position(at), mark(v)));
        }
        // The offset before the last one often comes back at once.
        while at < last {
            let dist = recent[1];
            let v = word(data, at);
            if !part.reaches(at, dist) || half(data, at - dist as usize) != v as u32 {
                break;
            }
            let len = common(data, at - dist as usize, at, end);
            table.put(hash(v), entry::<M>(part.position(at), mark(v)));
            recent.swap(0, 1);
            out.push(data, at, at, 1, len);
            at += len;
            anchor = at;
        }
    }
    anchor
}

/// Two tables, of long and of short matches.
#[inline(always)]
fn double<const W: u32, const M: bool>(
    (mut longs, mut shorts): (Slots, Slots),
    (recent, part, mut anchor, out): Rest,
) -> usize {
    let Part { data, end, .. } = part;
    let last = part.last(9);
    let mut at = part.start + usize::from(part.start == part.low);
    let long = |v: u64| mix(v, 8);
    let short = |v: u64| mix(v, W);
    while at < last {
        let v = word(data, at);
        let position = part.position(at);
        let hash = long(v);
        let marks = (longs.mark(hash), mark(v));
        let far = longs.swap(hash, entry::<M>(position, marks.0));
        let near = shorts.swap(short(v), entry::<M>(position, marks.1));
        let dist = recent[0];
        let mut len;
        let offset;
        let again = peek(data, (at + 1).wrapping_sub(dist as usize), last);
        if again == Some((v >> 8) as u32) && part.reaches(at + 1, dist) {
            at += 1;
            len = common(data, at - dist as usize, at, end);
            offset = 1;
        } else {
            let mut from;
            let is_far = || {
                let far = part.index(place::<M>(far));
                far < last && word(data, far) == v && part.has(at, far)
            };
            let is_near = || {
                let near = part.index(place::<M>(near));
                peek(data, near, last) == Some(v as u32) && part.has(at, near)
            };
            if fits::<M>(far, marks.0) && is_far() {
                from = part.index(place::<M>(far));
                len = common(data, from, at, end);
            } else if fits::<M>(near, marks.1) && is_near() {
                from = part.index(place::<M>(near));
                len = common(data, from, at, end);
                // A long match one byte later is worth a literal. Four bytes are enough here, so
                // the mark, which is that of eight, says nothing.
                let v = word(data, at + 1);
                let hash = long(v);
                let far = longs.swap(hash, entry::<M>(position.wrapping_add(1), longs.mark(hash)));
                let far = part.index(place::<M>(far));
                if peek(data, far, last) == Some(v as u32) && part.has(at + 1, far) {
                    let n = common(data, far, at + 1, end);
                    if n > len {
                        at += 1;
                        from = far;
                        len = n;
                    }
                }
            } else {
                at = at
                    .wrapping_add(1)
                    .wrapping_add(at.wrapping_sub(anchor) >> HURRY);
                continue;
            }
            let back = before(data, from, at, (at - anchor).min(from - part.low));
            len += back;
            offset = name(recent, (at - from) as u32, at - back - anchor);
            at -= back;
        }
        out.push(data, anchor, at, offset, len);
        let from = at + 2;
        at += len;
        anchor = at;
        if at >= last {
            break;
        }
        let v = word(data, from);
        longs.put(
            long(v),
            entry::<M>(part.position(from), longs.mark(long(v))),
        );
        shorts.put(short(v), entry::<M>(part.position(from), mark(v)));
        let v = word(data, at - 2);
        longs.put(
            long(v),
            entry::<M>(part.position(at - 2), longs.mark(long(v))),
        );
        let v = word(data, at - 1);
        shorts.put(short(v), entry::<M>(part.position(at - 1), mark(v)));
        while at < last {
            let dist = recent[1];
            let v = word(data, at);
            if !part.reaches(at, dist) || half(data, at - dist as usize) != v as u32 {
                break;
            }
            let len = common(data, at - dist as usize, at, end);
            longs.put(long(v), entry::<M>(part.position(at), longs.mark(long(v))));
            shorts.put(short(v), entry::<M>(part.position(at), mark(v)));
            recent.swap(0, 1);
            out.push(data, at, at, 1, len);
            at += len;
            anchor = at;
        }
    }
    anchor
}

#[derive(Clone, Copy)]
pub struct Found {
    pub len: usize,
    pub dist: u32,
    /// An estimate of the bits saved over sending literals.
    pub gain: i32,
}
/// No match that is only this long gains more than `gain`. It has 3 bytes at
/// least.
#[inline(always)]
fn least(gain: i32) -> usize {
    (gain.wrapping_add(10) / 6).max(3) as usize
}
#[inline(always)]
pub fn gain(len: usize, dist: u32) -> i32 {
    // The repeat of an offset costs next to nothing.
    let cost = if dist == 0 { 1 } else { (dist + 3).ilog2() };
    6 * len as i32 - cost as i32 - 8
}

/// Have a table of at least this size, which can forget what it holds. New
/// memory is zero without being written.
pub fn grow<T: Clone + Default>(table: &mut Vec<T>, size: usize) {
    if table.len() < size {
        *table = vec![T::default(); size];
    }
}

/// The last positions of each hash, in rows.
#[derive(Clone)]
struct Rows {
    /// Six bits more of each hash, and above them two of the byte after the
    /// hashed ones.
    tags: Vec<u8>,
    places: Vec<u32>,
    /// Where the newest position of each row is.
    heads: Vec<u8>,
    /// The places in a row, as a log.
    row: u32,
    /// Bits of the row's number.
    log: u32,
    width: u32,
    /// The most positions that a search looks at.
    tries: u32,
    /// Everything before this position is in the rows.
    next: u32,
}
/// The bytes that a processor reads at once. A row that starts with them takes the fewest reads.
const LINE: usize = 64;
/// The part of a table that starts at such a place. It is as long in each table of a length.
fn aligned<T>(table: &mut [T]) -> &mut [T] {
    let spare = LINE / size_of::<T>();
    let skip = table.as_ptr().align_offset(LINE).min(spare);
    let len = table.len() - spare;
    &mut table[skip..][..len]
}
impl Rows {
    fn new(p: &Params, row: u32) -> Self {
        let mut rows = Self {
            tags: Vec::new(),
            places: Vec::new(),
            heads: Vec::new(),
            row,
            log: 0,
            width: 0,
            tries: 0,
            next: 0,
        };
        rows.retune(p, row);
        rows
    }
    fn retune(&mut self, p: &Params, row: u32) {
        self.row = row;
        self.log = p.hash.max(row + 1) - row;
        self.width = p.min_match.clamp(4, 6);
        self.tries = match p.strategy {
            6 => 64,
            _ => 1 << p.search.min(6),
        };
        let size = 1 << (self.log + row);
        grow(&mut self.tags, size + LINE);
        grow(&mut self.places, size + LINE / 4);
        grow(&mut self.heads, 1 << self.log);
    }
    fn open<const ROW: usize>(&mut self) -> RowsOf<'_, ROW> {
        let rows = 1 << self.log;
        RowsOf {
            tags: &mut aligned(&mut self.tags).as_chunks_mut().0[..rows],
            places: &mut aligned(&mut self.places).as_chunks_mut().0[..rows],
            heads: &mut self.heads[..rows],
            width: self.width,
            shift: 64 - self.log - 8,
            next: self.next,
            soon: 0,
            tries: self.tries,
            hashes: [0; SOON],
            seen: 0,
        }
    }
    /// Add all positions before a block.
    fn learn(&mut self, part: &Part) {
        self.next = match self.row {
            4 => self.open::<16>().learn(part),
            5 => self.open::<32>().learn(part),
            _ => self.open::<64>().learn(part),
        };
    }
}

/// The rows, with what a search through a block keeps at hand.
struct RowsOf<'a, const ROW: usize> {
    tags: &'a mut [[u8; ROW]],
    places: &'a mut [[u32; ROW]],
    heads: &'a mut [u8],
    width: u32,
    shift: u32,
    next: u32,
    /// The hashes of this position and those after it. Each is made, and its
    /// row fetched, long before the row is needed, as most rows are not in a
    /// cache of the processor.
    soon: u32,
    /// The most positions that a search looks at.
    tries: u32,
    hashes: [u32; SOON],
    /// What was read to fetch it, so that the compiler keeps the reads.
    seen: u32,
}
const SOON: usize = 8;
/// The bits of a tag that are from the hash.
const SAME: u8 = 0x3f;
impl<const ROW: usize> RowsOf<'_, ROW> {
    /// The number of a row, and a tag.
    #[inline(always)]
    fn hash(&self, word: u64) -> u32 {
        let some = word.wrapping_shl(64 - 8 * self.width);
        let hash = some.wrapping_mul(MIX).wrapping_shr(self.shift) as u32;
        let next = word.wrapping_shr(8 * self.width - 6) as u32;
        hash & !0xc0 | next & 0xc0
    }
    /// Hash a word, and fetch its row.
    #[inline(always)]
    fn see(&mut self, word: u64) -> u32 {
        let hash = self.hash(word);
        let row = (hash >> 8) as usize;
        // The newest place is the first that a search reads. Sixteen are in one line.
        let head = match ROW {
            16 => 0,
            _ => usize::from(self.heads[row]) & (ROW - 1),
        };
        #[cfg(target_arch = "x86_64")]
        {
            bu_sys::fetch(self.tags, row);
            bu_sys::fetch(self.places.as_flattened(), row * ROW + head);
        }
        // ARM64 has such an instruction too, but a read is better for the largest tables.
        #[cfg(not(target_arch = "x86_64"))]
        {
            self.seen ^= u32::from(self.tags[row][0]) ^ self.places[row][head];
        }
        hash
    }
    /// Add some positions, up to the end of the block less 7.
    #[inline(always)]
    fn put(&mut self, part: &Part, from: usize, to: usize) {
        let data = part.data;
        if self.soon != part.position(from) {
            for at in from..from + SOON {
                self.hashes[at % SOON] = self.see(word(data, at));
            }
        }
        let words = data[from + SOON..].windows(8).take(to - from);
        for (i, eight) in words.enumerate() {
            let at = from.wrapping_add(i);
            let hash = self.see(u64::from_le_bytes(eight.try_into().unwrap()));
            let hash = std::mem::replace(&mut self.hashes[at % SOON], hash);
            let row = (hash >> 8) as usize;
            let head = self.heads[row].wrapping_sub(1) & (ROW - 1) as u8;
            self.heads[row] = head;
            self.tags[row][usize::from(head)] = hash as u8;
            self.places[row][usize::from(head)] = part.position(at);
        }
        self.soon = part.position(to);
    }
    /// Add the positions up to `at`.
    #[inline(always)]
    fn fill(&mut self, part: &Part, at: usize) {
        let mut i = part.index(self.next.max(part.position(part.low)));
        let at = at.min(part.end.saturating_sub(7));
        if i >= at {
            return;
        }
        // The middle of a long match is known already.
        if at - i > 384 {
            self.put(part, i, i + 96);
            i = at - 32;
        }
        self.put(part, i, at);
        self.next = part.position(at);
    }
    /// Add all positions before a block, and return where they end.
    fn learn(mut self, part: &Part) -> u32 {
        let from = part.index(self.next.max(part.position(part.low)));
        let to = part.start.saturating_sub(8).max(from);
        if from < to {
            self.put(part, from, to);
        }
        std::hint::black_box(self.seen);
        part.position(to)
    }
    /// A bit for each place in a row whose tag has these bits, the newest lowest.
    #[inline(always)]
    fn same(&self, row: usize, tag: u8, bits: u8) -> u64 {
        let mask = bu_sys::alike(&self.tags[row], tag, bits);
        let head = u32::from(self.heads[row]);
        match ROW {
            16 => u64::from((mask as u16).rotate_right(head)),
            32 => u64::from((mask as u32).rotate_right(head)),
            _ => mask.rotate_right(head),
        }
    }
}

/// A search for the best match at a position.
pub trait Find {
    /// Replace `best` if there is one that gains more.
    fn find(&mut self, part: &Part, at: usize, best: &mut Found);
    /// The search goes on at `to`, and what lies between looks like noise.
    fn leave(&mut self, part: &Part, at: usize, to: usize);
}
/// The place of the lowest one in a word that has any.
///
/// Intel's processors up to Broadwell make `tzcnt` wait for the old value of the register that it
/// writes. In the loop over a row that is what the candidate before was read from, so each
/// candidate would wait until the one before has come from memory. A multiplication does not:
/// the top bits of the product are different for each power of two. ARM64 has no such wait.
#[inline(always)]
fn lowest(mask: u64) -> usize {
    if !cfg!(target_arch = "x86_64") {
        return mask.trailing_zeros() as usize;
    }
    const SPREAD: u64 = 0x03f7_9d71_b4cb_0a89;
    const PLACES: [u8; 64] = {
        let mut places = [0; 64];
        let mut place = 0u8;
        while place < 64 {
            places[((1u64 << place).wrapping_mul(SPREAD) >> 58) as usize] = place;
            place += 1;
        }
        places
    };
    PLACES[((mask & mask.wrapping_neg()).wrapping_mul(SPREAD) >> 58) as usize].into()
}
impl<const ROW: usize> Find for RowsOf<'_, ROW> {
    #[inline(always)]
    fn find(&mut self, part: &Part, at: usize, best: &mut Found) {
        self.fill(part, at);
        let Part { data, end, .. } = *part;
        let last = data.len() - PAD;
        if end > last || at >= end {
            return;
        }
        let hash = if self.soon == part.position(at) {
            self.hashes[at % SOON]
        } else {
            self.hash(word(data, at))
        };
        let (row, tag) = ((hash >> 8) as usize, hash as u8);
        let places = &self.places[row];
        let head = usize::from(self.heads[row]);
        let oldest = part.oldest(at);
        let mut longest = least(best.gain);
        // A longer match must agree in the bytes that end past the last.
        let mut wanted = half(data, at.wrapping_add(longest).wrapping_sub(3));
        // Where the next byte differs there is only a short match, which is of use where there is no
        // other.
        let mut all = best.gain == 0;
        let mut mask = self.same(row, tag, if all { SAME } else { 0xff });
        let mut tries = self.tries;
        while mask != 0 && tries != 0 {
            tries -= 1;
            let old = places[(lowest(mask) + head) & (ROW - 1)];
            mask &= mask - 1;
            if old < oldest {
                break;
            }
            let from = part.index(old);
            let tail = from.wrapping_add(longest).wrapping_sub(3);
            if tail >= end || half(data, tail) != wanted || from >= end {
                continue;
            }
            let len = common(data, from, at, end);
            if len > longest {
                longest = len;
                let dist = at.wrapping_sub(from) as u32;
                let gain = gain(len, dist);
                if gain > best.gain {
                    *best = Found { len, dist, gain };
                }
                let tail = at.wrapping_add(len).wrapping_sub(3);
                if tail >= end - 3 {
                    break;
                }
                wanted = half(data, tail);
                if all && len > self.width as usize {
                    all = false;
                    mask &= self.same(row, tag, 0xff);
                }
            }
        }
    }
    fn leave(&mut self, part: &Part, at: usize, to: usize) {
        self.fill(part, at + 1);
        self.next = self.next.max(part.position(to));
    }
}

/// The other table for greedy, lazy, and lazy2: each position leads to the one
/// before with the same hash.
#[derive(Clone)]
struct Chains {
    heads: Vec<u32>,
    links: Vec<u32>,
    /// How many bytes the hashes cover.
    width: u32,
    /// How many positions a search looks at.
    depth: u32,
    next: u32,
}
impl Chains {
    fn new(p: &Params) -> Self {
        Self {
            heads: vec![0; 1 << p.hash],
            links: vec![0; 1 << p.chain],
            width: p.min_match.clamp(4, 6),
            depth: 1 << p.search,
            next: 0,
        }
    }
    /// The slot of the word at `at`.
    #[inline(always)]
    fn slot(&self, data: &[u8], at: usize) -> usize {
        hash(word(data, at), self.width, self.heads.len().ilog2())
    }
    /// Add the positions up to `at`.
    #[inline(always)]
    fn fill(&mut self, part: &Part, at: usize) {
        let from = part.index(self.next.max(part.position(part.low)));
        for i in from..at {
            let (position, slot) = (part.position(i), self.slot(part.data, i));
            let old = std::mem::replace(&mut self.heads[slot], position);
            let mask = self.links.len() - 1;
            self.links[position as usize & mask] = old;
        }
        self.next = self.next.max(part.position(at));
    }
}
impl Find for Chains {
    #[inline(always)]
    fn find(&mut self, part: &Part, at: usize, best: &mut Found) {
        self.fill(part, at);
        let Part { data, end, .. } = *part;
        let position = part.position(at);
        // A link holds only for as many positions as there are links.
        let kept = position.saturating_sub(self.links.len() as u32);
        let oldest = part.oldest(at);
        let mut old = self.heads[self.slot(data, at)];
        let mut longest = least(best.gain);
        for _ in 0..self.depth {
            if old < oldest || old >= position {
                break;
            }
            let from = part.index(old);
            if half(data, from + longest - 3) == half(data, at + longest - 3) {
                let len = common(data, from, at, end);
                if len > longest {
                    longest = len;
                    let dist = (at - from) as u32;
                    let gain = gain(len, dist);
                    if gain > best.gain {
                        *best = Found { len, dist, gain };
                    }
                    if at + len == end {
                        break;
                    }
                }
            }
            if old <= kept {
                break;
            }
            old = self.links[old as usize & (self.links.len() - 1)];
        }
    }
    fn leave(&mut self, part: &Part, at: usize, to: usize) {
        self.fill(part, at + 1);
        self.next = self.next.max(part.position(to));
    }
}

/// The best match at a position that gains more than `least`, among the recent offsets first.
#[inline(always)]
fn best<F: Find>(
    finder: &mut F,
    recent: &[u32; 3],
    part: &Part,
    at: usize,
    run: usize,
    least: i32,
) -> Found {
    let Part { data, end, .. } = *part;
    let mut best = Found {
        len: 0,
        dist: 0,
        gain: least,
    };
    let known = if run == 0 { recent[1] } else { recent[0] };
    if part.reaches(at, known) && half(data, at - known as usize) == half(data, at) {
        let len = common(data, at - known as usize, at, end);
        let gain = gain(len, 0);
        if gain > best.gain {
            best = Found {
                len,
                dist: known,
                gain,
            };
        }
    }
    finder.find(part, at, &mut best);
    best
}

/// Look `depth` bytes ahead for a better match.
#[inline(always)]
pub fn lazy<F: Find>(
    finder: &mut F,
    depth: usize,
    recent: &mut [u32; 3],
    part: Part,
    mut anchor: usize,
    out: &mut Sequences,
) -> usize {
    let Part { data, end, .. } = part;
    let last = part.last(8);
    let mut at = part.start + usize::from(part.start == part.low);
    while at < last {
        let mut best = self::best(finder, recent, &part, at, at - anchor, 0);
        if best.len == 0 {
            let step = 1 + ((at - anchor) >> 7);
            if step > 4 {
                finder.leave(&part, at, at + step);
            }
            at += step;
            continue;
        }
        if depth == 0 && part.reaches(at + 1, recent[0]) {
            // The same distance as last time costs little, one place later too.
            let old = at + 1 - recent[0] as usize;
            if half(data, old) == half(data, at + 1) {
                let len = common(data, old, at + 1, end);
                let gain = gain(len, 0);
                if gain > best.gain + 4 {
                    (at, best) = (
                        at + 1,
                        Found {
                            len,
                            dist: recent[0],
                            gain,
                        },
                    );
                }
            }
        }
        let mut ahead = 1;
        while ahead <= depth && at + ahead < last {
            let least = best.gain + 6 * ahead as i32;
            let next = self::best(
                finder,
                recent,
                &part,
                at + ahead,
                at + ahead - anchor,
                least,
            );
            if next.len != 0 {
                at += ahead;
                best = next;
                ahead = 1;
            } else {
                ahead += 1;
            }
        }
        let from = at - best.dist as usize;
        let back = before(data, from, at, (at - anchor).min(from - part.low));
        at -= back;
        best.len += back;
        let offset = name(recent, best.dist, at - anchor);
        out.push(data, anchor, at, offset, best.len);
        at += best.len;
        anchor = at;
        while at < last {
            let dist = recent[1];
            if !part.reaches(at, dist) || half(data, at - dist as usize) != half(data, at) {
                break;
            }
            let len = common(data, at - dist as usize, at, end);
            recent.swap(0, 1);
            out.push(data, at, at, 1, len);
            at += len;
            anchor = at;
        }
    }
    anchor
}

/// Repeats that are too far away for the other tables: long strings, of which
/// one in 2^`rate` is filed.
#[derive(Clone)]
struct Distant {
    p: Long,
    /// A position, and more bits of the hash.
    table: Vec<[u32; 2]>,
    hash: u64,
    /// The positions read into the hash end here, and it began at `first`.
    next: u32,
    first: u32,
    /// Where each match starts, its length, and its distance.
    found: Vec<(usize, usize, u32)>,
}
/// Random numbers for each byte.
const GEAR: [u64; 256] = {
    let mut out = [0; 256];
    let mut n = MIX;
    let mut i = 0;
    while i < 256 {
        n = n.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(MIX);
        out[i] = n ^ (n >> 32);
        i += 1;
    }
    out
};
impl Distant {
    fn new(p: Long) -> Self {
        Self {
            p,
            table: vec![[0; 2]; 1 << p.hash],
            hash: 0,
            next: 0,
            first: 0,
            found: Vec::new(),
        }
    }
    /// Read up to the end of the block, and note the matches in it.
    fn feed(&mut self, part: &Part) {
        self.found.clear();
        let data = &part.data[..part.end];
        let width = self.p.min_match as usize;
        let oldest = part.position(part.low);
        if self.next < oldest {
            self.hash = 0;
            self.next = oldest;
            self.first = oldest;
        }
        // Each bit depends on as many of the last bytes as its number. The
        // upper of those that the last `width` bytes decide choose a string.
        let top = width.min(64) as u32;
        let mask = ((1u64 << self.p.rate) - 1) << (top - 1).saturating_sub(self.p.rate);
        let slots = 1usize << self.p.bucket;
        let mut done = part.start;
        let mut place = part.index(self.next);
        loop {
            // It stays in a register for the time of the search.
            let mut hash = self.hash;
            let chosen = data[place..].iter().position(|&byte| {
                hash = (hash << 1).wrapping_add(GEAR[usize::from(byte)]);
                hash & mask == 0
            });
            self.hash = hash;
            let Some(passed) = chosen else {
                break;
            };
            place += passed + 1;
            let Some(at) = place.checked_sub(width) else {
                continue;
            };
            if part.position(at) < self.first {
                continue;
            }
            let text = &data[at..place];
            let key = text.chunks(8).fold(0u64, |key, some| {
                let mut bytes = [0; 8];
                bytes[..some.len()].copy_from_slice(some);
                let key = (key ^ u64::from_le_bytes(bytes)).wrapping_mul(MIX);
                key ^ (key >> 29)
            });
            let key = key.wrapping_mul(MIX);
            let row = (key >> (64 - self.p.hash)) as usize & !(slots - 1);
            let tag = key as u32;
            let row = &mut self.table[row..row + slots];
            let mut skip = false;
            if at >= done {
                let mut best = (0, 0, 0);
                for &[old, more] in row.iter() {
                    if more != tag || old < part.oldest(at) || old >= part.position(at) {
                        continue;
                    }
                    let from = part.index(old);
                    let len = common(part.data, from, at, part.end);
                    let back = data[done.max(at - from.min(at))..at].iter().rev();
                    let back = back
                        .zip(data[part.low..from].iter().rev())
                        .take_while(|(a, b)| a == b)
                        .count();
                    if len >= width && len + back > best.1 {
                        best = (at - back, len + back, (at - from) as u32);
                    }
                }
                if best.1 != 0 {
                    done = best.0 + best.1;
                    self.found.push(best);
                    // The old copy of a repeat serves the next one too, if it stays in
                    // the window for long enough.
                    skip = (best.2 as usize) < part.reach / 2;
                }
            }
            row.copy_within(..slots - 1, 1);
            row[0] = [part.position(at), tag];
            if skip && done - width > place {
                place = done - width;
                self.hash = 0;
                self.first = part.position(place);
            }
        }
        self.next = part.position(part.end);
    }
}

#[derive(Clone)]
enum Search {
    Fast(Places),
    Double(Places, Places),
    Rows(Rows),
    Chains(Chains),
    Optimal(Box<Optimal>),
}
impl Search {
    fn new(p: &Params) -> Self {
        match p.strategy {
            1 => Self::Fast(Places::new(p.hash)),
            2 => Self::Double(Places::new(p.hash), Places::new(p.chain)),
            3..=5 if !p.rows => Self::Chains(Chains::new(p)),
            _ => match Self::row(p) {
                Some(row) => Self::Rows(Rows::new(p, row)),
                None => Self::Optimal(Box::new(Optimal::new(p))),
            },
        }
    }
    /// How many places a row has, as a log, if this is a search in rows.
    fn row(p: &Params) -> Option<u32> {
        match p.strategy {
            3..=5 if p.rows => Some(p.search.clamp(4, 6)),
            // Full rows find as much as the way down a tree, if they hold the
            // whole window.
            6 if p.hash >= p.window => Some(6),
            _ => None,
        }
    }
    /// Use the same memory again, if this is the kind of search that is wanted. What it holds
    /// is older than any text to come.
    fn retune(&mut self, p: &Params) -> bool {
        match (self, p.strategy) {
            (Self::Fast(table), 1) => grow(&mut table.list, 1 << p.hash),
            (Self::Double(longs, shorts), 2) => {
                grow(&mut longs.list, 1 << p.hash);
                grow(&mut shorts.list, 1 << p.chain);
            }
            (Self::Optimal(o), 6..) if Self::row(p).is_none() => o.retune(p),
            (search, _) => match (search, Self::row(p)) {
                (Self::Rows(rows), Some(row)) => rows.retune(p, row),
                _ => return false,
            },
        }
        true
    }
    /// Become the same as another search with the same parameters.
    fn copy(&mut self, from: &mut Self) {
        for (to, from) in self.tables().into_iter().zip(from.tables()) {
            to.copy_from_slice(from);
        }
        for (to, from) in self.places().into_iter().zip(from.places()) {
            to.marked = from.marked;
        }
        if let (Self::Rows(to), Self::Rows(from)) = (self, from) {
            aligned(&mut to.tags).copy_from_slice(aligned(&mut from.tags));
            to.heads.copy_from_slice(&from.heads);
        }
    }
    /// The tables that have marks.
    fn places(&mut self) -> Vec<&mut Places> {
        match self {
            Self::Fast(table) => vec![table],
            Self::Double(longs, shorts) => vec![longs, shorts],
            _ => Vec::new(),
        }
    }
    fn tables(&mut self) -> [&mut [u32]; 4] {
        match self {
            Self::Fast(table) => [&mut table.list, &mut [], &mut [], &mut []],
            Self::Double(longs, shorts) => [&mut longs.list, &mut shorts.list, &mut [], &mut []],
            Self::Rows(rows) => {
                let next = std::slice::from_mut(&mut rows.next);
                [aligned(&mut rows.places), next, &mut [], &mut []]
            }
            Self::Chains(c) => {
                let next = std::slice::from_mut(&mut c.next);
                [&mut c.heads, &mut c.links, next, &mut []]
            }
            Self::Optimal(o) => o.tables(),
        }
    }
}

pub struct Matcher {
    p: Params,
    search: Search,
    /// A search of another kind, for the next text that needs it.
    spare: Option<Search>,
    distant: Option<Distant>,
    /// The recent offsets. Zero is one that this matcher does not know.
    pub recent: [u32; 3],
    pub found: Sequences,
    /// What a dictionary left, for the next input that uses it: the number of
    /// the dictionary, the position where it starts, and the tables.
    learned: Option<(u64, u32, Search)>,
}

impl Matcher {
    pub fn new(p: Params, long: Option<Long>) -> Self {
        Self {
            p,
            search: Search::new(&p),
            spare: None,
            distant: long.map(Distant::new),
            recent: [1, 4, 8],
            found: Sequences::default(),
            learned: None,
        }
    }

    /// Take other parameters for a new text. What the search knew is lost, or too old to use.
    pub fn retune(&mut self, p: Params) {
        if self.p != p {
            self.p = p;
            if !self.search.retune(&p) {
                let spare = self
                    .spare
                    .take()
                    .and_then(|mut s| s.retune(&p).then_some(s));
                let new = spare.unwrap_or_else(|| Search::new(&p));
                self.spare = Some(std::mem::replace(&mut self.search, new));
            }
            self.learned = None;
        }
    }
    /// Take other parameters within a text, which is to be learned again.
    pub fn restart(&mut self, p: Params) {
        self.p = p;
        self.search = Search::new(&p);
        self.spare = None;
        self.learned = None;
    }
    /// Whether this is little enough to keep for the next input.
    pub fn is_small(&self) -> bool {
        self.p.hash.max(self.p.chain) < 20 && self.distant.is_none()
    }

    /// The last position that a text should have. A larger one is possible, but the search is
    /// slower from then on.
    pub fn last(&self) -> u32 {
        match &self.search {
            Search::Fast(table) | Search::Double(table, _) if table.marked => MOST_MARKED,
            _ => u32::MAX,
        }
    }
    /// Have room for all positions of a text.
    fn reach(&mut self, part: &Part) {
        let last = part.position(part.data.len());
        match &mut self.search {
            Search::Fast(table) => table.reach(last),
            Search::Double(longs, shorts) => {
                longs.reach(last);
                shorts.reach(last);
            }
            _ => {}
        }
    }

    /// Lower all positions by `by`. Those that are older are gone.
    pub fn renumber(&mut self, by: u32) {
        self.spare = None;
        match &mut self.search {
            Search::Fast(table) => table.renumber(by),
            Search::Double(longs, shorts) => {
                longs.renumber(by);
                shorts.renumber(by);
            }
            search => {
                for table in search.tables() {
                    table.iter_mut().for_each(|p| *p = p.saturating_sub(by));
                }
            }
        }
        if let Some(d) = &mut self.distant {
            d.table
                .iter_mut()
                .for_each(|e| e[0] = e[0].saturating_sub(by));
            d.next = d.next.saturating_sub(by);
            d.first = d.first.saturating_sub(by);
        }
    }

    /// Go on with another piece of text, which starts behind all positions.
    pub fn reset(&mut self, recent: [u32; 3]) {
        self.recent = recent;
        if let Search::Optimal(o) = &mut self.search {
            o.reset();
        }
    }

    /// Where the text must start that this dictionary begins, if its tables
    /// are still at hand.
    pub fn recall(&mut self, dictionary: u64) -> Option<u32> {
        let (_, base, search) = self.learned.as_mut().filter(|l| l.0 == dictionary)?;
        self.search.copy(search);
        Some(*base)
    }
    /// Keep the tables as they are, after a dictionary alone.
    pub fn keep(&mut self, dictionary: u64, base: u32) {
        if self.is_small() {
            self.learned = Some((dictionary, base, self.search.clone()));
        }
    }

    /// Learn the text before a block, from `part.low` to `part.start`. Nothing
    /// of it is in the tables yet.
    pub fn prime(&mut self, part: Part) {
        let end = part.start.saturating_sub(8);
        let from = part.low;
        let v = |at| word(part.data, at);
        self.reach(&part);
        // The search can have been past the end of the text before.
        let first = part.position(from);
        match &mut self.search {
            Search::Fast(table) => {
                let marks = table.marked;
                let mut table = Slots::new(&mut table.list[..1 << self.p.hash]);
                let width = self.p.min_match.max(4);
                for at in (from..end).step_by(3) {
                    let (v, position) = (v(at), part.position(at));
                    table.put(mix(v, width), either(marks, position, mark(v)));
                }
            }
            Search::Double(longs, shorts) => {
                let marks = longs.marked;
                let mut longs = Slots::new(&mut longs.list[..1 << self.p.hash]);
                let mut shorts = Slots::new(&mut shorts.list[..1 << self.p.chain]);
                let width = self.p.min_match.max(4);
                for at in (from..end).step_by(2) {
                    let (v, position) = (v(at), part.position(at));
                    let hash = mix(v, 8);
                    longs.put(hash, either(marks, position, longs.mark(hash)));
                    if at % 4 == 0 {
                        shorts.put(mix(v, width), either(marks, position, mark(v)));
                    }
                }
            }
            Search::Rows(rows) => {
                rows.next = first;
                rows.learn(&part);
            }
            Search::Chains(chains) => {
                chains.next = first;
                chains.fill(&part, end.max(from));
            }
            Search::Optimal(o) => o.learn(&part),
        }
    }

    /// Describe a block in `found`.
    pub fn block(&mut self, part: Part) {
        self.found.clear();
        self.reach(&part);
        let known = self.recent;
        let mut anchor = part.start;
        let mut start = part.start;
        let split = !matches!(self.search, Search::Optimal(_));
        let mut distant = Vec::new();
        if let Some(d) = &mut self.distant {
            d.feed(&part);
            distant = std::mem::take(&mut d.found);
        }
        if split {
            for &(at, len, dist) in &distant {
                anchor = self.search(part, start, at, anchor, &[]);
                let offset = name(&mut self.recent, dist, at - anchor);
                self.found.push(part.data, anchor, at, offset, len);
                anchor = at + len;
                start = anchor;
            }
            anchor = self.search(part, start, part.end, anchor, &[]);
        } else {
            anchor = self.search(part, start, part.end, anchor, &distant);
        }
        if let Some(d) = &mut self.distant {
            d.found = distant;
        }
        let rest = &part.data[anchor..part.end];
        self.found.copy(rest, &part.data[anchor..]);
        debug_assert!(restores(&part, known, &self.found));
    }

    fn search(
        &mut self,
        part: Part,
        start: usize,
        end: usize,
        anchor: usize,
        distant: &[(usize, usize, u32)],
    ) -> usize {
        let part = Part { start, end, ..part };
        let (recent, out) = (&mut self.recent, &mut self.found);
        let width = self.p.min_match;
        let depth = (self.p.strategy as usize).clamp(3, 5) - 3;
        let rest = (&mut *recent, part, anchor, &mut *out);
        match &mut self.search {
            Search::Fast(table) => {
                let marks = table.marked;
                let table = Slots::new(&mut table.list[..1 << self.p.hash]);
                let args = ((table, 1 + self.p.target as usize), rest);
                match (width, marks) {
                    (..=4, true) => fast_alone::<4, true>(args),
                    (5, true) => fast_alone::<5, true>(args),
                    (6, true) => fast_alone::<6, true>(args),
                    (_, true) => fast_alone::<7, true>(args),
                    (..=4, _) => fast_alone::<4, false>(args),
                    (5, _) => fast_alone::<5, false>(args),
                    (6, _) => fast_alone::<6, false>(args),
                    _ => fast_alone::<7, false>(args),
                }
            }
            Search::Double(longs, shorts) => {
                let marks = longs.marked;
                let longs = Slots::new(&mut longs.list[..1 << self.p.hash]);
                let shorts = Slots::new(&mut shorts.list[..1 << self.p.chain]);
                let args = ((longs, shorts), rest);
                match (width, marks) {
                    (..=4, true) => double_alone::<4, true>(args),
                    (5, true) => double_alone::<5, true>(args),
                    (6, true) => double_alone::<6, true>(args),
                    (_, true) => double_alone::<7, true>(args),
                    (..=4, _) => double_alone::<4, false>(args),
                    (5, _) => double_alone::<5, false>(args),
                    (6, _) => double_alone::<6, false>(args),
                    _ => double_alone::<7, false>(args),
                }
            }
            Search::Rows(rows) => {
                type Args<'a> = (
                    usize,
                    &'a mut Rows,
                    &'a mut [u32; 3],
                    Part<'a>,
                    usize,
                    &'a mut Sequences,
                );
                #[inline(always)]
                fn run<const ROW: usize>((depth, rows, recent, part, anchor, out): Args) -> usize {
                    let mut open = rows.open::<ROW>();
                    let anchor = lazy(&mut open, depth, recent, part, anchor, out);
                    std::hint::black_box(open.seen);
                    rows.next = open.next;
                    anchor
                }
                let row = rows.row;
                let args = (depth, rows, recent, part, anchor, out);
                match row {
                    4 => bu_sys::newer_of(args, run::<16>),
                    5 => bu_sys::newer_of(args, run::<32>),
                    _ => bu_sys::newer_of(args, run::<64>),
                }
            }
            Search::Chains(chains) => lazy(chains, depth, recent, part, anchor, out),
            Search::Optimal(o) => o.block(recent, part, anchor, distant, out),
        }
    }

    /// Describe a short sample behind the text in `data`, which was the last
    /// thing primed, and forget the sample again.
    pub fn sample(
        &mut self,
        dictionary: &[u8],
        sample: &[u8],
        mut each: impl FnMut(&Sequences, usize),
    ) {
        let data = [dictionary, sample, &[0; PAD]].concat();
        let known = self.search.clone();
        self.recent = [1, 4, 8];
        let mut start = dictionary.len();
        while start < dictionary.len() + sample.len() {
            let end = (start + BLOCK).min(dictionary.len() + sample.len());
            self.block(Part {
                data: &data,
                base: 1,
                low: 0,
                start,
                end,
                reach: usize::MAX,
            });
            each(&self.found, end - start);
            start = end;
        }
        self.search = known;
    }
}

/// Whether the sequences and literals restore the block.
fn restores(part: &Part, mut recent: [u32; 3], found: &Sequences) -> bool {
    let (mut at, mut rest) = (part.start, found.literals());
    for s in &found.list {
        let (run, after) = rest.split_at(s.run as usize);
        rest = after;
        recent = crate::optimal::after(recent, s.offset, s.run == 0);
        let (from, dist) = (at + run.len(), recent[0] as usize);
        if !part.data[at..].starts_with(run)
            || from < dist
            || common(part.data, from - dist, from, part.end) < s.len as usize
        {
            return false;
        }
        at = from + s.len as usize;
    }
    rest == &part.data[at..part.end]
}

#[test]
fn a_large_text_has_the_same_matches() {
    let text = |n: usize| (0..n).map(|i| (i * i / 7 % 251) as u8 & 0x5f);
    let mut data: Vec<u8> = text(60_000).chain(text(40_000)).collect();
    let size = data.len();
    data.extend([0; PAD]);
    for level in [1, 3] {
        // Small numbers have marks, the largest ones never do, and between those they go.
        let found = [1, MOST_MARKED - size as u32, MOST_MARKED].map(|base| {
            let mut matcher = Matcher::new(Params::new(level, None), None);
            let mut all = Vec::new();
            for start in (0..size).step_by(size / 4) {
                matcher.block(Part {
                    data: &data[..size.min(start + size / 2) + PAD],
                    base,
                    low: 0,
                    start,
                    end: start + size / 4,
                    reach: usize::MAX,
                });
                let found = matcher.found.list.iter();
                all.extend(found.map(|s| [s.run, s.offset, s.len]));
            }
            all
        });
        assert!(found[0].len() > 4 && found[0] == found[1] && found[1] == found[2]);
    }
}
