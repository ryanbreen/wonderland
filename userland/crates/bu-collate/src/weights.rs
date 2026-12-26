//! The order of text in a language, by the weights that the locale has for it.
//!
//! An element of a text is a character, or a sequence of them that sorts as
//! one. It has weights at each of some levels: the letter first, then its
//! accents, then its case, and last what is no letter. Two texts compare by all
//! their weights at the first level, then by all at the second, and so on.
//! The layout is described in `localedef/src/collate.rs`, which writes it, and
//! that of our own order for systems without such files in `own.rs`.
use crate::own::Own;
use bu_nls::format::File;
use bu_nls::{Order, Reader, Variables};
use std::cmp::Ordering;
use std::ops::Range;

/// Weights at a level compare from the end of the text.
const BACKWARD: u8 = 2;
/// Weights at a level compare with the count of the elements without one
/// before them.
const POSITION: u8 = 4;
/// The most bytes that `Weights::primary` gives. Longer texts often differ
/// before that, and most of those that do not are equal for long.
pub const PRIMARY: usize = 24;
pub const PRIMARY_ROOM: usize = PRIMARY + 4;

/// The weight of a byte at the first level, where it is short.
#[derive(Clone, Copy, Default)]
struct Short {
    bytes: [u8; 4],
    len: u8,
    /// Whether the byte has none, whatever follows it.
    is_none: bool,
}

// A program has one of these at a time, and it does not move.
#[expect(clippy::large_enum_variant)]
enum Source {
    Compiled(File),
    Own(Own),
}

/// A text, and how many bytes were read of it.
#[derive(Clone)]
struct Counted<I>(I, usize);

impl<I: Iterator<Item = u8>> Iterator for Counted<I> {
    type Item = u8;

    #[inline]
    fn next(&mut self) -> Option<u8> {
        let b = self.0.next()?;
        self.1 += 1;
        Some(b)
    }
}

pub struct Weights {
    source: Source,
    levels: usize,
    /// The element that each byte is, or the negative place of a list of
    /// those that it starts. In our own order, that can be any place.
    first: Vec<u32>,
    short: Vec<Short>,
    /// Whether what follows a byte compares as if the text started there. That
    /// is so where it is all of an element that has weights at every level,
    /// and none that count from the end.
    fresh: Vec<bool>,
    /// The levels at which an element has the rule, as bits.
    backward: u32,
    position: u32,
}

/// The levels of our own order that weights decide.
const OWN_LEVELS: usize = 4;

/// The parts of the file.
const RULES: usize = 1;
const TABLE: usize = 2;
const WEIGHTS: usize = 3;
const LISTS: usize = 4;
const INDIRECT: usize = 5;

/// The weight at a level where those of each one follow their length.
#[inline]
pub(crate) fn counted(mut rest: &[u8], level: usize) -> &[u8] {
    for _ in 0..level {
        let Some((&len, after)) = rest.split_first() else {
            return &[];
        };
        rest = after.get(usize::from(len)..).unwrap_or(&[]);
    }
    let Some((&len, after)) = rest.split_first() else {
        return &[];
    };
    after.get(..usize::from(len)).unwrap_or(&[])
}

impl Weights {
    fn new(source: Source) -> Option<Self> {
        let (levels, first) = match &source {
            Source::Compiled(file) => {
                (file.word(0) as usize, file.words(TABLE).take(256).collect())
            }
            Source::Own(own) => (OWN_LEVELS, own.first()),
        };
        // Without levels, the bytes decide.
        if levels == 0 || levels > 32 || first.len() != 256 {
            return None;
        }
        let mut new = Self {
            source,
            levels,
            first,
            short: Vec::new(),
            fresh: Vec::new(),
            backward: 0,
            position: 0,
        };
        let sets = match &new.source {
            Source::Compiled(file) => {
                let single = new.first.iter().filter(|&&element| element >> 31 == 0);
                let last = single.map(|&element| new.set(element)).max();
                // The most that the file can have.
                let table = file.from(TABLE).len();
                let rules = file.from(RULES).len().saturating_sub(table);
                let most = (rules / levels).min(127);
                last.map_or(0, |last| last + 1).max(most)
            }
            Source::Own(_) => 1,
        };
        for set in 0..sets {
            for level in 0..levels {
                let rule = new.rule((set as u32) << 24, level);
                new.backward |= u32::from(rule & BACKWARD != 0) << level;
                new.position |= u32::from(rule & POSITION != 0) << level;
            }
        }
        new.short = (0..256).map(|b| new.shorten(b)).collect();
        new.fresh = (0..256).map(|b| new.is_fresh(b)).collect();
        Some(new)
    }

    fn set(&self, element: u32) -> usize {
        (element >> 24 & 0x7f) as usize
    }

    fn rule(&self, element: u32, level: usize) -> u8 {
        match &self.source {
            Source::Compiled(file) => {
                let at = self.set(element) * self.levels + level;
                file.from(RULES).get(at).copied().unwrap_or(0)
            }
            // Only accents can count from the end.
            Source::Own(own) => BACKWARD * u8::from(own.is_backward && level == 1),
        }
    }

    fn is_fresh(&self, b: usize) -> bool {
        let element = self.first[b];
        let is_plain = |level| {
            !self.weight(element, level).is_empty() && self.rule(element, level) & BACKWARD == 0
        };
        b != 0 && element >> 31 == 0 && (0..self.levels).all(is_plain)
    }

    /// What `short` has for a byte: nothing if it can start a sequence, or if
    /// the first level has rules that are not simple.
    fn shorten(&self, b: usize) -> Short {
        let element = self.first[b];
        let simple = (self.backward | self.position) & 1 == 0;
        let mut short = Short::default();
        if let Source::Own(own) = &self.source {
            // The marks that go with it have no weight there either.
            short.is_none = own.is_mark_of_ascii(b);
        }
        if b == 0 || element >> 31 != 0 || !simple {
            return short;
        }
        let weight = self.weight(element, 0);
        short.is_none = weight.is_empty();
        if let Some(room) = short.bytes.get_mut(..weight.len()) {
            room.copy_from_slice(weight);
            short.len = weight.len() as u8;
        }
        short
    }

    /// The weights of an element at a level, as bytes that compare as they do.
    #[inline]
    fn weight(&self, element: u32, level: usize) -> &[u8] {
        match &self.source {
            Source::Compiled(file) => {
                let rest = file.from(WEIGHTS).get((element & 0xff_ffff) as usize..);
                counted(rest.unwrap_or(&[]), level)
            }
            Source::Own(own) => own.weight(element, level),
        }
    }

    /// The next part of a weight at a level, for the elements whose weights are in
    /// parts. `left` says which one that is, and has none at the end.
    fn next_part(&self, left: &mut (u32, u32), level: usize) -> &[u8] {
        let (element, n) = *left;
        let part = match &self.source {
            Source::Own(own) if element >> 31 != 0 => own.part(element, level, n),
            _ => None,
        };
        *left = part.map_or((0, 0), |_| (element, n + 1));
        part.unwrap_or(&[])
    }

    /// The element at the front of a text, which starts with `first` and goes
    /// on with `rest`. What starts no element is one for each byte.
    #[inline]
    fn element(&self, first: u8, rest: &mut (impl Iterator<Item = u8> + Clone)) -> u32 {
        let slot = self.first[usize::from(first)];
        if slot >> 31 == 0 {
            return slot;
        }
        match &self.source {
            Source::Compiled(file) => {
                Self::listed(file, slot.wrapping_neg() as usize, rest).unwrap_or(0)
            }
            Source::Own(own) => own.element(first, rest),
        }
    }

    /// Look through a list of sequences, the longest first.
    fn listed(
        file: &File,
        at: usize,
        rest: &mut (impl Iterator<Item = u8> + Clone),
    ) -> Option<u32> {
        let mut entry = file.from(LISTS).get(at..)?;
        // No longer sequence is in any locale.
        let mut ahead = [0; 32];
        let mut length = 0;
        let mut text = rest.clone();
        loop {
            let index = file.order(*entry.first_chunk()?);
            let len = usize::from(*entry.get(4)?);
            let keys = entry.get(5..)?;
            while length < len.min(ahead.len()) {
                let Some(b) = text.next() else { break };
                ahead[length] = b;
                length += 1;
            }
            let own = ahead[..length].get(..len);
            let (found, size) = if index >> 31 == 0 {
                ((own == Some(keys.get(..len)?)).then_some(0), len)
            } else {
                // The keys from this one to that one, which only their last
                // bytes tell apart.
                let (from, to) = (keys.get(..len)?, keys.get(len..2 * len)?);
                let place = own.and_then(|own| {
                    let ((last, start), (low, same)) = (own.split_last()?, from.split_last()?);
                    let is_in = start == same && (low..=to.last()?).contains(&last);
                    is_in.then(|| usize::from(last - low))
                });
                (place, 2 * len)
            };
            if let Some(place) = found {
                if len != 0 {
                    rest.nth(len - 1);
                }
                if index >> 31 == 0 {
                    return Some(index);
                }
                let place = index.wrapping_neg() as usize + place;
                return file.word_at(INDIRECT, place);
            }
            entry = entry.get((5 + size).next_multiple_of(4)..)?;
        }
    }

    /// Append the weights of a text at the first level, up to a NUL, but only
    /// `PRIMARY` bytes of them. Texts whose weights differ are in the order of
    /// those. It is faster with room for `PRIMARY_ROOM` bytes.
    pub fn primary(&self, text: impl Iterator<Item = u8> + Clone, key: &mut Vec<u8>) {
        let mut rest = text;
        if (self.backward | self.position) & 1 != 0 {
            let mut level = Level::new(self, 0, rest);
            key.extend(std::iter::from_fn(|| level.next()).take(PRIMARY));
            return;
        }
        // The last weight can need more room.
        let mut ready = [0; PRIMARY_ROOM];
        let mut len = 0;
        while len < PRIMARY {
            let Some(b) = rest.next().filter(|&b| b != 0) else {
                break;
            };
            let short = self.short[usize::from(b)];
            if short.len != 0 {
                ready[len..len + 4].copy_from_slice(&short.bytes);
                len += usize::from(short.len);
                continue;
            }
            if short.is_none {
                continue;
            }
            let element = self.element(b, &mut rest);
            let mut left = (element, 0);
            let mut weight = self.weight(element, 0);
            loop {
                let size = weight.len().min(PRIMARY - len);
                ready[len..len + size].copy_from_slice(&weight[..size]);
                len += size;
                if left.0 >> 31 == 0 {
                    break;
                }
                weight = self.next_part(&mut left, 0);
            }
        }
        let len = len.min(PRIMARY);
        if key.capacity() - key.len() < PRIMARY_ROOM {
            return key.extend_from_slice(&ready[..len]);
        }
        // To copy a fixed number of bytes is faster.
        let start = key.len();
        key.extend_from_slice(&ready);
        key.truncate(start + len);
    }

    /// Compare two texts. This takes no memory. What a NUL separates compares
    /// one part after the other.
    pub fn compare<I: Iterator<Item = u8> + Clone>(&self, a: I, b: I) -> Ordering {
        self.compare_from(a, b, 0)
    }

    /// The same for two texts in memory.
    pub fn compare_texts(&self, a: &[u8], b: &[u8]) -> Ordering {
        self.compare(a.iter().copied(), b.iter().copied())
    }

    /// The same for two texts whose keys of `primary` are equal, and have this
    /// length.
    pub fn compare_rest<I: Iterator<Item = u8> + Clone>(&self, a: I, b: I, key: usize) -> Ordering {
        self.compare_from(a, b, usize::from(key < PRIMARY))
    }

    fn compare_from<I: Iterator<Item = u8> + Clone>(
        &self,
        mut a: I,
        mut b: I,
        mut level: usize,
    ) -> Ordering {
        loop {
            // The texts that are compared at each level are long, and most of
            // them start alike.
            let (mut x, mut y) = (a.clone(), b.clone());
            loop {
                match (x.next(), y.next()) {
                    (None, None) => return Ordering::Equal,
                    (Some(c), Some(d)) if c == d => {
                        if self.fresh[usize::from(c)] {
                            (a, b) = (x.clone(), y.clone());
                        } else if c == 0 {
                            (a, b) = (x.clone(), y.clone());
                            level = 0;
                        } else if self.first[usize::from(c)] >> 31 != 0 {
                            // What follows can decide which element this is.
                            let mut after = Counted(x.clone(), 0);
                            let mut other = Counted(y.clone(), 0);
                            let element = self.element(c, &mut after);
                            if element != self.element(c, &mut other) {
                                break;
                            }
                            // In our own order, other bytes with the same weights
                            // are a difference too, which `part` has to see.
                            if matches!(self.source, Source::Own(_))
                                && (after.1 != other.1 || !x.take(after.1).eq(y.take(other.1)))
                            {
                                break;
                            }
                            (x, y) = (after.0, other.0);
                        }
                    }
                    _ => break,
                }
            }
            let order = self.part(&a, &b, std::mem::take(&mut level));
            if !order.is_eq() {
                return order;
            }
            // The end of a text, or a NUL.
            match (a.find(|&b| b == 0), b.find(|&b| b == 0)) {
                (Some(_), Some(_)) => {}
                (x, y) => return x.cmp(&y),
            }
        }
    }

    /// Compare the parts of two texts before a NUL, from a level on.
    fn part<I: Iterator<Item = u8> + Clone>(&self, a: &I, b: &I, from: usize) -> Ordering {
        self.levels(a, b, from..self.levels)
            .then_with(|| match self.source {
                Source::Compiled(_) => Ordering::Equal,
                // The last level is the text itself.
                Source::Own(_) => {
                    let (a, b) = (a.clone(), b.clone());
                    a.take_while(|&b| b != 0).cmp(b.take_while(|&b| b != 0))
                }
            })
    }

    fn levels<I: Iterator<Item = u8> + Clone>(
        &self,
        a: &I,
        b: &I,
        levels: Range<usize>,
    ) -> Ordering {
        for level in levels {
            let order = if (self.backward | self.position) >> level & 1 == 0 {
                self.simple(level, a.clone(), b.clone())
            } else {
                let mut a = Level::new(self, level, a.clone());
                let mut b = Level::new(self, level, b.clone());
                loop {
                    let (x, y) = (a.next(), b.next());
                    if x != y || x.is_none() {
                        // The end comes before every weight.
                        break x.cmp(&y);
                    }
                }
            };
            if !order.is_eq() {
                return order;
            }
        }
        Ordering::Equal
    }

    /// Compare at a level whose weights are in the order of the text.
    fn simple<I: Iterator<Item = u8> + Clone>(&self, level: usize, a: I, b: I) -> Ordering {
        let next = |(text, left): &mut (I, (u32, u32))| -> &[u8] {
            loop {
                if left.0 >> 31 != 0 {
                    let weight = self.next_part(left, level);
                    if !weight.is_empty() {
                        return weight;
                    }
                }
                let Some(element) = read(self, text) else {
                    return &[];
                };
                *left = (element, 0);
                let weight = self.weight(element, level);
                if !weight.is_empty() {
                    return weight;
                }
            }
        };
        let (mut a, mut b) = ((a, (0, 0)), (b, (0, 0)));
        let (mut x, mut y): (&[u8], &[u8]) = (&[], &[]);
        loop {
            if x.is_empty() {
                x = next(&mut a);
            }
            if y.is_empty() {
                y = next(&mut b);
            }
            // One weight can be longer than another that it starts with.
            let size = x.len().min(y.len());
            let order = x[..size].cmp(&y[..size]);
            if size == 0 || !order.is_eq() {
                return order.then(x.len().cmp(&y.len()));
            }
            (x, y) = (&x[size..], &y[size..]);
        }
    }

    /// Give all that the order of a text depends on. With the system's table these are the
    /// bytes of strxfrm(3) and its NUL: a 1 stands between two levels, but not before a
    /// last one that is empty.
    pub fn each(&self, mut text: impl Iterator<Item = u8> + Clone, mut give: impl FnMut(u8)) {
        loop {
            let levels = match text.clone().next() {
                None | Some(0) => 0,
                Some(_) => self.levels,
            };
            for number in 0..levels {
                let mut level = Level::new(self, number, text.clone());
                level.is_whole = true;
                let mut next = level.next();
                if number > 0 && (next.is_some() || number + 1 < self.levels) {
                    give(1);
                }
                while let Some(b) = next {
                    give(b);
                    next = level.next();
                }
            }
            give(0);
            if let Source::Own(_) = self.source {
                text.clone().take_while(|&b| b != 0).for_each(&mut give);
                give(0);
            }
            if !text.any(|b| b == 0) {
                return;
            }
        }
    }
}

/// How many elements of a run are held at a time.
const HELD: usize = 32;
/// The places in a long run that are kept, so that it is not read from its
/// start each time. They take no memory from the heap: `sort` compares while
/// its output replaces an input, and could not go on without that memory.
const KEPT: usize = 8;

/// The weights of a text at one level, a byte at a time.
struct Level<'a, I> {
    of: &'a Weights,
    level: usize,
    text: I,
    /// What is left of the weight of an element, or of the part of it that this
    /// is, and the parts that are to come.
    weight: &'a [u8],
    left_of: (u32, u32),
    /// The number before a weight, and what is left of it.
    count: ([u8; 6], usize),
    /// The elements without a weight since the last one.
    ignored: u32,
    /// A run of elements that count from its end: where it starts, how many
    /// of them are still to come, and some of them.
    run: Option<I>,
    left: usize,
    /// The elements without a weight just before, and whether a run ended
    /// just before.
    empty: usize,
    follows: bool,
    /// Whether a run is all given, as strxfrm(3) does and strcoll(3) does not.
    is_whole: bool,
    held: [u32; HELD],
    ready: usize,
    /// In a long run, places before the elements that are held.
    kept: Option<[I; KEPT]>,
}

/// The next element of a text, up to a NUL.
#[inline]
fn read(of: &Weights, text: &mut (impl Iterator<Item = u8> + Clone)) -> Option<u32> {
    let b = text.next().filter(|&b| b != 0)?;
    Some(of.element(b, text))
}

impl<'a, I: Iterator<Item = u8> + Clone> Level<'a, I> {
    fn new(of: &'a Weights, level: usize, text: I) -> Self {
        Self {
            of,
            level,
            text,
            weight: &[],
            left_of: (0, 0),
            count: ([0; 6], 0),
            ignored: 0,
            run: None,
            left: 0,
            empty: 0,
            follows: false,
            is_whole: false,
            held: [0; HELD],
            ready: 0,
            kept: None,
        }
    }

    fn is_backward(&self, element: u32) -> bool {
        self.of.rule(element, self.level) & BACKWARD != 0
    }

    fn element(&mut self) -> Option<u32> {
        if self.of.backward >> self.level & 1 == 0 {
            return read(self.of, &mut self.text);
        }
        if self.ready == 0 && self.left == 0 {
            let start = self.text.clone();
            let element = read(self.of, &mut self.text)?;
            if !self.is_backward(element) {
                let is_empty = self.of.weight(element, self.level).is_empty();
                self.empty = match is_empty && !self.follows {
                    true => self.empty.saturating_add(1),
                    false => 0,
                };
                self.follows = false;
                return Some(element);
            }
            let (mut last, mut count) = (element, 1);
            let next = loop {
                let mut text = self.text.clone();
                match read(self.of, &mut text) {
                    Some(element) if self.is_backward(element) => {
                        self.text = text;
                        last = element;
                        count += 1;
                    }
                    next => break next,
                }
            };
            // The original takes the last element, and then goes back over too
            // many: over one more where the text goes on, and over one more for
            // each element without a weight before the run, but for one that
            // itself follows a run. In many locales digits, marks, and accents
            // are such runs, so this puts `11a` before `1=1a`.
            let skipped = match self.is_whole {
                true => 0,
                false => usize::from(next.is_some()).saturating_add(self.empty),
            };
            self.empty = 0;
            self.follows = true;
            self.run = Some(start);
            self.left = (count - 1_usize).saturating_sub(skipped);
            self.kept = None;
            return Some(last);
        }
        if self.ready == 0 {
            // Read the run again up to its last elements that are to come.
            let from = (self.left - 1) / HELD * HELD;
            let mut text = self.place(from)?;
            for _ in from..self.left {
                self.held[self.ready] = read(self.of, &mut text)?;
                self.ready += 1;
            }
            self.left = from;
        }
        self.ready -= 1;
        Some(self.held[self.ready])
    }

    /// The text from an element of the run on. In a long run, this is asked
    /// for each multiple of `HELD`, the last first.
    fn place(&mut self, from: usize) -> Option<I> {
        let mut text = self.run.clone()?;
        if from == 0 {
            return Some(text);
        }
        let is_first = self.kept.is_none();
        let start = || std::array::from_fn(|_| text.clone());
        let kept = self.kept.get_or_insert_with(start);
        let mut at = 0;
        // Each is at a multiple of four times the step of the one before.
        for (n, kept) in kept.iter_mut().enumerate().rev() {
            let step = HELD << (2 * n + 2);
            let to = from / step * step;
            if is_first || (from + HELD) / step != from / step {
                for _ in at..to {
                    read(self.of, &mut text)?;
                }
                *kept = text.clone();
            } else {
                text = kept.clone();
            }
            at = to;
        }
        for _ in at..from {
            read(self.of, &mut text)?;
        }
        Some(text)
    }

    /// The next byte of the weights, or nothing at the end of the text.
    #[inline]
    fn next(&mut self) -> Option<u8> {
        loop {
            if self.count.1 != 0 {
                self.count.1 -= 1;
                return Some(self.count.0[self.count.1]);
            }
            if let Some((&b, rest)) = self.weight.split_first() {
                self.weight = rest;
                return Some(b);
            }
            if self.left_of.0 >> 31 != 0 {
                self.weight = self.of.next_part(&mut self.left_of, self.level);
                continue;
            }
            let element = self.element()?;
            self.left_of = (element, 0);
            self.weight = self.of.weight(element, self.level);
            if self.of.position >> self.level & 1 != 0
                && self.of.rule(element, self.level) & POSITION != 0
            {
                if self.weight.is_empty() {
                    self.ignored = self.ignored.saturating_add(1);
                } else {
                    self.count = number(std::mem::take(&mut self.ignored));
                }
            }
        }
    }
}

/// A number and one more as bytes that compare as it does, the last first, and how many.
/// They are those of a character with that number in UTF-8, as strxfrm(3) has them.
fn number(n: u32) -> ([u8; 6], usize) {
    let mut left = n.saturating_add(1).min(0x7fff_ffff);
    let mut bytes = [0; 6];
    if left < 0x80 {
        bytes[0] = left as u8;
        return (bytes, 1);
    }
    let mut len = 0;
    while left >= 0x40 >> len {
        bytes[len] = 0x80 | (left & 0x3f) as u8;
        left >>= 6;
        len += 1;
    }
    bytes[len] = (0xff00_u32 >> (len + 1)) as u8 | left as u8;
    (bytes, len + 1)
}

/// How texts are ordered: by the weights of a locale, or by their bytes.
#[derive(Default)]
pub struct Collation(Option<Weights>);

impl Collation {
    /// That of LC_COLLATE in the environment.
    pub fn current() -> Self {
        Self::of(&|key| std::env::var_os(key), Reader::Program)
    }

    /// That of the locale in these variables.
    pub fn of(get: &Variables, reader: Reader) -> Self {
        let source = match bu_nls::order(get, reader) {
            Some(Order::Weights(file)) => Some(Source::Compiled(file)),
            Some(Order::Language(name)) => Own::load(&name).map(Source::Own),
            None => None,
        };
        Self(source.and_then(Weights::new))
    }

    /// Nothing where the bytes decide.
    pub fn weights(&self) -> Option<&Weights> {
        self.0.as_ref()
    }

    /// Compare two texts. Those that no weight tells apart are equal.
    #[inline]
    pub fn compare(&self, a: &[u8], b: &[u8]) -> Ordering {
        match &self.0 {
            None => crate::bytes(a, b),
            Some(weights) => weights.compare_texts(a, b),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Collation;
    use bu_nls::Reader;
    use std::cmp::Ordering::{self, Equal, Greater, Less};
    use std::collections::HashMap;
    use std::{env, fs, path::PathBuf, process};

    /// The small locale of the suites, as Debian's localedef compiled it.
    fn compiled() -> Vec<u8> {
        let fixture = include_str!("../../../sort/suite/fixtures/collate.json");
        let (_, hex) = fixture.split_once(r#""hex": ""#).unwrap();
        let hex = hex.split('"').next().unwrap().as_bytes();
        let digit = |b: u8| char::from(b).to_digit(16).unwrap() as u8;
        let bytes = hex
            .chunks(2)
            .map(|pair| digit(pair[0]) << 4 | digit(pair[1]));
        bytes.collect()
    }

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path = env::temp_dir().join(format!("bu-collate-{}-{name}", process::id()));
            fs::create_dir_all(path.join("xx_YY")).unwrap();
            Self(path)
        }

        fn load(&self, data: &[u8]) -> Collation {
            fs::write(self.0.join("xx_YY/LC_COLLATE"), data).unwrap();
            let get = |key: &str| match key {
                "LOCPATH" => Some(self.0.clone().into()),
                "LC_COLLATE" => Some("xx_YY".into()),
                _ => None,
            };
            Collation::of(&get, Reader::Program)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn text_is_in_the_order_of_a_language() {
        let scratch = Scratch::new("order");
        let collation = scratch.load(&compiled());
        let compare = |a: &str, b: &str| -> Ordering {
            let order = collation.compare(a.as_bytes(), b.as_bytes());
            assert_eq!(
                collation.compare(b.as_bytes(), a.as_bytes()),
                order.reverse()
            );
            let key = |s: &str| {
                let mut key = Vec::new();
                collation.weights().unwrap().primary(s.bytes(), &mut key);
                key
            };
            // The first level never says something else.
            assert!([Equal, order].contains(&key(a).cmp(&key(b))), "{a} {b}");
            order
        };
        // Letters, then accents, then case, and then what is no letter.
        for (a, b) in [
            ("a", "b"),
            ("ab", "é"),
            ("e", "é"),
            ("éa", "eb"),
            ("e", "E"),
            ("E", "é"),
            ("ab", "a-b"),
            ("a-b", "ac"),
            // Two letters that are one.
            ("cz", "ch"),
            ("ch", "d"),
            // What a NUL separates compares one part after the other.
            ("a", "a\0"),
            ("a\0b", "ab"),
            ("a\0e", "a\0é"),
        ] {
            assert_eq!(compare(a, b), Less, "{a:?} {b:?}");
        }
        assert_eq!(compare("á", "â"), Equal);
        assert_eq!(compare("dá", "dâ"), Equal);
        // Bytes that are no text have an order too.
        let order = collation.compare(b"a\xff", b"a\xfe\xff");
        assert_eq!(collation.compare(b"a\xfe\xff", b"a\xff"), order.reverse());
    }

    /// What strxfrm(3) of Debian 13 gives for this locale, with its NUL.
    #[test]
    fn all_that_the_order_depends_on_is_as_strxfrm_gives_it() {
        let scratch = Scratch::new("each");
        let collation = scratch.load(&compiled());
        let each = |text: &str| {
            let mut key = Vec::new();
            let give = |b| key.push(b);
            collation.weights().unwrap().each(text.bytes(), give);
            key
        };
        assert_eq!(each("a"), [6, 1, 2, 1, 2, 0]);
        assert_eq!(each("-"), [1, 1, 1, 1, 3, 0]);
        let both = [6, 7, 1, 2, 2, 1, 2, 2, 1, 2, 3, 0];
        assert_eq!(each("a-b"), both);
        assert_eq!(each("--a"), [6, 1, 2, 1, 2, 1, 1, 3, 1, 3, 0]);
        assert_eq!(each("a-b\0\0-"), [&both[..], &[0, 1, 1, 1, 1, 3, 0]].concat());
        // The count of what has no weight is a character.
        let long = each(&("a".repeat(2047) + "-"));
        assert!(long.ends_with(&[1, 0xe0, 0xa0, 0x80, 3, 0]), "{long:?}");
    }

    #[test]
    fn accents_of_a_long_run_compare_from_its_end() {
        let scratch = Scratch::new("run");
        let collation = scratch.load(&compiled());
        // More than are held at a time, in a run of each kind.
        for count in [3, 31, 32, 33, 64, 2000, 100_000] {
            let run = |first: &str, last: &str| {
                let middle = "\u{308}".repeat(count);
                format!("a{first}{middle}{last}").into_bytes()
            };
            let (acute, grave) = ("\u{301}", "\u{300}");
            let compare = |a: &[u8], b: &[u8]| collation.compare(a, b);
            assert_eq!(compare(&run(acute, grave), &run(grave, acute)), Greater);
            assert_eq!(compare(&run(acute, acute), &run(grave, acute)), Less);
        }
        // Of two places that differ, the last one decides.
        for last in (3..5000).step_by(71) {
            let run = |first: &str, second: &str| {
                let mut marks = vec!["\u{308}"; 5000];
                (marks[last / 2], marks[last]) = (first, second);
                format!("a{}", marks.concat()).into_bytes()
            };
            let (a, b) = (run("\u{301}", "\u{300}"), run("\u{300}", "\u{301}"));
            assert_eq!(collation.compare(&a, &b), Greater, "{last}");
        }
    }

    /// A damaged file can give any order, but it ends no program.
    #[test]
    fn a_damaged_file_does_no_harm() {
        let scratch = Scratch::new("damage");
        let whole = compiled();
        let texts = [
            "a-b",
            "chÄ1\u{301}\u{300}",
            "é\u{ff}ch",
            "1-1-1",
            "\u{308}1a",
        ];
        let try_all = |data: &[u8]| {
            let collation = scratch.load(data);
            for a in texts {
                for b in texts {
                    collation.compare(a.as_bytes(), b.as_bytes());
                }
                if let Some(weights) = collation.weights() {
                    weights.primary(a.bytes(), &mut Vec::new());
                }
            }
        };
        for len in (0..whole.len()).step_by(97) {
            try_all(&whole[..len]);
        }
        // Every byte starts a list whose sequence goes on after the end of what
        // is read: the first six parts, and the last one.
        let word = |at: usize| u32::from_le_bytes(whole[at..at + 4].try_into().unwrap());
        let part = |n: usize| word(8 + 4 * n) as usize;
        for len in [1, 2, 3, 32, 255] {
            let mut data = whole.clone();
            let list = part(6) - part(super::LISTS) + data.len() - part(18);
            let list = list as u32;
            data.extend([0, 0, 0, 0, len]);
            for b in 1..256 {
                let at = part(super::TABLE) + 4 * b;
                data[at..at + 4].copy_from_slice(&list.wrapping_neg().to_le_bytes());
            }
            try_all(&data);
        }
        let mut state = 1_u32;
        let mut next = |below: usize| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (state >> 8) as usize % below
        };
        for _ in 0..3000 {
            let mut data = whole.clone();
            for _ in 0..8 {
                // The first parts decide the most.
                let below = [100, 1200, data.len()][next(3)];
                data[next(below)] = [0, 1, 0x7f, 0x80, 0xff][next(5)];
            }
            try_all(&data);
        }
    }

    const DATA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data");

    /// Our own order for a language, from a file with these bytes.
    fn own_of(scratch: &Scratch, data: &[u8], name: &str) -> Option<super::Weights> {
        let path = scratch.0.join("orders");
        fs::write(&path, data).unwrap();
        let mut file = fs::File::open(path).unwrap();
        let own = super::Own::read(&mut file, name.as_ref())?;
        super::Weights::new(super::Source::Own(own))
    }

    /// The test of UTS 10 has texts in their order. Its fourth level is not ours,
    /// which has the order that Debian gives to spaces and punctuation.
    #[test]
    fn our_own_order_passes_the_test_of_unicode() {
        let scratch = Scratch::new("unicode");
        let orders = fs::read(format!("{DATA}/collation/orders")).unwrap();
        let weights = own_of(&scratch, &orders, "en_US.UTF-8").unwrap();
        let character = |code: &str| char::from_u32(u32::from_str_radix(code, 16).unwrap());

        // The classes of the marks, and what whole characters are made of.
        let database = fs::read_to_string(format!("{DATA}/unicode/UnicodeData.txt")).unwrap();
        let (mut classes, mut parts) = (HashMap::new(), HashMap::new());
        for line in database.lines() {
            let fields: Vec<&str> = line.split(';').collect();
            let c = character(fields[0]);
            classes.insert(c, fields[3].parse::<u8>().unwrap());
            if !fields[5].is_empty() && !fields[5].starts_with('<') {
                let made_of: Vec<_> = fields[5].split(' ').map(character).collect();
                parts.insert(c, made_of);
            }
        }
        let class = |c| classes.get(&c).copied().unwrap_or(0);
        // Weights are not looked for past other marks, and marks are not put in the
        // order of their classes.
        let is_in_order = |text: &str| {
            let mut last = 0;
            text.chars().map(Some).all(|c| {
                let (mut first, mut end) = (c, c);
                while let Some(made_of) = parts.get(&first) {
                    first = made_of[0];
                }
                while let Some(made_of) = parts.get(&end) {
                    end = made_of[made_of.len() - 1];
                }
                let is_in_order = class(first) == 0 || last <= class(first);
                last = class(end);
                is_in_order
            })
        };
        let has_mark_between = |text: &str| text.contains(['\u{334}', '\u{591}', '\u{1d165}']);

        let test = format!("{DATA}/collation/CollationTest_SHIFTED_SHORT.txt");
        let test = fs::read_to_string(test).unwrap();
        let mut before = String::new();
        let mut count = 0;
        for line in test.lines().filter(|line| !line.starts_with('#')) {
            // Half of a pair is no character, and a NUL ends a text.
            let text: Option<String> = line.split_whitespace().map(character).collect();
            let Some(text) = text.filter(|text| !text.contains('\0') && is_in_order(text)) else {
                continue;
            };
            let order = weights.levels(&before.bytes(), &text.bytes(), 0..3);
            if order.is_gt() {
                assert!(
                    has_mark_between(&before) || has_mark_between(&text),
                    "{line}"
                );
                continue;
            }
            count += 1;
            before = text;
        }
        assert!(count > 220_000, "{count}");
    }

    #[test]
    fn our_own_order_has_the_rules_of_languages() {
        let scratch = Scratch::new("languages");
        let orders = fs::read(format!("{DATA}/collation/orders")).unwrap();
        for (name, words) in [
            ("en_US.UTF-8", "- _ 1 a A á -ab a-b ab b z α я 가 一"),
            ("sv_SE.UTF-8", "a z å ä ö"),
            ("da_DK.UTF-8", "A a B z Æ æ Ø ø Å å aa"),
            ("cs_CZ.UTF-8", "a c č h ch Ch CH i z 1 9 α"),
            ("es_ES.UTF-8", "n nz ñ o"),
            ("hu_HU.UTF-8", "c cz cs ccs csz d"),
            ("bg_BG.UTF-8", "1 а б я a z"),
            ("uk_UA.UTF-8", "1 г ґ д і ї й a z"),
            ("zh_CN.UTF-8", "1 阿 中 重 a z"),
            ("zh_TW.UTF-8", "1 a z 一 丁 中 乙"),
            ("ko_KR.UTF-8", "a 가 하 佳 河"),
            ("ja_JP.UTF-8", "a あ い 亜 一"),
            ("sr_RS.UTF-8@latin", "c č ć d dž đ e"),
            // The accents count from the end in Canada.
            ("fr_FR.UTF-8", "cote coté côte côté"),
            ("fr_CA.UTF-8", "cote côte coté côté"),
        ] {
            let weights = own_of(&scratch, &orders, name).unwrap();
            let words: Vec<&str> = words.split(' ').collect();
            for (n, a) in words.iter().enumerate() {
                for (m, b) in words.iter().enumerate() {
                    let order = weights.compare_texts(a.as_bytes(), b.as_bytes());
                    assert_eq!(order, n.cmp(&m), "{name}: {a} {b}");
                    let key = |s: &str| {
                        let mut key = Vec::new();
                        weights.primary(s.bytes(), &mut key);
                        key
                    };
                    assert!([Equal, order].contains(&key(a).cmp(&key(b))), "{a} {b}");
                }
            }
        }
        // An accent can be a character of its own, in every language.
        for name in ["en_US.UTF-8", "sv_SE.UTF-8", "fr_CA.UTF-8", "vi_VN.UTF-8"] {
            let weights = own_of(&scratch, &orders, name).unwrap();
            for (whole, parts) in [
                ("ä", "a\u{308}"),
                ("ấ", "â\u{301}"),
                ("가", "\u{1100}\u{1161}"),
            ] {
                let order = weights.levels(&whole.bytes(), &parts.bytes(), 0..4);
                assert_eq!(order, Equal, "{name}: {whole}");
                assert_ne!(
                    weights.compare_texts(whole.as_bytes(), parts.as_bytes()),
                    Equal
                );
            }
        }
    }

    /// Texts with the same weights are in the order of their bytes, also where the
    /// marks after a space or punctuation go with it.
    #[test]
    fn only_the_same_text_is_equal_in_our_own_order() {
        let scratch = Scratch::new("equal");
        let orders = fs::read(format!("{DATA}/collation/orders")).unwrap();
        // The hearts of text and of a picture, two forms of one character, and
        // what no language has a weight for.
        let parts: [&[u8]; 16] = [
            b"",
            b"a",
            b"B",
            b"-",
            b".",
            b" ",
            b"\0",
            b"\x01",
            b"\xff",
            b"\xfe",
            "\u{2764}".as_bytes(),
            "\u{fe0f}".as_bytes(),
            "\u{200b}".as_bytes(),
            "\u{301}".as_bytes(),
            "\u{f914}".as_bytes(),
            "\u{f95c}".as_bytes(),
        ];
        let pairs = parts.iter().flat_map(|a| parts.map(|b| [a, b].concat()));
        let mut texts: Vec<_> = pairs
            .flat_map(|pair| [&b""[..], b"b NY"].map(|end| [b"I ", &pair[..], end].concat()))
            .collect();
        for name in ["en_US.UTF-8", "fr_CA.UTF-8"] {
            let weights = own_of(&scratch, &orders, name).unwrap();
            texts.sort();
            texts.dedup();
            texts.sort_by(|a, b| weights.compare_texts(a, b));
            for (n, a) in texts.iter().enumerate() {
                assert_eq!(weights.compare_texts(a, a), Equal);
                for b in &texts[n + 1..] {
                    assert_eq!(weights.compare_texts(a, b), Less, "{name}: {a:?} {b:?}");
                    assert_eq!(weights.compare_texts(b, a), Greater, "{name}: {a:?} {b:?}");
                }
            }
        }
    }

    /// A damaged file of ours can give any order too, and ends no program.
    #[test]
    fn damage_to_our_own_file_does_no_harm() {
        let scratch = Scratch::new("own-damage");
        let whole = fs::read(format!("{DATA}/collation/orders")).unwrap();
        let texts = [
            "a-\u{301}b",
            "chÄ\u{301}1",
            "가一\u{10ffff}",
            "\u{e40}\u{e01}",
            "ⅳ½",
        ];
        let try_all = |data: &[u8]| {
            let Some(weights) = own_of(&scratch, data, "da_DK.UTF-8") else {
                return;
            };
            for a in texts {
                for b in texts {
                    weights.compare(a.bytes(), b.bytes());
                }
                weights.primary(a.bytes(), &mut Vec::new());
            }
        };
        for len in [
            0,
            8,
            40,
            44,
            50,
            5000,
            100_000,
            whole.len() / 2,
            whole.len() - 1,
        ] {
            try_all(&whole[..len]);
        }
        let mut state = 1_u32;
        let mut next = |below: usize| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (state >> 8) as usize % below
        };
        for _ in 0..1000 {
            let mut data = whole.clone();
            for _ in 0..20 {
                let below = [44, 6000, 40_000, 240_000, data.len()][next(5)];
                data[next(below)] = [0, 1, 0x7f, 0xf9, 0xfd, 0xff][next(6)];
            }
            try_all(&data);
        }
    }
}
