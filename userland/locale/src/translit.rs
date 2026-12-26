//! What stands for a character that a character set does not have.
use bu_locale::charset::Encoder;
use bu_nls::format::File;
use std::sync::OnceLock;

// The elements of LC_CTYPE that hold the replacements.
const COUNT: usize = 61;
const FROM_INDEX: usize = 62;
const FROM: usize = 63;
const TO_INDEX: usize = 64;
const TO: usize = 65;
const MISSING_LENGTH: usize = 66;
const MISSING: usize = 67;
const IGNORED_COUNT: usize = 68;
const IGNORED: usize = 69;

/// The replacements of a locale.
pub enum Translit {
    /// Those of a compiled LC_CTYPE.
    File(File),
    /// Those of the C locale, or of C.UTF-8 as far as they are ASCII.
    BuiltIn { c_locale: bool },
}

impl Translit {
    /// Whether an entry stands for these characters and more after them.
    pub fn goes_on(&self, text: &[char]) -> bool {
        let (Self::File(file), Some(&first)) = (self, text.first()) else {
            return false;
        };
        entries(file, u32::from(first)).any(|n| {
            let mut from = from(file, n);
            text.iter().all(|&c| from.next() == Some(u32::from(c))) && from.next().is_some()
        })
    }

    /// Whether what stands for a character is the same whatever follows it.
    pub fn is_alone(&self, c: char) -> bool {
        match self {
            Self::File(file) => entries(file, c.into()).all(|n| from(file, n).nth(1).is_none()),
            Self::BuiltIn { .. } => true,
        }
    }

    /// Write what stands for the first characters of `text`, and return how
    /// many of them that is. Without a result, nothing can stand for them.
    pub fn replace(&self, text: &[char], to: &mut Encoder, out: &mut Vec<u8>) -> Option<usize> {
        let first = *text.first()?;
        let file = match self {
            Self::File(file) => file,
            Self::BuiltIn { c_locale } => {
                let known = transliterate(first, *c_locale);
                // The set may lack one of those characters too.
                let mut texts = [known, b"?"].into_iter();
                let is_written =
                    texts.any(|text| encode(to, text.iter().map(|&b| u32::from(b)), out));
                return is_written.then_some(1);
            }
        };
        let first = u32::from(first);
        // The one that takes most of the text comes first.
        let mut entries: Vec<(usize, usize)> = entries(file, first)
            .filter_map(|n| {
                let count = from(file, n).count();
                let start = text.get(..count)?;
                let is_same = from(file, n).eq(start.iter().map(|&c| u32::from(c)));
                is_same.then_some((count, n))
            })
            .collect();
        entries.sort_unstable();
        for (count, n) in entries.into_iter().rev() {
            let mut at = file.word_at(TO_INDEX, n)?;
            // An entry without a choice removes the character.
            let mut is_empty = true;
            loop {
                let choice = || wide(file, TO, at);
                let length = choice().count();
                if length == 0 {
                    break;
                }
                is_empty = false;
                if encode(to, choice(), out) {
                    return Some(count);
                }
                at = at.checked_add(length as u32 + 1)?;
            }
            if is_empty {
                return Some(count);
            }
        }
        for n in 0..file.word(IGNORED_COUNT) as usize {
            let part = |k| file.word_at(IGNORED, 3 * n + k);
            let (from, last, step) = (part(0)?, part(1)?, part(2)?);
            if (from..=last).contains(&first) && (first - from).is_multiple_of(step.max(1)) {
                return Some(1);
            }
        }
        let length = file.word(MISSING_LENGTH) as usize;
        let missing = file.words(MISSING).take(length);
        (length != 0 && encode(to, missing, out)).then_some(1)
    }
}

/// The characters that an entry stands for.
fn from(file: &File, entry: usize) -> impl Iterator<Item = u32> + '_ {
    wide(file, FROM, file.word_at(FROM_INDEX, entry).unwrap_or(0))
}

/// The entries that start with a character. All are in the order of theirs.
fn entries(file: &File, first: u32) -> impl Iterator<Item = usize> + '_ {
    let count = file.word(COUNT) as usize;
    let (mut low, mut high) = (0, count);
    while low < high {
        let middle = low + (high - low) / 2;
        if from(file, middle).next().unwrap_or(0) < first {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    (low..count).take_while(move |&n| from(file, n).next() == Some(first))
}

/// The characters of an element from a place in it to the next zero.
fn wide(file: &File, element: usize, at: u32) -> impl Iterator<Item = u32> + '_ {
    (at as usize..).map_while(move |n| file.word_at(element, n).filter(|&c| c != 0))
}

/// Write characters if the set has all of them.
fn encode(to: &mut Encoder, mut text: impl Iterator<Item = u32>, out: &mut Vec<u8>) -> bool {
    let (start, before) = (out.len(), to.clone());
    let is_whole = text.all(|c| char::from_u32(c).is_some_and(|c| to.push(c, out)));
    if !is_whole {
        out.truncate(start);
        *to = before;
    }
    is_whole
}

type Table = Vec<(u32, &'static str)>;

fn parse(text: &'static str) -> Table {
    text.lines()
        .filter(|row| !row.starts_with('#'))
        .filter_map(|row| {
            let (cp, value) = row.split_once('\t')?;
            Some((u32::from_str_radix(cp, 16).ok()?, value))
        })
        .collect()
}

/// The approximation in ASCII that the reference writes for a character. The C
/// locale has its own table, and other locales use that of C.UTF-8. The tables
/// are sorted by code point (see their headers for their source).
pub fn transliterate(c: char, c_locale: bool) -> &'static [u8] {
    static C_UTF8: OnceLock<Table> = OnceLock::new();
    static C: OnceLock<Table> = OnceLock::new();
    let table = if c_locale {
        C.get_or_init(|| parse(include_str!("translit-c.tsv")))
    } else {
        C_UTF8.get_or_init(|| parse(include_str!("translit-c-utf8.tsv")))
    };
    table
        .binary_search_by_key(&u32::from(c), |&(cp, _)| cp)
        .map_or(b"?", |i| table[i].1.as_bytes())
}
