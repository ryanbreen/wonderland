//! Names as numbers. A name is a namespace and a local part. The names of a style sheet stay as
//! they are while documents come and go, and those of a document come behind them.
use std::{
    collections::{HashMap, HashSet},
    hash::{BuildHasherDefault, Hasher},
    rc::Rc,
};

/// The number of a text.
pub type Word = u32;
/// The number of a name.
pub type Name = u32;

/// No namespace, and no prefix.
pub const EMPTY: Word = 0;
/// The prefix xml, and its namespace.
pub const XML: Word = 1;
pub const XML_SPACE: Word = 2;
pub const XML_URI: &str = "http://www.w3.org/XML/1998/namespace";

/// Tables by numbers that nobody outside can choose.
pub type Quick<K, V> = HashMap<K, V, BuildHasherDefault<Mixed>>;
pub type QuickSet<K> = HashSet<K, BuildHasherDefault<Mixed>>;
#[derive(Default)]
pub struct Mixed(u64);
impl Hasher for Mixed {
    fn finish(&self) -> u64 {
        self.0 ^ self.0 >> 32
    }
    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_u64(u64::from(*byte));
        }
    }
    fn write_u32(&mut self, number: u32) {
        self.write_u64(u64::from(number));
    }
    fn write_u64(&mut self, number: u64) {
        self.0 = (self.0.rotate_left(29) ^ number).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    fn write_usize(&mut self, number: usize) {
        self.write_u64(number as u64);
    }
    fn write_isize(&mut self, number: isize) {
        self.write_u64(number as u64);
    }
}

#[derive(Debug)]
pub struct Names {
    base: Option<Rc<Names>>,
    words: Vec<Rc<str>>,
    by_word: HashMap<Rc<str>, Word>,
    names: Vec<(Word, Word)>,
    by_name: HashMap<(Word, Word), Name>,
    before: (u32, u32),
    /// How many bytes the words have.
    pub size: usize,
}
impl Names {
    pub fn new() -> Self {
        let mut names = Self::behind(None);
        for word in ["", "xml", XML_URI] {
            names.word(word);
        }
        names
    }
    /// Names that come behind those of a style sheet.
    pub fn behind(base: Option<Rc<Names>>) -> Self {
        let before = base.as_ref().map_or((0, 0), |base| base.count());
        Self {
            base,
            words: Vec::new(),
            by_word: HashMap::new(),
            names: Vec::new(),
            by_name: HashMap::new(),
            before,
            size: 0,
        }
    }
    /// Whether they come right behind those of a style sheet.
    pub fn is_behind(&self, base: &Rc<Names>) -> bool {
        self.base.as_ref().is_some_and(|own| Rc::ptr_eq(own, base))
    }
    fn count(&self) -> (u32, u32) {
        (
            self.before.0 + self.words.len() as u32,
            self.before.1 + self.names.len() as u32,
        )
    }
    pub fn known_word(&self, text: &str) -> Option<Word> {
        let base = self.base.as_ref().and_then(|base| base.known_word(text));
        base.or_else(|| self.by_word.get(text).copied())
    }
    pub fn word(&mut self, text: &str) -> Word {
        if let Some(known) = self.known_word(text) {
            return known;
        }
        let number = self.count().0;
        let text: Rc<str> = text.into();
        self.size += 2 * text.len() + 64;
        self.words.push(text.clone());
        self.by_word.insert(text, number);
        number
    }
    pub fn known_name(&self, space: Word, local: Word) -> Option<Name> {
        let pair = (space, local);
        let base = self.base.as_ref();
        let base = base.and_then(|base| base.known_name(space, local));
        base.or_else(|| self.by_name.get(&pair).copied())
    }
    pub fn name(&mut self, space: Word, local: Word) -> Name {
        if let Some(known) = self.known_name(space, local) {
            return known;
        }
        let number = self.count().1;
        self.size += 32;
        self.names.push((space, local));
        self.by_name.insert((space, local), number);
        number
    }
    pub fn of(&mut self, space: &str, local: &str) -> Name {
        let (space, local) = (self.word(space), self.word(local));
        self.name(space, local)
    }
    pub fn text(&self, word: Word) -> &str {
        match word.checked_sub(self.before.0) {
            Some(own) => &self.words[own as usize],
            None => self.base.as_ref().map_or("", |base| base.text(word)),
        }
    }
    /// The namespace and the local part of a name.
    pub fn parts(&self, name: Name) -> (Word, Word) {
        match name.checked_sub(self.before.1) {
            Some(own) => self.names[own as usize],
            None => self.base.as_ref().map_or((0, 0), |base| base.parts(name)),
        }
    }
    pub fn local(&self, name: Name) -> &str {
        self.text(self.parts(name).1)
    }
}

/// Whether a character can begin a name, as the fifth edition of XML 1.0 has it, without a colon.
fn begins(c: char) -> bool {
    match c {
        'a'..='z' | 'A'..='Z' | '_' => true,
        c if c < '\u{c0}' => false,
        _ => matches!(c, '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{f6}' | '\u{f8}'..='\u{2ff}'
            | '\u{370}'..='\u{37d}' | '\u{37f}'..='\u{1fff}' | '\u{200c}'..='\u{200d}'
            | '\u{2070}'..='\u{218f}' | '\u{2c00}'..='\u{2fef}' | '\u{3001}'..='\u{d7ff}'
            | '\u{f900}'..='\u{fdcf}' | '\u{fdf0}'..='\u{fffd}' | '\u{10000}'..='\u{effff}'),
    }
}
fn goes_on(c: char) -> bool {
    begins(c)
        || matches!(c, '-' | '.' | '0'..='9' | '\u{b7}' | '\u{300}'..='\u{36f}' | '\u{203f}'..='\u{2040}')
}
/// How many bytes of a name are at the start of a text, colons included.
pub fn name_length(text: &str) -> usize {
    let mut is_first = true;
    let end = text.find(|c: char| {
        let is_right = c == ':' || if is_first { begins(c) } else { goes_on(c) };
        is_first = false;
        !is_right
    });
    end.unwrap_or(text.len())
}
/// A name without a colon.
pub fn is_simple(text: &str) -> bool {
    !text.is_empty() && !text.contains(':') && name_length(text) == text.len()
}
/// The prefix, which can be empty, and the local part.
pub fn split(text: &str) -> Option<(&str, &str)> {
    let (prefix, local) = text.split_once(':').unwrap_or(("", text));
    let is_right = is_simple(local) && (is_simple(prefix) || prefix.is_empty());
    (is_right && !text.starts_with(':')).then_some((prefix, local))
}
