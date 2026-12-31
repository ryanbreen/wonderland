//! The way through the index of a directory, by "Hash Tree Directories" in the kernel.org ext4
//! documentation. All programs go it here, so that none reads past the end of a block, follows
//! a number that the directory has no block for, or comes to the same block twice.
use super::*;

/// Where the pairs begin, in the root and in a block below it.
pub(super) const ROOT: usize = 32;
pub(super) const NODE: usize = 8;
/// The hashes that a root leads to: from the first, up to the second.
pub(super) const ALL: (usize, usize) = (0, 1 << 32);

/// What is wrong with a block of an index.
#[derive(Debug, PartialEq)]
pub(super) enum Flaw {
    Count(usize),
    Unordered,
    /// The directory has no block with this number.
    Number(usize),
    /// Something else led to this block before.
    Twice(usize),
}
impl From<Flaw> for Error {
    fn from(_: Flaw) -> Self {
        bad()
    }
}
/// Where one of the pairs of a block leads.
pub(super) struct Lead {
    /// The block of the directory, and where it lies.
    pub number: usize,
    pub place: usize,
    /// The hashes that it can have, and the one of the pair behind it.
    pub range: (usize, usize),
    pub next: Option<usize>,
}
pub(super) struct Way<'a> {
    blocks: &'a [usize],
    seen: Vec<bool>,
}
impl<'a> Way<'a> {
    /// The way through a directory with these blocks, from the root on.
    pub fn new(blocks: &'a [usize]) -> Self {
        let seen = (0..blocks.len()).map(|n| n == 0).collect();
        Self { blocks, seen }
    }
    /// Go to a block, and learn where it lies.
    pub fn go(&mut self, number: usize) -> std::result::Result<usize, Flaw> {
        let seen = self.seen.get_mut(number).ok_or(Flaw::Number(number))?;
        if std::mem::replace(seen, true) {
            return Err(Flaw::Twice(number));
        }
        Ok(self.blocks[number])
    }
    /// Go to all blocks that the pairs of one lead to, which begin at `at`. Its hashes have to
    /// be in `range`.
    pub fn leads(
        &mut self,
        b: &[u8],
        at: usize,
        range: (usize, usize),
    ) -> std::result::Result<Vec<Lead>, Flaw> {
        let count = word(b, at + 2);
        if count == 0 || count > (b.len() - at) / 8 {
            return Err(Flaw::Count(count));
        }
        let mut leads = Vec::with_capacity(count);
        let mut last = range.0;
        for i in 0..count {
            // The first hash is where the count is.
            let hash = if i == 0 { last } else { long(b, at + 8 * i) };
            // The lowest bit marks a hash that goes on from the block before.
            if hash & !1 < last & !1 || hash >= range.1 {
                return Err(Flaw::Unordered);
            }
            last = hash;
            let next = (i + 1 < count).then(|| long(b, at + 8 * (i + 1)));
            let number = long(b, at + 8 * i + 4) & 0x0fff_ffff;
            leads.push(Lead {
                number,
                place: self.go(number)?,
                range: (hash, next.map_or(range.1, |next| next + 1)),
                next,
            });
        }
        Ok(leads)
    }
    /// The first block that nothing led to.
    pub fn missed(&self) -> Option<usize> {
        self.seen.iter().position(|&seen| !seen)
    }
}

#[test]
fn a_damaged_index_is_no_way_past_its_directory() {
    let block = |pairs: &[(u32, u32)], count: usize| {
        let mut b = vec![0; 1024];
        for (i, &(hash, next)) in pairs.iter().enumerate() {
            put32(&mut b, NODE + 8 * i, hash as usize);
            put32(&mut b, NODE + 8 * i + 4, next as usize);
        }
        put(&mut b, NODE, 126);
        put(&mut b, NODE + 2, count);
        b
    };
    let blocks = [100, 101, 102, 103];
    for (pairs, count, flaw) in [
        (&[(0, 1), (10, 2), (21, 3)][..], 3, None),
        (&[(0, 1), (10, 2), (11, 3)], 3, None),
        (&[(0, 1)], 0, Some(Flaw::Count(0))),
        (&[(0, 1)], 128, Some(Flaw::Count(128))),
        (&[(0, 1), (10, 2), (8, 3)], 3, Some(Flaw::Unordered)),
        (&[(0, 1), (10, 4)], 2, Some(Flaw::Number(4))),
        (&[(0, 1), (10, 1)], 2, Some(Flaw::Twice(1))),
        (&[(0, 0)], 1, Some(Flaw::Twice(0))),
    ] {
        let mut way = Way::new(&blocks);
        let leads = way.leads(&block(pairs, count), NODE, ALL);
        assert_eq!(leads.err(), flaw, "{pairs:?} {count}");
    }
}
