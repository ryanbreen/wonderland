//! Lists of words: plain ones, with a word on each line, and those with affixes, a .dic with
//! an .aff beside it. Vim's reference manual, spell-file-format, describes both, and the
//! manual page hunspell(5) the items that dictionaries have besides.
//!
//! The words with affixes are not written out. A word of the text has its affixes taken off,
//! and what is left is looked up, so that a list needs little more memory than its file.
use super::compound::Compounds;
use crate::Result;
use std::collections::HashMap;

pub(super) type Flag = u32;
type Regions = u8;

/// What a word of a list is, besides good.
pub(super) const RARE: u16 = 1;
pub(super) const BANNED: u16 = 2;
/// Its case has to be the one of the list.
pub(super) const KEEP: u16 = 4;
pub(super) const HUSHED: u16 = 8;
/// It is a word only with an affix, or only as a part of a longer word.
const NEEDS_AFFIX: u16 = 16;
pub(super) const ONLY_IN_COMPOUND: u16 = 32;
/// For an affix: a prefix with it needs a suffix with it.
const CIRCUMFIX: u16 = 64;
pub(super) const NOT_IN_COMPOUND: u16 = 128;
pub(super) const INSIDE_COMPOUND: u16 = 256;
/// It counts for two words in a compound.
pub(super) const TWO_WORDS: u16 = 512;

/// The most that one list can have, so that a bad file does not take all memory.
const MOST_WORDS: usize = 8_000_000;
const MOST_RULES: usize = 200_000;
/// The longest word, in bytes: Vim's reference manual, limits.
pub(super) const LONGEST: usize = 254;
/// How many affixes are tried for one word.
const MOST_TRIES: usize = 30_000;

#[inline]
pub(super) fn is_letter(c: char) -> bool {
    const PLAIN: [bool; 128] = {
        let mut table = [false; 128];
        let mut at = 0;
        while at < 128 {
            table[at] = (at as u8).is_ascii_alphanumeric();
            at += 1;
        }
        table
    };
    match u32::from(c) {
        plain @ 0..0x80 => PLAIN[plain as usize],
        0x80..0x100 => c == 'µ' || c >= 'À' && !matches!(c, '×' | '÷'),
        _ => !matches!(crate::classes::class(c), 0 | 1 | 3),
    }
}
/// The letter without its case.
pub(super) fn fold(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(one), None) => one,
        _ => c,
    }
}
pub(super) fn upper(c: char) -> char {
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(one), None) => one,
        _ => c,
    }
}
pub(super) fn folded(text: &str) -> String {
    text.chars().map(fold).collect()
}

/// How a word is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Case {
    Lower,
    First,
    All,
    Mixed,
}
pub(super) fn case_of(word: &str) -> Case {
    let is_upper = |c: char| c.is_uppercase();
    let mut letters = word.chars().filter(|c| is_letter(*c));
    let first = letters.next().is_some_and(is_upper);
    let (mut any, mut all) = (false, true);
    let mut more = false;
    for c in letters {
        more |= c.is_uppercase() || c.is_lowercase();
        any |= is_upper(c);
        all &= !c.is_lowercase();
    }
    match (first, any) {
        (false, false) => Case::Lower,
        (true, false) if !more || !all => Case::First,
        (true, _) if all => Case::All,
        _ => Case::Mixed,
    }
}
pub(super) fn with_capital(word: &str) -> String {
    let mut done = false;
    let turned = word.chars().map(|c| match done || !is_letter(c) {
        true => c,
        false => {
            done = true;
            upper(c)
        }
    });
    turned.collect()
}

struct Word {
    /// Where its text starts, and the one without case.
    at: u32,
    folded: u32,
    len: u16,
    folded_len: u16,
    /// The number of its set of flags.
    set: u32,
    marks: u16,
    regions: Regions,
}

/// What can be put before words or after them.
pub(super) struct Rule {
    flag: Flag,
    suffix: bool,
    /// It goes together with one at the other end.
    crosses: bool,
    strip: String,
    add: String,
    folded_strip: String,
    folded_add: String,
    condition: Vec<(bool, Vec<(char, char)>)>,
    pub set: u32,
    pub marks: u16,
}
impl Rule {
    fn fits(&self, word: &str, full: bool) -> bool {
        let part = match self.suffix {
            true => word.ends_with(&*self.strip),
            false => word.starts_with(&*self.strip),
        };
        if !part || word.len() == self.strip.len() && !full {
            return false;
        }
        let same = |((not, set), c): (&(bool, Vec<(char, char)>), char)| {
            set.iter().any(|(low, high)| (*low..=*high).contains(&c)) != *not
        };
        let len = self.condition.len();
        if !self.suffix {
            let mut chars = word.chars();
            return self
                .condition
                .iter()
                .all(|one| chars.next().is_some_and(|c| same((one, c))));
        }
        let mut chars = word.chars().rev();
        (0..len).all(|back| {
            let one = &self.condition[len - 1 - back];
            chars.next().is_some_and(|c| same((one, c)))
        })
    }
    fn put(&self, word: &str) -> String {
        match self.suffix {
            true => [&word[..word.len() - self.strip.len()], &*self.add].concat(),
            false => [&*self.add, &word[self.strip.len()..]].concat(),
        }
    }
}

/// A word as it is found: its text as the list has it, and what goes for it.
pub(super) struct Found<'a> {
    pub text: &'a str,
    pub marks: u16,
    pub regions: Regions,
    /// The sets of flags of the word and of its affixes.
    pub sets: [u32; 4],
    /// Whether it has something before or after the word.
    pub prefix: Option<usize>,
    pub suffix: Option<usize>,
}

/// The words of one file, or of one pair of files.
#[derive(Default)]
pub(super) struct Part {
    texts: String,
    words: Vec<Word>,
    /// The numbers of the words, from 1, by the text without case, below a part of its hash.
    table: Vec<u64>,
    sets: Vec<Box<[Flag]>>,
    pub rules: Vec<Rule>,
    /// The rules by the last or the first character that they add, and by their flags.
    by_end: [HashMap<Option<char>, Vec<u32>>; 2],
    by_flag: HashMap<Flag, Vec<u32>>,
    /// Rules whose own flags name others.
    twofold: bool,
    full_strip: bool,
    pub compounds: Compounds,
}

fn hash(text: &str) -> u64 {
    const BY: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut hash = text.len() as u64;
    let (parts, rest) = text.as_bytes().as_chunks::<8>();
    for part in parts {
        hash = (hash ^ u64::from_le_bytes(*part))
            .wrapping_mul(BY)
            .rotate_left(29);
    }
    for b in rest {
        hash = (hash ^ u64::from(*b)).wrapping_mul(BY).rotate_left(29);
    }
    hash = (hash ^ hash >> 32).wrapping_mul(BY);
    hash ^ hash >> 29
}

impl Part {
    fn text(&self, word: &Word) -> &str {
        &self.texts[word.at as usize..][..word.len.into()]
    }
    fn folded(&self, word: &Word) -> &str {
        &self.texts[word.folded as usize..][..word.folded_len.into()]
    }
    pub fn len(&self) -> usize {
        self.words.len()
    }
    pub fn set(&self, set: u32) -> &[Flag] {
        &self.sets[set as usize]
    }
    fn number(&mut self, sets: &mut HashMap<Box<[Flag]>, u32>, mut set: Vec<Flag>) -> u32 {
        set.sort_unstable();
        set.dedup();
        let set = set.into_boxed_slice();
        if let Some(number) = sets.get(&set) {
            return *number;
        }
        let number = self.sets.len() as u32;
        self.sets.push(set.clone());
        sets.insert(set, number);
        number
    }
    pub fn add(&mut self, text: &str, set: u32, marks: u16, regions: Regions) {
        if text.is_empty() || text.len() > LONGEST || self.words.len() == MOST_WORDS {
            return;
        }
        let low = folded(text);
        let at = self.texts.len() as u32;
        self.texts.push_str(text);
        let start = match low == text {
            true => at,
            false => {
                self.texts.push_str(&low);
                at + text.len() as u32
            }
        };
        self.words.push(Word {
            at,
            folded: start,
            len: text.len() as u16,
            folded_len: low.len() as u16,
            set,
            marks,
            regions,
        });
        if self.words.len() * 2 > self.table.len() {
            self.lay();
        } else {
            self.enter(self.words.len() - 1);
        }
    }
    fn lay(&mut self) {
        let size = (self.words.len() * 4).next_power_of_two().max(16);
        self.table = vec![0; size];
        (0..self.words.len()).for_each(|at| self.enter(at));
    }
    fn enter(&mut self, at: usize) {
        let mask = self.table.len() - 1;
        let hash = hash(self.folded(&self.words[at]));
        let mut place = hash as usize & mask;
        while self.table[place] > 0 {
            place = (place + 1) & mask;
        }
        self.table[place] = hash & !0xffff_ffff | (at as u64 + 1);
    }
    /// The words with a text, whatever their case.
    fn same<'a>(&'a self, folded: &'a str) -> impl Iterator<Item = &'a Word> + 'a {
        let mask = self.table.len().wrapping_sub(1);
        let hash = hash(folded);
        let mut place = hash as usize & mask;
        std::iter::from_fn(move || loop {
            let entry = *self.table.get(place)?;
            let number = (entry as u32).checked_sub(1)?;
            place = (place + 1) & mask;
            if (entry ^ hash) >> 32 == 0 {
                let word = &self.words[number as usize];
                if self.folded(word) == folded {
                    return Some(word);
                }
            }
        })
    }
    /// The word with some rules, if they can go together, in the order in which they are put.
    fn made(&self, word: &Word, rules: [Option<usize>; 3], see: &mut dyn FnMut(&Found)) {
        let [prefix, first, second] = rules;
        let rule = |at: Option<usize>| at.map(|at| &self.rules[at]);
        let count = rules.iter().flatten().count();
        let (before, after, last) = (rule(prefix), rule(first), rule(second));
        let has = |set: u32, flag: Flag| self.set(set).binary_search(&flag).is_ok();
        let flag_from = |rule: &Rule, others: &[Option<&Rule>]| {
            has(word.set, rule.flag)
                || others
                    .iter()
                    .flatten()
                    .any(|other| has(other.set, rule.flag))
        };
        if after.is_some_and(|rule| !flag_from(rule, &[before]))
            || before.is_some_and(|rule| !flag_from(rule, &[after, last]))
            || last.is_some_and(|rule| after.is_none_or(|first| !has(first.set, rule.flag)))
        {
            return;
        }
        // One of them has to come from the word itself.
        if let (Some(before), Some(after)) = (before, after) {
            if !before.crosses || !after.crosses || last.is_some_and(|last| !last.crosses) {
                return;
            }
            if !has(word.set, before.flag) && !has(word.set, after.flag) {
                return;
            }
        }
        let around = |rule: Option<&Rule>| rule.is_some_and(|rule| rule.marks & CIRCUMFIX != 0);
        if around(before) != (around(after) || around(last)) {
            return;
        }
        let mut marks = word.marks;
        if marks & NEEDS_AFFIX != 0 && count == 0 {
            return;
        }
        marks &= !NEEDS_AFFIX;
        for rule in [before, after, last].into_iter().flatten() {
            if rule.marks & NEEDS_AFFIX != 0 && count < 2 {
                return;
            }
            marks |= rule.marks & !(NEEDS_AFFIX | CIRCUMFIX);
        }
        let set = |rule: Option<&Rule>| rule.map_or(0, |rule| rule.set);
        let mut found = Found {
            text: self.text(word),
            marks,
            regions: word.regions,
            sets: [word.set, set(before), set(after), set(last)],
            prefix,
            suffix: second.or(first),
        };
        let mut made;
        if count > 0 {
            made = found.text.to_owned();
            // What goes before is chosen by the word alone.
            if before.is_some_and(|rule| !rule.fits(&made, self.full_strip)) {
                return;
            }
            for rule in [after, last].into_iter().flatten() {
                if !rule.fits(&made, self.full_strip) {
                    return;
                }
                made = rule.put(&made);
            }
            if let Some(rule) = before {
                if !made.starts_with(&*rule.strip) {
                    return;
                }
                made = rule.put(&made);
            }
            if made.is_empty() {
                return;
            }
            found.text = &made;
        }
        see(&found);
    }
    /// Every way in which the list has a word, which is given without case.
    pub fn look_up(&self, folded: &str, see: &mut dyn FnMut(&Found)) {
        for word in self.same(folded) {
            self.made(word, [None; 3], see);
        }
        if self.rules.is_empty() || folded.is_empty() {
            return;
        }
        let mut tries = 0;
        // The text without what the rules at one end added, and with what they took.
        let without =
            |text: &str, suffix: bool, tries: &mut usize, go: &mut dyn FnMut(usize, &str)| {
                let end = match suffix {
                    true => text.chars().next_back(),
                    false => text.chars().next(),
                };
                let table = &self.by_end[usize::from(suffix)];
                let mut base = String::new();
                let ends = [end, None];
                for at in ends.iter().filter_map(|end| table.get(end)).flatten() {
                    *tries += 1;
                    if *tries > MOST_TRIES {
                        return;
                    }
                    let rule = &self.rules[*at as usize];
                    let rest = match suffix {
                        true => text.strip_suffix(&*rule.folded_add),
                        false => text.strip_prefix(&*rule.folded_add),
                    };
                    let Some(rest) = rest else { continue };
                    base.clear();
                    match suffix {
                        true => base.extend([rest, &rule.folded_strip]),
                        false => base.extend([&rule.folded_strip, rest]),
                    }
                    if !base.is_empty() {
                        go(*at as usize, &base);
                    }
                }
            };
        type See<'s> = &'s mut dyn FnMut(&Found);
        let endings = |text: &str, before: Option<usize>, tries: &mut usize, see: See| {
            let mut seconds: Vec<(usize, String)> = Vec::new();
            without(text, true, tries, &mut |at, base| {
                for word in self.same(base) {
                    self.made(word, [before, Some(at), None], see);
                }
                if self.twofold && seconds.len() < 64 {
                    seconds.push((at, base.to_owned()));
                }
            });
            for (last, base) in seconds {
                let flag = self.rules[last].flag;
                without(&base, true, tries, &mut |at, base| {
                    let set = self.set(self.rules[at].set);
                    if set.binary_search(&flag).is_ok() {
                        for word in self.same(base) {
                            self.made(word, [before, Some(at), Some(last)], see);
                        }
                    }
                });
            }
        };
        endings(folded, None, &mut tries, see);
        let mut starts: Vec<(usize, String)> = Vec::new();
        without(folded, false, &mut tries, &mut |at, base| {
            if starts.len() < 256 {
                starts.push((at, base.to_owned()));
            }
        });
        for (at, base) in starts {
            endings(&base, Some(at), &mut tries, see);
            for word in self.same(&base) {
                self.made(word, [Some(at), None, None], see);
            }
        }
    }
    /// Every word that a word of the list, by its number, stands for.
    pub fn forms(&self, at: usize, see: &mut dyn FnMut(&Found)) {
        let word = &self.words[at];
        self.made(word, [None; 3], see);
        let named = |set: u32| {
            let rules = self
                .set(set)
                .iter()
                .filter_map(|flag| self.by_flag.get(flag));
            rules.flatten().map(|at| *at as usize)
        };
        let mut most = MOST_TRIES;
        let mut before: Vec<Option<usize>> = vec![None];
        let mut after: Vec<[Option<usize>; 2]> = Vec::new();
        for at in named(word.set) {
            match self.rules[at].suffix {
                true => after.push([Some(at), None]),
                false => before.push(Some(at)),
            }
        }
        // What an affix brings with it.
        for at in named(word.set) {
            let rule = &self.rules[at];
            for more in named(rule.set) {
                match (rule.suffix, self.rules[more].suffix) {
                    (true, true) => after.push([Some(at), Some(more)]),
                    (true, false) if !before.contains(&Some(more)) => before.push(Some(more)),
                    (false, true) if !after.contains(&[Some(more), None]) => {
                        after.push([Some(more), None]);
                        for last in named(self.rules[more].set).filter(|at| self.rules[*at].suffix)
                        {
                            after.push([Some(more), Some(last)]);
                        }
                    }
                    _ => {}
                }
                if before.len() + after.len() > MOST_TRIES {
                    break;
                }
            }
        }
        let seconds: Vec<_> = after.iter().filter_map(|[_, last]| *last).collect();
        for last in seconds.into_iter().take(64) {
            for more in named(self.rules[last].set) {
                if !self.rules[more].suffix && !before.contains(&Some(more)) {
                    before.push(Some(more));
                }
            }
        }
        for prefix in before {
            if prefix.is_some() {
                self.made(word, [prefix, None, None], see);
            }
            for [first, last] in &after {
                if most == 0 {
                    return;
                }
                most -= 1;
                self.made(word, [prefix, *first, *last], see);
            }
        }
    }
}

/// What a list says besides its words.
#[derive(Default)]
pub(super) struct Traits {
    pub info: Vec<String>,
    /// Characters that count as letters between two letters.
    pub inside: Vec<char>,
    pub replace: Vec<(String, String)>,
    pub alike: HashMap<char, usize>,
    pub common: Vec<String>,
    pub sounds: super::sound::Sounds,
    pub no_split: bool,
    pub no_compound_hints: bool,
}

/// A list, which can be made of several, one for each region.
#[derive(Default)]
pub(super) struct List {
    /// The file that it is from.
    pub name: Vec<u8>,
    pub regions: Vec<[u8; 2]>,
    pub parts: Vec<Part>,
    pub traits: Traits,
    /// How many characters of the words are not letters, at most, and whether some start with
    /// one of those.
    pub gaps: usize,
    /// Those characters.
    pub gap_chars: String,
    pub odd_starts: bool,
}

/// What a file has that means nothing, for the one who made it.
pub(super) type Notes<'a> = &'a mut dyn FnMut(String);

pub(super) fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let lines = text.split('\n').enumerate();
    lines.map(|(at, line)| (at + 1, line.strip_suffix('\r').unwrap_or(line)))
}

/// The text of a file in the encoding that it names.
pub(super) fn decoded(data: &[u8], encoding: &str) -> String {
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let mut name = encoding.to_ascii_uppercase();
    if let Some(rest) = name.strip_prefix("ISO8859") {
        name = format!("ISO-8859{rest}");
    }
    if let Some(rest) = name.strip_prefix("MICROSOFT-") {
        name = rest.to_owned();
    }
    let plain = matches!(&*name, "" | "UTF-8" | "UTF8");
    let charset = bu_locale::charset::Charset::parse(&name).filter(|_| !plain);
    let Some(charset) = charset else {
        return String::from_utf8_lossy(data).into_owned();
    };
    let mut decoder = bu_locale::charset::Decoder::new(charset);
    let (mut text, mut rest) = (String::new(), data);
    while !rest.is_empty() {
        let width = match decoder.next(rest) {
            Ok((c, width)) => {
                text.extend(c);
                width
            }
            Err(_) => 0,
        };
        rest = &rest[width.clamp(1, rest.len())..];
    }
    text
}

/// How flags are written.
#[derive(Clone, Copy, PartialEq)]
enum Style {
    One,
    Two,
    Capital,
    Number,
}
struct Flags {
    style: Style,
    /// The sets that numbers stand for.
    names: Vec<String>,
}
impl Flags {
    fn read(&self, text: &str) -> Vec<Flag> {
        if !self.names.is_empty() {
            let at = text.parse::<usize>().ok().and_then(|at| at.checked_sub(1));
            let named = at.and_then(|at| self.names.get(at));
            return named.map_or_else(Vec::new, |set| self.plain(set));
        }
        self.plain(text)
    }
    fn plain(&self, text: &str) -> Vec<Flag> {
        let pair = |a: char, b: char| Flag::from(a) << 11 ^ Flag::from(b) | 1 << 31;
        let mut set = Vec::new();
        let mut chars = text.chars();
        match self.style {
            Style::Number => {
                let numbers = text.split(',').filter_map(|part| part.trim().parse().ok());
                return numbers.collect();
            }
            Style::One => return chars.map(Flag::from).collect(),
            Style::Two => {
                while let (Some(a), Some(b)) = (chars.next(), chars.next()) {
                    set.push(pair(a, b));
                }
            }
            Style::Capital => {
                while let Some(a) = chars.next() {
                    match a.is_ascii_uppercase().then(|| chars.next()).flatten() {
                        Some(b) => set.push(pair(a, b)),
                        None => set.push(a.into()),
                    }
                }
            }
        }
        set
    }
    fn one(&self, text: &str) -> Option<Flag> {
        self.plain(text).first().copied()
    }
}

/// The word of a line of a .dic, and its flags. A backslash keeps a slash in the word.
fn split_flags(line: &str) -> (String, &str) {
    let (mut word, mut chars) = (String::new(), line.char_indices());
    while let Some((at, c)) = chars.next() {
        match c {
            '/' if at > 0 => return (word, &line[at + 1..]),
            '\\' if line[at + 1..].starts_with(['/', '\\']) => {
                word.extend(chars.next().map(|c| c.1))
            }
            _ => word.push(c),
        }
    }
    (word, "")
}

impl List {
    fn gaps_of(&mut self, text: &str) {
        for c in text.chars().filter(|c| !is_letter(*c)) {
            if !self.gap_chars.contains(c) {
                self.gap_chars.push(c);
            }
        }
    }
    /// Counts what is not a letter in a word.
    fn measure(&mut self, text: &str) {
        self.gaps_of(text);
        let gaps = text.chars().filter(|c| !is_letter(*c)).count();
        self.gaps = self.gaps.max(gaps);
        self.odd_starts |= text.starts_with(|c| !is_letter(c));
    }
    /// Read a plain list. Vim's reference manual, spell-wordlist-format.
    pub fn read_words(&mut self, name: &str, data: &[u8], ascii: bool, notes: Notes) -> Result<()> {
        let head = data.split(|b| *b == b'\n').take(100);
        let encoding = head
            .filter_map(|line| line.strip_prefix(b"/encoding="))
            .next();
        let encoding = String::from_utf8_lossy(encoding.unwrap_or_default());
        let text = decoded(data, encoding.trim());
        let mut part = Part {
            sets: vec![Box::default()],
            ..Part::default()
        };
        let mut foreign = 0;
        for (row, line) in lines(&text) {
            let line = line.trim_end_matches([' ', '\t']);
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(rest) = line.strip_prefix('/') {
                if let Some(names) = rest.strip_prefix("regions=") {
                    let names = names.as_bytes();
                    if part.len() > 0 {
                        // Measured: this is too late, and nothing is said.
                    } else if names.len() > 16 || names.len() % 2 == 1 {
                        notes(format!("Too many regions in {name} line {row}: {rest}"));
                    } else {
                        self.regions = names.chunks(2).map(|name| [name[0], name[1]]).collect();
                    }
                } else if !rest.starts_with("encoding=") {
                    notes(format!("/ line ignored in {name} line {row}: {line}"));
                }
                continue;
            }
            let (mut marks, mut regions) = (0, 0);
            let mut word = line;
            if let Some((text, flags)) = line.rsplit_once('/').filter(|(text, _)| !text.is_empty())
            {
                word = text;
                for c in flags.chars() {
                    match c {
                        '=' => marks |= KEEP,
                        '!' => marks |= BANNED,
                        '?' => marks |= RARE,
                        '1'..='9' => {
                            let region = c as usize - '1' as usize;
                            if region < self.regions.len() {
                                regions |= 1 << region;
                            } else {
                                notes(format!("Invalid region nr in {name} line {row}: {flags}"));
                                break;
                            }
                        }
                        _ => {
                            let at = flags.find(c).unwrap_or(0);
                            let rest = &flags[at..];
                            notes(format!("Unrecognized flags in {name} line {row}: {rest}"));
                            break;
                        }
                    }
                }
            }
            if ascii && !word.is_ascii() {
                foreign += 1;
                continue;
            }
            // Measured: a rare word of a region is a good one there.
            if regions != 0 {
                marks &= !RARE;
            }
            self.measure(word);
            part.add(word, 0, marks, regions);
        }
        if foreign > 0 {
            notes(format!("Ignored {foreign} words with non-ASCII characters"));
        }
        self.parts.push(part);
        Ok(())
    }
    /// Read a pair of files. Vim's reference manual, spell-aff-format and spell-dic-format.
    pub fn read_affixes(
        &mut self,
        (name, aff): (&str, &[u8]),
        (words, dic): (&str, &[u8]),
        regions: Regions,
        ascii: bool,
        notes: Notes,
    ) -> Result<()> {
        let head = aff.split(|b| *b == b'\n').take(200);
        let set = head.filter_map(|line| line.strip_prefix(b"SET")).next();
        let encoding = String::from_utf8_lossy(set.unwrap_or_default());
        let encoding = encoding.trim();
        let text = decoded(aff, encoding);
        let mut part = Part {
            sets: vec![Box::default()],
            ..Part::default()
        };
        let mut sets = HashMap::from([(Box::default(), 0)]);
        let mut flags = Flags {
            style: Style::One,
            names: Vec::new(),
        };
        let mut marks: HashMap<Flag, u16> = HashMap::new();
        let mut crosses: HashMap<(bool, Flag), bool> = HashMap::new();
        let mut keep_going: Vec<(usize, String)> = Vec::new();
        let first = self.parts.is_empty();
        let mut old = Vec::new();
        for (row, line) in lines(&text) {
            let line = line.trim_start_matches('\u{feff}');
            if line.starts_with('#') {
                continue;
            }
            let mut items = line.split_whitespace();
            let Some(item) = items.next() else { continue };
            let items: Vec<&str> = items.collect();
            let arg = items.first().copied().unwrap_or("");
            let mut mark = |bits: u16| {
                if let Some(flag) = flags.one(arg) {
                    *marks.entry(flag).or_default() |= bits;
                }
            };
            match item {
                "SET" | "TRY" | "KEY" | "WORDCHARS" | "LANG" | "BREAK" | "ICONV" | "OCONV"
                | "AM" | "IGNOREEXTRA" | "PFXPOSTPONE" | "NOSUGFILE" | "SUGSWITHDOTS"
                | "MAXNGRAMSUGS" | "MAXDIFF" | "ONLYMAXDIFF" | "MAXCPDSUGS" | "FORCEUCASE"
                | "WARN" | "FORBIDWARN" | "LEMMA_PRESENT" | "SUBSTANDARD" | "PHONE" | "ACCENT"
                | "CHECKSHARPS" | "COMPOUNDRULES" | "FOL" | "LOW" | "UPP" | "COMPLEXPREFIXES"
                | "IGNORE" | "SYLLABLENUM" => {}
                "FLAG" => {
                    flags.style = match &*arg.to_ascii_lowercase() {
                        "long" => Style::Two,
                        "num" => Style::Number,
                        "caplong" => Style::Capital,
                        _ => Style::One,
                    }
                }
                "AF" if arg.parse::<usize>().is_err() || !flags.names.is_empty() => {
                    flags.names.push(arg.to_owned());
                }
                // The count. A set that is a number of its own comes after it.
                "AF" => {
                    let count = arg.parse::<usize>().unwrap_or(0).min(MOST_RULES);
                    flags.names.reserve(count.min(4096));
                    old.push(());
                    if old.len() > 1 {
                        flags.names.push(arg.to_owned());
                    }
                }
                "NAME" | "VERSION" | "HOME" | "AUTHOR" | "EMAIL" | "COPYRIGHT" => {
                    self.traits.info.push(line.trim_end().to_owned());
                }
                "MIDWORD" => self.traits.inside.extend(arg.chars()),
                "KEEPCASE" => mark(KEEP),
                "RARE" => mark(RARE),
                "BAD" | "FORBIDDENWORD" => mark(BANNED),
                "NEEDAFFIX" | "PSEUDOROOT" => mark(NEEDS_AFFIX),
                "CIRCUMFIX" => mark(CIRCUMFIX),
                "NOSUGGEST" => mark(HUSHED),
                "NEEDCOMPOUND" | "ONLYINCOMPOUND" => mark(ONLY_IN_COMPOUND),
                "COMPOUNDFORBIDFLAG" => mark(NOT_IN_COMPOUND),
                "COMPOUNDPERMITFLAG" => mark(INSIDE_COMPOUND),
                "COMPOUNDROOT" => mark(TWO_WORDS),
                "FULLSTRIP" => part.full_strip = true,
                "NOSPLITSUGS" => self.traits.no_split = true,
                "NOCOMPOUNDSUGS" => self.traits.no_compound_hints = true,
                "COMMON" => self
                    .traits
                    .common
                    .extend(items.iter().map(|word| folded(word))),
                "REP" if first && items.len() > 1 => {
                    let space = |text: &str| text.replace('_', " ");
                    let from = space(items[0]);
                    let from = from.trim_matches(['^', '$']).to_owned();
                    self.traits.replace.push((from, space(items[1])));
                }
                "MAP" if first && !arg.starts_with(|c: char| c.is_ascii_digit()) => {
                    let set = self.traits.alike.len() + 1;
                    for c in arg.chars() {
                        self.traits.alike.entry(c).or_insert(set);
                    }
                }
                "REP" | "MAP" => {}
                "SAL" | "SOFOFROM" | "SOFOTO" if first => {
                    self.traits.sounds.item(item, &items);
                }
                "SAL" | "SOFOFROM" | "SOFOTO" => {}
                "PFX" | "SFX" => {
                    let suffix = item == "SFX";
                    let Some(flag) = flags.one(arg) else { continue };
                    let known = crosses.get(&(suffix, flag)).copied();
                    let count = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
                    let head = items.len() > 2 && matches!(items[1], "Y" | "N") && count(items[2]);
                    if head && (known.is_none() || items.len() < 4 || items[3].starts_with('#')) {
                        crosses.insert((suffix, flag), items[1] == "Y");
                        continue;
                    }
                    if items.len() < 3 {
                        notes(format!(
                            "Unrecognized or duplicate item in {name} line {row}: {item}"
                        ));
                        continue;
                    }
                    if part.rules.len() == MOST_RULES {
                        return Err("E845: Insufficient memory, word list will be incomplete");
                    }
                    let (add, more) = split_flags(items[2]);
                    let own = |text: &str| match text {
                        "0" => String::new(),
                        _ => text.to_owned(),
                    };
                    let (strip, add) = (own(items[1]), own(&add));
                    if ascii && !(strip.is_ascii() && add.is_ascii()) {
                        continue;
                    }
                    let wanted = items.get(3).copied().unwrap_or(".");
                    let wanted = if wanted.starts_with('#') { "." } else { wanted };
                    let Some(condition) = condition(wanted) else {
                        notes(format!("Broken condition in {name} line {row}: {wanted}"));
                        continue;
                    };
                    self.gaps_of(&add);
                    self.measure_affix(&add, !suffix || !strip.is_empty());
                    keep_going.push((part.rules.len(), more.to_owned()));
                    part.rules.push(Rule {
                        flag,
                        suffix,
                        crosses: known.unwrap_or(false),
                        folded_strip: folded(&strip),
                        folded_add: folded(&add),
                        strip,
                        add,
                        condition,
                        set: 0,
                        marks: 0,
                    });
                }
                _ => {
                    if !part.compounds.item(item, &items, &|text| flags.plain(text)) {
                        notes(format!(
                            "Unrecognized or duplicate item in {name} line {row}: {item}"
                        ));
                    }
                }
            }
        }
        let marks_of = |set: &[Flag]| {
            let bits = set.iter().filter_map(|flag| marks.get(flag));
            bits.fold(0, |all, bits| all | bits)
        };
        let is_affix = |flag: &Flag| {
            crosses.contains_key(&(true, *flag)) || crosses.contains_key(&(false, *flag))
        };
        for (at, more) in keep_going {
            let set = flags.read(&more);
            part.twofold |= part.rules[at].suffix && set.iter().any(is_affix);
            part.rules[at].marks = marks_of(&set);
            part.rules[at].set = part.number(&mut sets, set);
        }
        for (at, rule) in part.rules.iter().enumerate() {
            let end = match rule.suffix {
                true => rule.folded_add.chars().next_back(),
                false => rule.folded_add.chars().next(),
            };
            let table = &mut part.by_end[usize::from(rule.suffix)];
            table.entry(end).or_default().push(at as u32);
            part.by_flag.entry(rule.flag).or_default().push(at as u32);
        }
        // The words. The first line has their number.
        let text = decoded(dic, encoding);
        let mut known: HashMap<&str, (u32, u16)> = HashMap::new();
        let (mut foreign, mut counted) = (0, false);
        for (row, line) in lines(&text) {
            if row == 1 {
                counted = line.trim().starts_with(|c: char| c.is_ascii_digit());
                if counted {
                    continue;
                }
                return Err("E760: No word count in the list of words");
            }
            let line = line.split('\t').next().unwrap_or("").trim_end();
            // hunspell(5): fields that tell of the word start with two letters and a colon.
            let field = line.match_indices(' ').find(|(at, _)| {
                let rest = line[at + 1..].as_bytes();
                rest.len() > 3 && rest[2] == b':' && rest[..2].iter().all(u8::is_ascii_lowercase)
            });
            let line = field.map_or(line, |(at, _)| line[..at].trim_end());
            if line.is_empty() || line.starts_with(['#', '/']) {
                continue;
            }
            let (word, more) = split_flags(line);
            if ascii && !word.is_ascii() {
                foreign += 1;
                continue;
            }
            let (set, marks) = match known.get(more) {
                Some(known) => *known,
                None => {
                    let set = flags.read(more);
                    let marks = marks_of(&set);
                    let made = (part.number(&mut sets, set), marks);
                    known.insert(more, made);
                    made
                }
            };
            self.measure(&word);
            part.add(&word, set, marks, regions);
        }
        if !counted {
            return Err("E760: No word count in the list of words");
        }
        if foreign > 0 {
            notes(format!(
                "Ignored {foreign} words with non-ASCII characters in {words}"
            ));
        }
        part.compounds.finish();
        self.parts.push(part);
        Ok(())
    }
    fn measure_affix(&mut self, add: &str, starts: bool) {
        let gaps = add.chars().filter(|c| !is_letter(*c)).count();
        // Two words with affixes at both ends are the most.
        self.gaps = (self.gaps + gaps).min(12);
        self.odd_starts |= starts && add.starts_with(|c| !is_letter(c));
    }
}

/// The pattern of an affix: characters, and sets of them.
fn condition(text: &str) -> Option<Vec<(bool, Vec<(char, char)>)>> {
    let mut made = Vec::new();
    if text == "." {
        return Some(made);
    }
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '.' {
            made.push((true, Vec::new()));
            continue;
        }
        if c != '[' {
            made.push((false, vec![(c, c)]));
            continue;
        }
        let rest = chars.as_str();
        let end = rest.find(']')?;
        let (mut set, not) = match rest[..end].strip_prefix('^') {
            Some(set) => (set.chars(), true),
            None => (rest[..end].chars(), false),
        };
        let mut all = Vec::new();
        while let Some(low) = set.next() {
            let mut ahead = set.clone();
            match (ahead.next(), ahead.next()) {
                (Some('-'), Some(high)) if low <= high => {
                    all.push((low, high));
                    set = ahead;
                }
                _ => all.push((low, low)),
            }
        }
        made.push((not, all));
        chars = rest[end + 1..].chars();
    }
    Some(made)
}
