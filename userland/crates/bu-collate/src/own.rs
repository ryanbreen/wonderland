//! The order of text in each language, for the systems that have no weights of
//! their own that a program can read. `generate.py` makes one file for all of
//! them from the default table of UTS 10 and the rules of CLDR. It is read when a
//! language is needed, and only the part of the default table and that of the
//! language.
//!
//! A character has a slot of three bytes, a kind and what goes with it: often its
//! weight at the first level, and else the place of all its weights, or of the
//! sequences that it starts. The slots are in blocks. A language has slots of its
//! own, which are put in copies of the blocks.
//!
//! The levels are those of UTS 10 with the elements that it calls variable, such
//! as spaces and punctuation, moved to the fourth one. Marks that follow a
//! variable element go with it. Text that has equal weights is in the order of
//! its bytes.
use std::ffi::OsStr;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

const MAGIC: &[u8] = b"Orders 1";
/// The words after the magic number: where the parts start, and where the weights
/// and all of the shared parts end.
const WORDS: usize = 9;
const HEAD: usize = MAGIC.len() + 4 * WORDS;
/// No file that `generate.py` makes is near this size.
const MOST: usize = 16 << 20;
const BLOCK: usize = 64;

/// The kinds that are not the number of a pair of weights at the second and the
/// third level.
const MISSING: u8 = 0;
const POOLED: u8 = 245;
const LISTED: u8 = 249;
const MARK: u8 = 253;
const VARIABLE: u8 = 254;
const IGNORED: u8 = 255;

/// What a language has besides its slots.
const IS_BACKWARD: usize = 1;
const HAS_CAPITALS_FIRST: usize = 2;

/// An element is the place of a slot, or of weights with this bit, or else it is a
/// character whose weight comes from its number.
const HAS_ALL: u32 = 1 << 30;
const COMPUTED: u32 = 1 << 31;

/// The weights at the second and third level of a small letter without an accent.
const COMMON: [u8; 2] = [2, 2];
/// The weight at the last level of what is not variable.
const LAST: u8 = 0xfe;
/// Before the number of a weight that a language puts after another one.
const NODE: u8 = 0xff;

/// Every byte, to have a slice of any of them.
static BYTES: [u8; 256] = {
    let mut bytes = [0; 256];
    let mut n = 0;
    while n < 256 {
        bytes[n] = n as u8;
        n += 1;
    }
    bytes
};

fn one(b: u8) -> &'static [u8] {
    std::slice::from_ref(&BYTES[usize::from(b)])
}

pub struct Own {
    data: Vec<u8>,
    /// Where the slots of each block are.
    blocks: Vec<u32>,
    pairs: usize,
    pool: usize,
    /// The first and last characters whose weights come from their numbers, and
    /// the first byte of those, three words for each range.
    computed: Vec<u32>,
    /// The elements of the spaces and punctuation in ASCII, or zero.
    marks: [u32; 128],
    /// A slot that is of no character, for a byte that is no text.
    nothing: u32,
    /// The weight at the third level of a small letter.
    small: u8,
    pub is_backward: bool,
}

/// Where the file can be. The variable is for a file that is not installed.
fn paths() -> impl Iterator<Item = PathBuf> {
    let named = bu_sys::rights::own_file("WONDERLAND_ORDERS").filter(|path| !path.is_empty());
    let installed = ["/usr/local/share", "/usr/share"];
    let installed = installed.map(|folder| [folder, "wonderland/orders"].iter().collect());
    named.map(PathBuf::from).into_iter().chain(installed)
}

/// The order of the third level where capital letters come first. Those have 8
/// there, and a sequence like `Ch` has 7.
fn with_capitals_first(weight: u8) -> u8 {
    match weight {
        7 | 8 => 9 - weight,
        1..=6 => weight + 2,
        _ => weight,
    }
}

fn words(data: &[u8]) -> impl Iterator<Item = u32> + '_ {
    let words = data.as_chunks::<4>().0;
    words.iter().map(|&bytes| u32::from_le_bytes(bytes))
}

/// Read a character of UTF-8 whose first byte is not ASCII.
#[inline]
fn character(first: u8, rest: &mut (impl Iterator<Item = u8> + Clone)) -> Option<u32> {
    // The bytes that follow, and the first character that needs so many.
    let (more, least) = match first {
        0xc2..=0xdf => (1, 0x80),
        0xe0..=0xef => (2, 0x800),
        0xf0..=0xf4 => (3, 0x1_0000),
        _ => return None,
    };
    let mut c = u32::from(first) & (0x3f >> more);
    let mut ahead = rest.clone();
    for _ in 0..more {
        let b = ahead.next().filter(|b| b & 0xc0 == 0x80)?;
        c = c << 6 | u32::from(b & 0x3f);
    }
    if c < least || char::from_u32(c).is_none() {
        return None;
    }
    *rest = ahead;
    Some(c)
}

/// Read so many bytes more.
fn add(file: &mut fs::File, data: &mut Vec<u8>, size: usize) -> Option<()> {
    let read = file.take(size as u64).read_to_end(data).ok()?;
    (read == size).then_some(())
}

impl Own {
    /// The order of the language that the name of a locale starts with.
    pub fn load(name: &OsStr) -> Option<Self> {
        paths().find_map(|path| {
            let is_file = fs::metadata(&path).is_ok_and(|meta| meta.is_file());
            let mut file = is_file.then(|| fs::File::open(path).ok()).flatten()?;
            Self::read(&mut file, name)
        })
    }

    pub fn read(file: &mut fs::File, name: &OsStr) -> Option<Self> {
        let mut data = Vec::new();
        add(file, &mut data, HEAD)?;
        let mut starts = [0; WORDS];
        for (start, word) in starts.iter_mut().zip(words(data.strip_prefix(MAGIC)?)) {
            *start = word as usize;
        }
        let [computed, pairs, names, languages, index, slots, pool, weights, end] = starts;
        if computed != HEAD || !starts.is_sorted() || end > MOST {
            return None;
        }
        // There is room for the slots of most languages too.
        data.reserve_exact(end + 32 * 1024);
        add(file, &mut data, end - HEAD)?;

        // The first language is the default table alone.
        let names = data[names..languages].chunks_exact(20);
        let language = bu_nls::find::languages(name)
            .into_iter()
            .find_map(|wanted| {
                let line = names.clone().find(|line| {
                    let name = line[..16].split(|&b| b == 0).next();
                    name == Some(&wanted[..])
                });
                words(&line?[16..]).next()
            });
        let mut records = data[languages..index].chunks_exact(24);
        let record = records.nth(language.unwrap_or(0) as usize)?;
        let mut language = [0; 6];
        for (field, word) in language.iter_mut().zip(words(record)) {
            *field = word as usize;
        }
        let [at, own, own_weights, runs, flags, _] = language;
        if own > MOST || runs > MOST {
            return None;
        }
        file.seek(SeekFrom::Start(at as u64)).ok()?;
        // What the slots of the language name follows what the others name.
        add(file, &mut data, own)?;
        let mut changes = Vec::new();
        add(file, &mut changes, runs)?;

        let mut small = COMMON[1];
        if flags & HAS_CAPITALS_FIRST != 0 {
            small = with_capitals_first(small);
            for pair in data[pairs..].chunks_exact_mut(2).take(usize::from(POOLED)) {
                pair[1] = with_capitals_first(pair[1]);
            }
        }
        for records in [pool..weights, end..end.checked_add(own_weights)?] {
            let records = data.get_mut(records)?;
            if flags & HAS_CAPITALS_FIRST != 0 {
                each(records, 2, put_capitals_first);
            }
            if flags & IS_BACKWARD != 0 {
                each(records, 1, turn);
            }
        }
        let size = 3 * BLOCK;
        let blocks = data[index..slots].as_chunks::<2>().0.iter();
        let blocks = blocks.map(|&n| slots + size * usize::from(u16::from_le_bytes(n)));
        let mut new = Self {
            computed: words(&data[computed..pairs]).collect::<Vec<_>>(),
            blocks: blocks.map(|at| at as u32).collect(),
            pairs,
            pool,
            marks: [0; 128],
            nothing: data.len() as u32,
            small,
            is_backward: flags & IS_BACKWARD != 0,
            data,
        };
        if slots + size > pool || new.blocks.iter().any(|&at| at as usize + size > pool) {
            return None;
        }
        new.data.extend([IGNORED, 0, 0]);
        new.change(&changes, slots as u32)?;
        for b in 1..128 {
            let element = new.single(b, &mut std::iter::empty());
            if !new.is_list(b) && new.is_variable(element) {
                new.marks[usize::from(b)] = element;
            }
        }
        Some(new)
    }

    /// Put the slots of a language in copies of the blocks. The first block has no
    /// characters.
    fn change(&mut self, mut runs: &[u8], empty: u32) -> Option<()> {
        let copies = self.data.len();
        while let [a, b, c, low, high, rest @ ..] = runs {
            let first = u32::from_le_bytes([*a, *b, *c, 0]) as usize;
            let (own, after) =
                rest.split_at_checked(3 * usize::from(u16::from_le_bytes([*low, *high])))?;
            runs = after;
            for (c, slot) in (first..).zip(own.chunks_exact(3)) {
                let block = c / BLOCK;
                if block >= self.blocks.len() {
                    self.blocks.resize(block + 1, empty);
                }
                let mut at = self.blocks[block] as usize;
                if at < copies {
                    self.data.extend_from_within(at..at + 3 * BLOCK);
                    at = self.data.len() - 3 * BLOCK;
                    self.blocks[block] = at as u32;
                }
                at += 3 * (c % BLOCK);
                self.data[at..at + 3].copy_from_slice(slot);
            }
        }
        Some(())
    }

    /// The element of each byte, or a number above all of them where what follows
    /// it counts.
    pub fn first(&self) -> Vec<u32> {
        let of = |b: u8| match self.marks.get(usize::from(b)) {
            Some(0) if !self.is_list(b) => self.single(b, &mut std::iter::empty()),
            _ => u32::MAX,
        };
        (0..=u8::MAX).map(of).collect()
    }

    /// Whether a byte is a space or punctuation in ASCII.
    pub fn is_mark_of_ascii(&self, b: usize) -> bool {
        self.marks.get(b).is_some_and(|&element| element != 0)
    }

    /// Whether a byte starts sequences.
    fn is_list(&self, b: u8) -> bool {
        let block = self.blocks.get(usize::from(b) / BLOCK);
        let at = block.copied().unwrap_or(0) as usize + 3 * (usize::from(b) % BLOCK);
        matches!(self.slot(at)[0], LISTED..MARK)
    }

    fn slot(&self, at: usize) -> [u8; 3] {
        let slot = self.data.get(at..).and_then(|slot| slot.first_chunk());
        slot.copied().unwrap_or([IGNORED, 0, 0])
    }

    /// The element at the front of a text, with the marks that go with it.
    #[inline]
    pub fn element(&self, first: u8, rest: &mut (impl Iterator<Item = u8> + Clone)) -> u32 {
        let mut element = self.marks.get(usize::from(first)).copied().unwrap_or(0);
        if element == 0 {
            element = self.single(first, rest);
            if !self.is_variable(element) {
                return element;
            }
        }
        loop {
            let mut ahead = rest.clone();
            // There is no mark in ASCII, but there are characters without a weight.
            match ahead.next() {
                Some(b) if b != 0 && !(b' '..=b'~').contains(&b) => {
                    if !self.is_mark(self.single(b, &mut ahead)) {
                        return element;
                    }
                }
                _ => return element,
            }
            *rest = ahead;
        }
    }

    fn single(&self, first: u8, rest: &mut (impl Iterator<Item = u8> + Clone)) -> u32 {
        let c = match first {
            0..0x80 => first.into(),
            _ => match character(first, rest) {
                Some(c) => c,
                None => return self.nothing,
            },
        };
        let (block, place) = (c as usize / BLOCK, c as usize % BLOCK);
        match self.blocks.get(block) {
            Some(&at) => self.at(at as usize + 3 * place, c, rest),
            None => COMPUTED | c,
        }
    }

    #[inline]
    fn at(&self, at: usize, c: u32, rest: &mut (impl Iterator<Item = u8> + Clone)) -> u32 {
        let [kind, high, low] = self.slot(at);
        let place = |kinds: u8| {
            let place = [low, high, kind - kinds, 0];
            self.pool + u32::from_le_bytes(place) as usize
        };
        match kind {
            MISSING => COMPUTED | c,
            POOLED..LISTED => place(POOLED) as u32 | HAS_ALL,
            LISTED..MARK => self.listed(place(LISTED), c, rest),
            _ => at as u32,
        }
    }

    /// Look for the longest sequence that goes on like the text.
    fn listed(&self, mut at: usize, c: u32, rest: &mut (impl Iterator<Item = u8> + Clone)) -> u32 {
        // `generate.py` makes no longer one.
        let mut ahead = [0; 32];
        let mut length = 0;
        let mut text = rest.clone();
        loop {
            let len = usize::from(self.data.get(at).copied().unwrap_or(0));
            while length < len.min(ahead.len()) {
                let Some(b) = text.next() else { break };
                ahead[length] = b;
                length += 1;
            }
            let next = at + 1 + len;
            let Some(sequence) = self.data.get(at + 1..next) else {
                return self.nothing;
            };
            if ahead[..length].get(..len) == Some(sequence) {
                if len != 0 {
                    rest.nth(len - 1);
                }
                // A list has no list in it.
                return match self.slot(next)[0] {
                    LISTED..MARK => self.nothing,
                    _ => self.at(next, c, rest),
                };
            }
            at = next + 3;
        }
    }

    fn is_variable(&self, element: u32) -> bool {
        match element & (COMPUTED | HAS_ALL) {
            0 => self.slot(element as usize)[0] == VARIABLE,
            HAS_ALL => self.slot((element ^ HAS_ALL) as usize)[0] != 0,
            _ => false,
        }
    }

    /// Whether an element has no weight of its own right after a variable one.
    fn is_mark(&self, element: u32) -> bool {
        match element & (COMPUTED | HAS_ALL) {
            0 => matches!(self.slot(element as usize)[0], MARK | IGNORED),
            // It is not variable, and has no weight at the first level.
            HAS_ALL => self.slot((element ^ HAS_ALL) as usize)[..2] == [0, 0],
            _ => false,
        }
    }

    /// The weight of an element at a level. That of one that comes from its number
    /// is in parts.
    #[inline]
    pub fn weight(&self, element: u32, level: usize) -> &[u8] {
        if element >= COMPUTED {
            return &[];
        }
        if element & HAS_ALL != 0 {
            let at = (element ^ HAS_ALL) as usize + 1;
            return bu_nls::elements::counted(self.data.get(at..).unwrap_or(&[]), level);
        }
        let at = element as usize;
        let Some(slot) = self.data.get(at..at + 3) else {
            return &[];
        };
        // A weight of one byte has a zero after it.
        let short = || &slot[1..3 - usize::from(slot[2] == 0)];
        match (slot[0], level) {
            (VARIABLE, 3) => &slot[1..],
            (VARIABLE | IGNORED, _) | (MARK, 0) => &[],
            (_, 3) => one(LAST),
            (MARK, 1) => short(),
            (MARK, _) => one(self.small),
            (kind, _) => {
                let at = self.pairs + 2 * usize::from(kind);
                match (self.data.get(at..at + 2), level) {
                    // No pair has this number, so it is the first of three bytes.
                    (Some([0, _]) | None, 0) => slot,
                    (Some([0, _]) | None, 1) => one(COMMON[0]),
                    (Some([0, _]) | None, _) => one(self.small),
                    (Some(_), 0) => short(),
                    (Some(pair), _) => &pair[level - 1..level],
                }
            }
        }
    }

    /// One of the parts that the weight of a character without a slot has, or
    /// nothing after the last one.
    pub fn part(&self, element: u32, level: usize, n: u32) -> Option<&[u8]> {
        const SYLLABLES: std::ops::Range<u32> = 0xac00..0xd7a4;
        let c = element & !COMPUTED;
        if SYLLABLES.contains(&c) {
            // A syllable is the letters that it has.
            let index = c - SYLLABLES.start;
            let letter = match (n, index % 28) {
                (0, _) => 0x1100 + index / 588,
                (1, _) => 0x1161 + index % 588 / 28,
                (2, last @ 1..) => 0x11a7 + last,
                _ => return None,
            };
            let at = *self.blocks.get(letter as usize / BLOCK)? as usize;
            let at = at + 3 * (letter as usize % BLOCK);
            return Some(self.weight(at as u32, level));
        }
        if level != 0 {
            let common = [COMMON[0], self.small, LAST];
            return (n == 0).then(|| one(common[level.min(3) - 1]));
        }
        let mut ranges = self.computed.as_chunks::<3>().0.iter();
        let is_in = |&&[first, last, _]: &&[u32; 3]| (first..=last).contains(&c);
        let &[_, all, lead] = ranges.find(is_in)?;
        let seven = |shift: u32| one((c >> shift & 0x7f) as u8 | 0x80);
        // The last range has every character, and so one byte more.
        match (n, all == char::MAX.into()) {
            (0, _) => Some(one(lead as u8)),
            (1, true) => Some(seven(14)),
            (1, false) | (2, true) => Some(seven(7)),
            (2, false) | (3, true) => Some(seven(0)),
            _ => None,
        }
    }
}

/// Change the weights at a level in each record.
fn each(records: &mut [u8], wanted: usize, change: fn(&mut [u8])) {
    let mut at = 0;
    while at < records.len() {
        at += 1;
        for level in 0..4 {
            let Some(&len) = records.get(at) else { return };
            let next = at + 1 + usize::from(len);
            if level == wanted {
                records.get_mut(at + 1..next).map(change);
            }
            at = next;
        }
    }
}

fn put_capitals_first(weights: &mut [u8]) {
    let mut is_number = false;
    for b in weights {
        if !is_number && *b != NODE {
            *b = with_capitals_first(*b);
        }
        is_number = *b == NODE && !is_number;
    }
}

/// Put the weights of the accents in an element in the other order. The languages
/// whose accents count from the end add no weights to the second level.
fn turn(weights: &mut [u8]) {
    weights.reverse();
    // The first byte of two is one of these, and no second one is.
    for at in 1..weights.len() {
        if weights[at] >= 0xe0 {
            weights.swap(at - 1, at);
        }
    }
}
