//! Sets of characters.
use crate::{
    tables::{FOLDS, NAMES, SETS},
    unicode,
};

/// One more than the last character.
pub const LIMIT: u32 = 0x110000;

/// Ranges in order that do not touch, each with its end outside of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CharSet {
    ranges: Vec<(u32, u32)>,
    /// Whether each of the first 256 characters is there.
    low: [u64; 4],
}
impl CharSet {
    pub fn new(mut ranges: Vec<(u32, u32)>) -> Self {
        ranges.retain(|r| r.0 < r.1);
        ranges.sort_unstable();
        let mut out: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
        for r in ranges {
            match out.last_mut() {
                Some(last) if r.0 <= last.1 => last.1 = last.1.max(r.1),
                _ => out.push(r),
            }
        }
        let mut low = [0; 4];
        for (start, end) in &out {
            for c in *start..(*end).min(256) {
                low[c as usize / 64] |= 1 << (c % 64);
            }
        }
        Self { ranges: out, low }
    }
    pub fn one(c: u32) -> Self {
        Self::new(vec![(c, c + 1)])
    }
    /// The set that a name stands for in the tables: a property, or `gc=`, `sc=`, or `scx=`
    /// and a value.
    pub fn named(name: &str) -> Option<Self> {
        let at = NAMES.binary_search_by_key(&name, |entry| entry.0).ok()?;
        let mut bytes = SETS[usize::from(NAMES[at].1)].iter();
        let mut next = || {
            let mut n = 0;
            loop {
                let byte = bytes.next()?;
                n = n << 7 | u32::from(byte & 127);
                if *byte < 128 {
                    return Some(n);
                }
            }
        };
        let (mut ranges, mut at) = (vec![], 0);
        while let Some(gap) = next() {
            let start = at + gap;
            at = start + next()?;
            ranges.push((start, at));
        }
        Some(Self::new(ranges))
    }
    #[inline]
    pub fn has(&self, c: u32) -> bool {
        if c < 256 {
            return self.low[c as usize / 64] >> (c % 64) & 1 == 1;
        }
        let after = self.ranges.partition_point(|r| r.0 <= c);
        after > 0 && c < self.ranges[after - 1].1
    }
    /// The only character, if there is just one.
    pub fn single(&self) -> Option<u32> {
        match self.ranges[..] {
            [(a, b)] if b == a + 1 => Some(a),
            _ => None,
        }
    }
    pub fn ranges(&self) -> &[(u32, u32)] {
        &self.ranges
    }
    /// The bytes that it takes behind an `Rc`.
    pub fn bytes(&self) -> usize {
        16 + size_of::<Self>() + self.ranges.capacity() * 8
    }
    pub fn count(&self) -> u32 {
        self.ranges.iter().map(|r| r.1 - r.0).sum()
    }
    pub fn chars(&self) -> impl Iterator<Item = u32> + '_ {
        self.ranges.iter().flat_map(|r| r.0..r.1)
    }
    pub fn or(&self, b: &Self) -> Self {
        Self::new([&self.ranges[..], &b.ranges].concat())
    }
    pub fn not(&self) -> Self {
        let mut out = vec![];
        let mut at = 0;
        for (start, end) in &self.ranges {
            out.push((at, *start));
            at = *end;
        }
        out.push((at, LIMIT));
        Self::new(out)
    }
    pub fn and(&self, b: &Self) -> Self {
        let (mut i, mut j) = (0, 0);
        let mut out = vec![];
        while let (Some(x), Some(y)) = (self.ranges.get(i), b.ranges.get(j)) {
            out.push((x.0.max(y.0), x.1.min(y.1)));
            if x.1 < y.1 {
                i += 1;
            } else {
                j += 1;
            }
        }
        out.retain(|r| r.0 < r.1);
        Self::new(out)
    }
    pub fn minus(&self, b: &Self) -> Self {
        self.and(&b.not())
    }
    /// The characters that have another case, of those in the set or of all of them.
    fn cased(&self, f: &mut dyn FnMut(u32)) {
        if self.count() < 512 {
            self.chars().for_each(f);
        } else {
            FOLDS
                .iter()
                .map(|x| x.0)
                .filter(|c| self.has(*c))
                .for_each(f);
        }
    }
    /// What each character folds to, for sets that the flags `v` and `i` compare that way.
    pub fn folded(&self) -> Self {
        let mut more = vec![];
        let mut gone = vec![];
        self.cased(&mut |c| {
            let to = unicode::fold(c);
            if to != c {
                more.push((to, to + 1));
                gone.push((c, c + 1));
            }
        });
        if gone.is_empty() {
            return self.clone();
        }
        self.minus(&Self::new(gone)).or(&Self::new(more))
    }
    /// With every character that is the same as one of these but for its case.
    pub fn closed(&self, unicode: bool) -> Self {
        let mut more = vec![];
        self.cased(&mut |c| {
            unicode::same(c, unicode, &mut |d| more.push((d, d + 1)));
        });
        more.retain(|r| !self.has(r.0));
        if more.is_empty() {
            return self.clone();
        }
        more.extend(&self.ranges);
        Self::new(more)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets() {
        let a = CharSet::new(vec![(97, 123), (300, 400), (350, 500)]);
        assert_eq!(a.ranges(), [(97, 123), (300, 500)]);
        assert!(a.has(97) && !a.has(123) && a.has(499) && !a.has(500));
        assert_eq!(a.not().not(), a);
        assert_eq!(a.minus(&CharSet::one(98)).count(), a.count() - 1);
        let greek = CharSet::named("sc=Greek").unwrap();
        assert!(greek.has(0x3B1) && !greek.has(97));
        let k = CharSet::one(107);
        assert_eq!(
            k.closed(true).chars().collect::<Vec<_>>(),
            [75, 107, 0x212A]
        );
        assert_eq!(k.closed(false).chars().collect::<Vec<_>>(), [75, 107]);
    }
}
