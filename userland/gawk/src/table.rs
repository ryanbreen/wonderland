//! Associative arrays. A subscript that spells an integer is held as one, so a counter needs no
//! text. Integers that lie close together have their values in a row, where the subscript says
//! the place. All other entries are kept together in the order they were made, and an index of
//! hashes finds them.
use super::value::{integer, whole, Text, Value, SHORT};
use std::{
    collections::VecDeque,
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
    /// The text of it.
    #[inline]
    pub(super) fn spelled(self) -> Text<'a> {
        match self {
            Self::Int(n) => integer(n),
            Self::Bytes(s) => Text::Ref(s),
        }
    }
    pub(super) fn key(self) -> Key {
        match self {
            Self::Int(n) => Key::Int(n),
            Self::Bytes(s) if s.len() <= INLINE => Key::Short(s.len() as u8, placed(s)),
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
        self.look().spelled()
    }
    /// The same as a value, which shares a long one.
    #[inline]
    pub(super) fn value(&self) -> Value {
        match self {
            Self::Int(n) => Value::integer(*n),
            Self::Short(len, data) if usize::from(*len) <= SHORT => {
                let mut start = [0; SHORT];
                start.copy_from_slice(&data[..SHORT]);
                Value::Short {
                    input: false,
                    len: *len,
                    data: start,
                }
            }
            Self::Short(len, data) => Value::text(&data[..usize::from(*len)]),
            Self::Long(buf) => Value::Whole {
                input: false,
                buf: buf.clone(),
            },
        }
    }
}

/// S, which fits, in place. Copies of a fixed size need no call.
#[inline]
fn placed(s: &[u8]) -> [u8; INLINE] {
    let mut data = [0; INLINE];
    let to = &mut data[..s.len()];
    if let (Some(a), Some(b)) = (s.first_chunk::<8>(), s.last_chunk::<8>()) {
        if let (Some(a), Some(to)) = (s.first_chunk::<16>(), to.first_chunk_mut()) {
            *to = *a;
        } else if let Some(to) = to.first_chunk_mut() {
            *to = *a;
        }
        if let Some(to) = to.last_chunk_mut() {
            *to = *b;
        }
    } else if let (Some(a), Some(b)) = (s.first_chunk::<4>(), s.last_chunk::<4>()) {
        if let Some(to) = to.first_chunk_mut() {
            *to = *a;
        }
        if let Some(to) = to.last_chunk_mut() {
            *to = *b;
        }
    } else {
        for (to, b) in to.iter_mut().zip(s) {
            *to = *b;
        }
    }
    data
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

/// The most places that a new integer leaves free between itself and the row.
const GAP: usize = 8;

#[derive(Debug, Default)]
pub(super) struct Table {
    /// The values of the integers from `first` on. A place without a value has no element, and
    /// the ones at both ends have some.
    row: VecDeque<Option<Value>>,
    first: i64,
    /// How many places of the row have a value.
    filled: usize,
    /// All else, and how many of them are integers. None of these has a place in the row.
    entries: Vec<Entry>,
    loose: usize,
    /// Whether the first subscript that came into the empty table was a text.
    texts: bool,
    // Each used slot holds a hash and the position of its entry plus one.
    // The length is a power of two, and a third of the slots stay free.
    index: Vec<(u32, u32)>,
}

const _: () = assert!(std::mem::size_of::<Option<Value>>() == 24);

impl Table {
    pub(super) fn len(&self) -> usize {
        self.filled + self.entries.len()
    }
    pub(super) fn clear(&mut self) {
        self.row.clear();
        self.filled = 0;
        self.clear_apart();
    }
    fn clear_apart(&mut self) {
        self.loose = 0;
        self.texts = false;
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
    /// Make VALUES all that there is, numbered from 1 on.
    pub(super) fn fill(&mut self, values: impl Iterator<Item = Value>) {
        self.start_fill();
        let mut n = 0;
        for value in values {
            *self.place_to_fill(n) = value;
            n += 1;
        }
        self.end_fill(n);
    }
    /// The same in steps: this first, then each place from 0 on, and then their number.
    pub(super) fn start_fill(&mut self) {
        self.clear_apart();
        self.first = 1;
    }
    /// It can still hold what was there.
    #[inline(always)]
    pub(super) fn place_to_fill(&mut self, n: usize) -> &mut Value {
        if n >= self.row.len() {
            self.row.push_back(None);
        }
        self.row[n].get_or_insert(Value::Unset)
    }
    pub(super) fn end_fill(&mut self, n: usize) {
        self.row.truncate(n);
        self.filled = n;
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
    /// The entry of LOOK, which has no place in the row.
    #[inline]
    fn found(&self, look: Look) -> Option<usize> {
        if self.entries.is_empty() {
            return None;
        }
        self.slot(look, look.hash()).1
    }
    /// The place of N in the row, which is past its end if it has none.
    #[inline(always)]
    fn place(&self, n: i64) -> usize {
        n.wrapping_sub(self.first) as usize
    }
    #[inline]
    pub(super) fn get(&self, look: Look) -> Option<&Value> {
        if let Look::Int(n) = look {
            if let Some(slot) = self.row.get(self.place(n)) {
                return slot.as_ref();
            }
            if self.loose == 0 {
                return None;
            }
        }
        self.found(look).map(|at| &self.entries[at].value)
    }
    /// The value at KEY, made if it is not there.
    #[inline]
    pub(super) fn entry(&mut self, look: Look) -> &mut Value {
        if let Look::Int(n) = look {
            let mut at = self.place(n);
            if at == self.row.len() && self.loose == 0 && at > 0 {
                self.row.push_back(None);
            } else if at >= self.row.len() {
                match self.widen(n) {
                    Some(place) => at = place,
                    None => return self.entry_apart(look),
                }
            }
            let slot = &mut self.row[at];
            self.filled += usize::from(slot.is_none());
            return slot.get_or_insert(Value::Unset);
        }
        self.entry_apart(look)
    }
    /// Give N, which has no place in the row, one if it lies next to it or nearly so.
    fn widen(&mut self, n: i64) -> Option<usize> {
        if self.loose > 0 && self.found(Look::Int(n)).is_some() {
            return None;
        }
        if self.row.is_empty() {
            self.first = n;
        }
        let after = self.place(n).wrapping_sub(self.row.len());
        let before = self.first.wrapping_sub(n) as usize;
        let gap = if n >= self.first { after } else { before - 1 };
        // The places in the gap may be those of integers that are entries.
        if gap > 0 && (gap > GAP || self.loose > 0 || self.filled * 4 < self.row.len()) {
            return None;
        }
        if n >= self.first {
            self.row.extend((0..=gap).map(|_| None));
            return Some(self.row.len() - 1);
        }
        for _ in 0..=gap {
            self.row.push_front(None);
        }
        self.first = n;
        Some(0)
    }
    /// The value at KEY, which has no place in the row.
    #[inline]
    fn entry_apart(&mut self, look: Look) -> &mut Value {
        let hash = look.hash();
        if self.index.is_empty() {
            self.index = vec![(0, 0); 8];
        }
        let (mut slot, at) = self.slot(look, hash);
        if let Some(at) = at {
            return &mut self.entries[at].value;
        }
        if (self.entries.len() + 1) * 3 > self.index.len() * 2 {
            if self.loose * 2 > self.entries.len() && self.gather() {
                // The new one may have a place there too.
                return self.entry(look);
            }
            self.arrange(self.index.len() * 2);
            slot = self.slot(look, hash).0;
        }
        self.texts |= self.len() == 0 && matches!(look, Look::Bytes(_));
        self.loose += usize::from(matches!(look, Look::Int(_)));
        self.entries.push(Entry {
            hash,
            key: look.key(),
            value: Value::Unset,
        });
        let count = self.entries.len();
        self.index[slot] = (hash, u32::try_from(count).expect("array too large"));
        &mut self.entries[count - 1].value
    }
    /// Make an index with SIZE slots.
    #[inline(never)]
    fn arrange(&mut self, size: usize) {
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
    /// Move the integers among the entries to the row if enough of them lie together: those below
    /// the largest power of two that is at most four times their number.
    #[cold]
    #[inline(never)]
    fn gather(&mut self) -> bool {
        let mut below = [0usize; 64];
        let bits = |n: i64| (n >= 0).then(|| (u64::BITS - n.leading_zeros()) as usize);
        let numbers = self.entries.iter().filter_map(|e| match e.key {
            Key::Int(n) => bits(n),
            _ => None,
        });
        numbers.for_each(|bits| below[bits] += 1);
        let row = self.first..;
        for (n, _) in row.zip(&self.row).filter(|(_, slot)| slot.is_some()) {
            if let Some(bits) = bits(n) {
                below[bits] += 1;
            }
        }
        let (mut count, mut best) = (0, None);
        for (bits, n) in below.iter().enumerate().take(48) {
            count += n;
            if count * 4 >= 1 << bits {
                best = Some((bits, count));
            }
        }
        // Moving takes time, so the row has to grow by that.
        let Some((bits, _)) = best.filter(|(_, count)| *count > self.filled * 2) else {
            return false;
        };
        let inside = |n: i64| (0..1 << bits).contains(&n);
        let old = std::mem::take(&mut self.row);
        let from = std::mem::replace(&mut self.first, 0);
        let mut apart = Vec::new();
        let mut row = VecDeque::new();
        row.resize_with(1 << bits, || None);
        for entry in std::mem::take(&mut self.entries) {
            match entry.key {
                Key::Int(n) if inside(n) => row[n as usize] = Some(entry.value),
                _ => apart.push(entry),
            }
        }
        for (n, value) in (from..).zip(old) {
            let Some(value) = value else {
                continue;
            };
            if inside(n) {
                row[n as usize] = Some(value);
                continue;
            }
            let key = Look::Int(n);
            apart.push(Entry {
                hash: key.hash(),
                key: key.key(),
                value,
            });
        }
        self.filled = row.iter().flatten().count();
        self.row = row;
        self.trim();
        self.loose = apart
            .iter()
            .filter(|e| matches!(e.key, Key::Int(_)))
            .count();
        self.entries = apart;
        self.arrange((self.entries.len() * 3).next_power_of_two().max(8));
        true
    }
    /// Take the places without a value from the ends of the row.
    #[inline]
    fn trim(&mut self) {
        while let Some(None) = self.row.front() {
            self.row.pop_front();
            self.first += 1;
        }
        while let Some(None) = self.row.back() {
            self.row.pop_back();
        }
    }
    pub(super) fn remove(&mut self, look: Look) {
        if let Look::Int(n) = look {
            let at = self.place(n);
            if let Some(slot) = self.row.get_mut(at) {
                self.filled -= usize::from(slot.take().is_some());
                self.trim();
                if self.row.len() > 64 && self.filled * 8 < self.row.len() {
                    self.scatter();
                }
                return;
            }
            if self.loose == 0 {
                return;
            }
        }
        if self.entries.is_empty() {
            return;
        }
        let (slot, Some(at)) = self.slot(look, look.hash()) else {
            return;
        };
        self.loose -= usize::from(matches!(look, Look::Int(_)));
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
        self.texts &= self.len() > 0;
    }
    /// Give up a row that is mostly free, which a loop over the array would have to walk.
    #[cold]
    fn scatter(&mut self) {
        let row = std::mem::take(&mut self.row);
        self.filled = 0;
        for (n, value) in (self.first..).zip(row) {
            if let Some(value) = value {
                self.insert(Look::Int(n), value);
            }
        }
    }
    pub(super) fn insert(&mut self, look: Look, value: Value) {
        *self.entry(look) = value;
    }
    pub(super) fn set(&mut self, key: &[u8], value: Value) {
        self.insert(Look::text(key), value);
    }
    pub(super) fn iter(&self) -> impl Iterator<Item = (Look<'_>, &Value)> {
        let row = (self.first..).zip(&self.row);
        let row = row.filter_map(|(n, value)| Some((Look::Int(n), value.as_ref()?)));
        row.chain(self.entries.iter().map(|e| (e.key.look(), &e.value)))
    }
    /// The subscripts that have no place in the row.
    pub(super) fn apart(&self) -> impl Iterator<Item = &Key> {
        self.entries.iter().map(|e| &e.key)
    }
    /// The integer that KEY is where a sort finds equal values, or nothing if it counts as a text
    /// there: so do all subscripts of an array that began with a text, and those past 32 bits.
    pub(super) fn counts(&self) -> impl Fn(&Key) -> Option<i64> + use<> {
        let texts = self.texts;
        move |key| match *key {
            Key::Int(n) if !texts => i32::try_from(n).is_ok().then_some(n),
            _ => None,
        }
    }
    /// All integers.
    pub(super) fn numbers(&self) -> impl Iterator<Item = i64> + '_ {
        let row = (self.first..).zip(&self.row);
        let row = row.filter_map(|(n, value)| value.is_some().then_some(n));
        let apart = self.entries.iter().filter_map(|e| match e.key {
            Key::Int(n) => Some(n),
            _ => None,
        });
        row.chain(apart)
    }
    /// The integers in this that have a place in the row, from the lowest on, if there are no
    /// others and none is missing between them.
    pub(super) fn run(&self) -> Option<std::ops::Range<i64>> {
        let whole = self.loose == 0 && self.filled == self.row.len();
        whole.then(|| self.first..self.first + self.filled as i64)
    }
}

/// Integers in the orders in which programs make and delete them, beside a plain map.
#[test]
fn a_row_holds_what_a_map_would() {
    let mut x = 11u64;
    let mut draw = |n: i64| {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
        (x >> 33) as i64 % n
    };
    for round in 0..60 {
        let mut table = Table::default();
        let mut model = std::collections::BTreeMap::new();
        let mut at = [0, 1, -50, 1_000_000][round % 4];
        for step in 0..3000 {
            let kind = [draw(4), 0, 4, 5, 6][draw(5) as usize];
            let n = match (round % 6, kind) {
                // A counter that goes up or down, with holes, a small range, and a large one.
                (0 | 1, 0) => at + 1,
                (2, 0) => at - 1,
                (3, 0) => at + draw(12),
                (_, 0 | 1) => draw(200),
                (_, 2) => draw(4000) - 20,
                (_, 3) => draw(1 << 40),
                _ => at - draw(100),
            };
            if kind < 2 {
                at = n;
            }
            if kind == 5 || (round % 5 == 1 && step > 2000) {
                // Mostly the lowest one, as in a queue.
                let n = match model.keys().next() {
                    Some(&lowest) if draw(3) > 0 => lowest,
                    _ => n,
                };
                table.remove(Look::Int(n));
                model.remove(&n);
            } else {
                table.insert(Look::Int(n), Value::Num(step as f64));
                model.insert(n, step as f64);
            }
            if draw(500) == 0 && round % 7 == 0 {
                table.clear();
                model.clear();
            }
            if step % 100 == 0 || step > 2900 {
                let mut all: Vec<_> = table.iter().map(|(k, v)| (k, v.num())).collect();
                all.sort_unstable_by_key(|(k, _)| match k {
                    Look::Int(n) => *n,
                    Look::Bytes(_) => unreachable!(),
                });
                let expected = model.iter().map(|(k, v)| (Look::Int(*k), *v));
                assert!(all.into_iter().eq(expected), "round {round}, step {step}");
            }
            assert_eq!(table.len(), model.len());
            for n in [n, at, draw(200)] {
                let found = table.get(Look::Int(n)).map(Value::num);
                assert_eq!(
                    found,
                    model.get(&n).copied(),
                    "round {round}, step {step}, {n}"
                );
            }
            if let Some(run) = table.run() {
                assert!(run.eq(model.keys().copied()));
            }
        }
    }
}

/// An element far from the others that comes and goes must not cost more with more elements.
#[test]
fn a_row_gives_up_when_it_is_mostly_free() {
    let mut table = Table::default();
    for n in 0..1000 {
        table.insert(Look::Int(n), Value::Num(0.));
    }
    assert_eq!(table.row.len(), 1000);
    table.insert(Look::Int(3000), Value::Num(0.));
    assert_eq!(table.row.len(), 1000);
    for n in 1..999 {
        table.remove(Look::Int(n));
    }
    assert!(table.row.len() < 64);
    assert_eq!(table.len(), 3);
    // Integers in any order get a row once there are enough of them.
    let mut table = Table::default();
    for n in 0..1000 {
        table.insert(Look::Int(n * 389 % 1000), Value::Num(0.));
    }
    assert_eq!((table.row.len(), table.loose), (1000, 0));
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
fn a_short_subscript_keeps_its_bytes() {
    let text = b"the bytes of a subscript";
    for n in 0..=INLINE {
        let mut whole = [0; INLINE];
        whole[..n].copy_from_slice(&text[..n]);
        assert_eq!(placed(&text[..n]), whole);
        assert_eq!(
            Look::Bytes(&text[..n]).key().value().bytes(),
            Some(&text[..n])
        );
    }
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
