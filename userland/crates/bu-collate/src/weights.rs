//! The order of text in a language, by the weights that the locale has for it.
//!
//! An element of a text is a character, or a sequence of them that sorts as
//! one. It has weights at each of some levels: the letter first, then its
//! accents, then its case, and last what is no letter. Two texts compare by all
//! their weights at the first level, then by all at the second, and so on.
//! The layout is described in `localedef/src/collate.rs`, which writes it.
use bu_nls::format::File;
use bu_nls::{Reader, Variables};
use std::cmp::Ordering;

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
}

pub struct Weights {
    file: File,
    levels: usize,
    /// The element that each byte is, or the negative place of a list of
    /// those that it starts.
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

/// The parts of the file.
const RULES: usize = 1;
const TABLE: usize = 2;
const WEIGHTS: usize = 3;
const LISTS: usize = 4;
const INDIRECT: usize = 5;

impl Weights {
    fn new(file: File) -> Option<Self> {
        let levels = file.word(0) as usize;
        // Without levels, the bytes decide.
        if levels == 0 || levels > 32 {
            return None;
        }
        let first: Vec<u32> = file.words(TABLE).take(256).collect();
        if first.len() != 256 {
            return None;
        }
        let mut new = Self {
            file,
            levels,
            first,
            short: Vec::new(),
            fresh: Vec::new(),
            backward: 0,
            position: 0,
        };
        let single = new.first.iter().filter(|&&element| element >> 31 == 0);
        let last = single.map(|&element| new.set(element)).max();
        let sets = last.map_or(0, |last| last + 1).max(new.sets());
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

    /// The most sets of rules that the file can have.
    fn sets(&self) -> usize {
        let table = self.file.from(TABLE).len();
        let rules = self.file.from(RULES).len().saturating_sub(table);
        (rules / self.levels).min(127)
    }

    fn set(&self, element: u32) -> usize {
        (element >> 24 & 0x7f) as usize
    }

    fn rule(&self, element: u32, level: usize) -> u8 {
        let at = self.set(element) * self.levels + level;
        self.file.from(RULES).get(at).copied().unwrap_or(0)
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
        if b == 0 || element >> 31 != 0 || !simple {
            return Short::default();
        }
        let weight = self.weight(element, 0);
        let mut bytes = [0; 4];
        match bytes.get_mut(..weight.len()) {
            Some(room) if !weight.is_empty() => {
                room.copy_from_slice(weight);
                Short {
                    bytes,
                    len: weight.len() as u8,
                }
            }
            _ => Short::default(),
        }
    }

    /// The weights of an element at a level, as bytes that compare as they do.
    #[inline]
    fn weight(&self, element: u32, level: usize) -> &[u8] {
        let mut rest = self.file.from(WEIGHTS);
        rest = rest.get((element & 0xff_ffff) as usize..).unwrap_or(&[]);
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

    /// The element at the front of a text, which starts with `first` and goes
    /// on with `rest`. What starts no element is one for each byte.
    #[inline]
    fn element(&self, first: u8, rest: &mut (impl Iterator<Item = u8> + Clone)) -> u32 {
        let slot = self.first[usize::from(first)];
        if slot >> 31 == 0 {
            return slot;
        }
        self.listed(slot.wrapping_neg() as usize, rest).unwrap_or(0)
    }

    /// Look through a list of sequences, the longest first.
    fn listed(&self, at: usize, rest: &mut (impl Iterator<Item = u8> + Clone)) -> Option<u32> {
        let mut entry = self.file.from(LISTS).get(at..)?;
        // No longer sequence is in any locale.
        let mut ahead = [0; 32];
        let mut length = 0;
        let mut text = rest.clone();
        loop {
            let index = self.file.order(*entry.first_chunk()?);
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
                return self.file.word_at(INDIRECT, place);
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
            let weight = self.weight(self.element(b, &mut rest), 0);
            let size = weight.len().min(PRIMARY - len);
            ready[len..len + size].copy_from_slice(&weight[..size]);
            len += size;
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
                            let (mut after, mut other) = (x.clone(), y.clone());
                            let element = self.element(c, &mut after);
                            if element != self.element(c, &mut other) {
                                break;
                            }
                            (x, y) = (after, other);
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
        for level in from..self.levels {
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
        let next = |text: &mut I| -> &[u8] {
            while let Some(element) = read(self, text) {
                let weight = self.weight(element, level);
                if !weight.is_empty() {
                    return weight;
                }
            }
            &[]
        };
        let (mut a, mut b) = (a, b);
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

    /// Give all that the order of a text depends on.
    pub fn each(&self, mut text: impl Iterator<Item = u8> + Clone, mut give: impl FnMut(u8)) {
        loop {
            for level in 0..self.levels {
                let mut level = Level::new(self, level, text.clone());
                while let Some(b) = level.next() {
                    give(b);
                }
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
    /// What is left of the weight of an element.
    weight: &'a [u8],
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
            count: ([0; 6], 0),
            ignored: 0,
            run: None,
            left: 0,
            empty: 0,
            follows: false,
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
            let skipped = usize::from(next.is_some()).saturating_add(self.empty);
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
            let element = self.element()?;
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

/// A number as bytes that compare as it does, the last first, and how many.
fn number(n: u32) -> ([u8; 6], usize) {
    let mut bytes = [0; 6];
    if n < 0x80 {
        bytes[0] = n as u8;
        return (bytes, 1);
    }
    bytes[..4].copy_from_slice(&n.to_le_bytes());
    bytes[4] = 0xff;
    (bytes, 5)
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
        Self(bu_nls::weights(get, reader).and_then(Weights::new))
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
}
