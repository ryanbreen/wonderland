//! Associative arrays. Entries are kept together in the order they were
//! made, and an index of hashes finds them. A subscript that spells an
//! integer is held as one, so a counter needs no text.
use super::value::{integer, whole, Text, Value};
use std::{
    hash::{BuildHasher, Hasher, RandomState},
    rc::Rc,
    sync::OnceLock,
};

const INLINE: usize = 22;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Key {
    Int(i64),
    Short(u8, [u8; INLINE]),
    Long(Rc<[u8]>),
}

const _: () = assert!(std::mem::size_of::<Key>() == 24);

/// A subscript that has not been stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Look<'a> {
    Int(i64),
    Bytes(&'a [u8]),
}

impl<'a> Look<'a> {
    /// The integer S spells just as it would be printed, or S itself.
    #[inline]
    pub(super) fn text(s: &'a [u8]) -> Self {
        let digits = s.strip_prefix(b"-").unwrap_or(s);
        if !matches!(digits.first(), Some(b'0'..=b'9')) || digits.len() > 15 {
            return Self::Bytes(s);
        }
        if digits[0] == b'0' && s.len() > 1 {
            return Self::Bytes(s);
        }
        let mut n = 0i64;
        for &b in digits {
            if !b.is_ascii_digit() {
                return Self::Bytes(s);
            }
            n = n * 10 + i64::from(b - b'0');
        }
        Self::Int(if digits.len() < s.len() { -n } else { n })
    }
    #[inline]
    pub(super) fn number(n: f64) -> Option<Self> {
        whole(n)
            .filter(|n| n.abs() < 1_000_000_000_000_000)
            .map(Self::Int)
    }
    #[inline]
    fn hash(self) -> u32 {
        match self {
            // Neighbors in a loop are neighbors here, eight at a time.
            Self::Int(n) => mix((n >> 3) as u64 ^ seed()) & !7 | (n & 7) as u32,
            Self::Bytes(s) => {
                let mut h = seed() ^ s.len() as u64;
                let mut chunks = s.chunks_exact(8);
                for chunk in &mut chunks {
                    if let Some(chunk) = chunk.first_chunk::<8>() {
                        h = fold(h ^ u64::from_le_bytes(*chunk));
                    }
                }
                // The rest is read with bytes that were read before, or some of it twice.
                let wide = |s: &[u8; 4]| u64::from(u32::from_le_bytes(*s));
                let last = match (
                    s.last_chunk::<8>(),
                    s.first_chunk::<4>(),
                    s.last_chunk::<4>(),
                ) {
                    (Some(last), ..) => u64::from_le_bytes(*last),
                    (_, Some(first), Some(last)) => wide(first) << 32 | wide(last),
                    _ => match s {
                        [] => 0,
                        [first, .., last] => {
                            u64::from(*first) << 16 | u64::from(s[1]) << 8 | u64::from(*last)
                        }
                        [one] => u64::from(*one),
                    },
                };
                mix(h ^ last)
            }
        }
    }
    /// Whether this is B. The texts of most subscripts are too short to be worth a call.
    #[inline(always)]
    fn is(self, b: Self) -> bool {
        let (a, b) = match (self, b) {
            (Self::Int(a), Self::Int(b)) => return a == b,
            (Self::Bytes(a), Self::Bytes(b)) if a.len() == b.len() => (a, b),
            _ => return false,
        };
        if a.len() > 16 {
            return a == b;
        }
        if a.len() >= 8 {
            return a.first_chunk::<8>() == b.first_chunk()
                && a.last_chunk::<8>() == b.last_chunk();
        }
        if a.len() >= 4 {
            return a.first_chunk::<4>() == b.first_chunk()
                && a.last_chunk::<4>() == b.last_chunk();
        }
        a.iter().zip(b).all(|(a, b)| a == b)
    }
    pub(super) fn key(self) -> Key {
        match self {
            Self::Int(n) => Key::Int(n),
            Self::Bytes(s) if s.len() <= INLINE => {
                let mut data = [0; INLINE];
                data[..s.len()].copy_from_slice(s);
                Key::Short(s.len() as u8, data)
            }
            Self::Bytes(s) => Key::Long(s.into()),
        }
    }
}

impl Key {
    #[inline]
    pub(super) fn look(&self) -> Look<'_> {
        match self {
            Self::Int(n) => Look::Int(*n),
            Self::Short(len, data) => Look::Bytes(&data[..usize::from(*len)]),
            Self::Long(s) => Look::Bytes(s),
        }
    }
    pub(super) fn text(&self) -> Text<'_> {
        match self.look() {
            Look::Int(n) => integer(n),
            Look::Bytes(s) => Text::Ref(s),
        }
    }
}

fn fold(x: u64) -> u64 {
    let wide = u128::from(x) * 0x9e37_79b9_7f4a_7c15;
    (wide >> 64) as u64 ^ wide as u64
}
fn mix(x: u64) -> u32 {
    let x = fold(x);
    (x ^ x >> 32) as u32
}

// Input chooses the subscripts, so the places they take must not be known.
fn seed() -> u64 {
    static SEED: OnceLock<u64> = OnceLock::new();
    *SEED.get_or_init(|| RandomState::new().build_hasher().finish())
}

#[derive(Debug)]
struct Entry {
    hash: u32,
    key: Key,
    value: Value,
}

#[derive(Debug, Default)]
pub(super) struct Table {
    entries: Vec<Entry>,
    // Each used slot holds a hash and the position of its entry plus one.
    // The length is a power of two, and a third of the slots stay free.
    index: Vec<(u32, u32)>,
}

impl Table {
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
    pub(super) fn clear(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        // Emptying a table that was once large must not cost its old size
        // each time it is filled with a few entries.
        if self.index.len() > 64 && self.entries.len() * 8 < self.index.len() {
            self.index = Vec::new();
        } else {
            self.index.fill((0, 0));
        }
        self.entries.clear();
    }
    /// The slot of KEY, or the free slot where it belongs.
    #[inline]
    fn slot(&self, look: Look, hash: u32) -> (usize, Option<usize>) {
        let mask = self.index.len() - 1;
        let mut i = hash as usize & mask;
        loop {
            let (tag, at) = self.index[i];
            if at == 0 {
                return (i, None);
            }
            if tag == hash && self.entries[at as usize - 1].key.look().is(look) {
                return (i, Some(at as usize - 1));
            }
            i = (i + 1) & mask;
        }
    }
    #[inline]
    pub(super) fn get(&self, look: Look) -> Option<&Value> {
        if self.entries.is_empty() {
            return None;
        }
        let (_, at) = self.slot(look, look.hash());
        at.map(|at| &self.entries[at].value)
    }
    /// The value at KEY, made if it is not there.
    #[inline]
    pub(super) fn entry(&mut self, look: Look) -> &mut Value {
        let hash = look.hash();
        if self.index.is_empty() {
            self.index = vec![(0, 0); 8];
        }
        let (mut slot, at) = self.slot(look, hash);
        let at = at.unwrap_or_else(|| {
            if (self.entries.len() + 1) * 3 > self.index.len() * 2 {
                self.grow();
                slot = self.slot(look, hash).0;
            }
            self.entries.push(Entry {
                hash,
                key: look.key(),
                value: Value::Unset,
            });
            self.index[slot] = (
                hash,
                u32::try_from(self.entries.len()).expect("array too large"),
            );
            self.entries.len() - 1
        });
        &mut self.entries[at].value
    }
    fn grow(&mut self) {
        let size = self.index.len() * 2;
        self.index.clear();
        self.index.resize(size, (0, 0));
        for (at, entry) in self.entries.iter().enumerate() {
            let mut i = entry.hash as usize & (size - 1);
            while self.index[i].1 != 0 {
                i = (i + 1) & (size - 1);
            }
            self.index[i] = (entry.hash, at as u32 + 1);
        }
    }
    pub(super) fn remove(&mut self, look: Look) {
        if self.entries.is_empty() {
            return;
        }
        let (slot, Some(at)) = self.slot(look, look.hash()) else {
            return;
        };
        let mask = self.index.len() - 1;
        // Close the gap, so that a search still ends at a free slot.
        let mut free = slot;
        let mut i = slot;
        loop {
            i = (i + 1) & mask;
            let (tag, at) = self.index[i];
            if at == 0 {
                break;
            }
            let home = tag as usize & mask;
            if (i.wrapping_sub(home) & mask) >= (i.wrapping_sub(free) & mask) {
                self.index[free] = (tag, at);
                free = i;
            }
        }
        self.index[free] = (0, 0);
        // The last entry takes the place of the one removed.
        let last = self.entries.len() - 1;
        if at != last {
            let mut i = self.entries[last].hash as usize & mask;
            while self.index[i].1 as usize != last + 1 {
                i = (i + 1) & mask;
            }
            self.index[i].1 = at as u32 + 1;
        }
        self.entries.swap_remove(at);
    }
    pub(super) fn insert(&mut self, look: Look, value: Value) {
        *self.entry(look) = value;
    }
    pub(super) fn set(&mut self, key: &[u8], value: Value) {
        self.insert(Look::text(key), value);
    }
    pub(super) fn iter(&self) -> impl Iterator<Item = (&Key, &Value)> {
        self.entries.iter().map(|e| (&e.key, &e.value))
    }
}

#[test]
fn removals_keep_every_other_key_in_reach() {
    let mut table = Table::default();
    let mut model = std::collections::BTreeMap::new();
    let mut x = 7u64;
    for step in 0..20_000 {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
        let n = (x >> 40) % 300;
        let name = if n % 2 == 0 {
            n.to_string()
        } else {
            format!("a long subscript, number {n}")
        };
        let look = Look::text(name.as_bytes());
        if x >> 33 & 3 == 0 {
            table.remove(look);
            model.remove(&name);
        } else {
            table.insert(look, Value::Num(step as f64));
            model.insert(name, step as f64);
        }
        assert_eq!(table.len(), model.len());
    }
    for (name, n) in &model {
        assert_eq!(table.get(Look::text(name.as_bytes())).unwrap().num(), *n);
    }
    table.clear();
    assert!(table.get(Look::Int(2)).is_none());
}

#[test]
fn only_canonical_integers_are_integers() {
    for (s, int) in [
        ("0", true),
        ("-5", true),
        ("120", true),
        ("-0", false),
        ("05", false),
        ("+5", false),
        ("5 ", false),
        ("", false),
        ("-", false),
        ("1e3", false),
        ("1234567890123456", false),
    ] {
        assert_eq!(matches!(Look::text(s.as_bytes()), Look::Int(_)), int, "{s}");
        assert_eq!(&*Look::text(s.as_bytes()).key().text(), s.as_bytes());
    }
}
