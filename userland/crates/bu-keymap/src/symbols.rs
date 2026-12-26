//! The names of actions and characters, and the numbers a console takes for
//! them. symbols.txt holds the lists.
use std::{collections::HashMap, sync::OnceLock};

/// An action that does nothing: a key without a binding.
pub const HOLE: u16 = 0x0200;
/// Actions of this type are letters, which Caps Lock acts on.
pub const LETTER: u16 = 0x0b00;
/// Actions of this type send Escape before the character, or set its high bit.
pub const META: u16 = 0x0800;
/// Actions of this type send a function key's string.
pub const FUNCTION: u16 = 0x0100;
/// An action from here up is a character: its Unicode value with these bits
/// turned over.
pub const UNICODE: u16 = 0xf000;
/// The first number that stands for a character that way.
const CHARACTERS: u16 = 0x1000;

pub struct Charset {
    pub name: &'static str,
    /// The character of each byte that has a name, and its name here.
    bytes: Vec<(u8, u32, Option<&'static str>)>,
}

impl Charset {
    fn character(&self, byte: u8) -> Option<u32> {
        self.bytes.iter().find(|b| b.0 == byte).map(|b| b.1)
    }
    fn byte(&self, character: u32) -> Option<u8> {
        self.bytes.iter().find(|b| b.1 == character).map(|b| b.0)
    }
}

pub struct Symbols {
    /// Each action with a name, in order.
    pub actions: Vec<(u16, &'static str)>,
    /// Another name, and the one it stands for.
    pub synonyms: Vec<(&'static str, &'static str)>,
    charsets: Vec<Charset>,
    /// The lines of `compose as usual`.
    pub compose: Vec<[u32; 3]>,
    action: HashMap<&'static str, u16>,
    character: HashMap<&'static str, u32>,
    synonym: HashMap<&'static str, &'static str>,
    named: HashMap<u32, &'static str>,
}

fn hex(text: &str) -> Option<u32> {
    u32::from_str_radix(text, 16).ok()
}

impl Symbols {
    fn read(text: &'static str) -> Option<Self> {
        let mut actions = Vec::new();
        let mut characters = Vec::new();
        let mut synonyms = Vec::new();
        let mut charsets = Vec::new();
        let mut compose = Vec::new();
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            let (first, rest) = line.split_once(' ')?;
            match first {
                "=" => synonyms.push(rest.split_once(' ')?),
                "charset" => {
                    let mut words = rest.split(' ');
                    let name = words.next()?;
                    let bytes = words
                        .map(|word| {
                            let (byte, code) = word.split_once(':')?;
                            let (code, own) = match code.split_once('=') {
                                Some((code, own)) => (code, Some(own)),
                                None => (code, None),
                            };
                            Some((hex(byte)? as u8, hex(code)?, own))
                        })
                        .collect::<Option<_>>()?;
                    charsets.push(Charset { name, bytes });
                }
                "compose" => {
                    let mut codes = rest.split(' ').map(hex);
                    compose.push([codes.next()??, codes.next()??, codes.next()??]);
                }
                _ => match first.strip_prefix("U+") {
                    Some(code) => characters.push((hex(code)?, rest)),
                    None => actions.push((hex(first)? as u16, rest)),
                },
            }
        }
        // The bytes from 0x80 up are characters, so the lists of those name them.
        let bytes = 0x80..0x100;
        let actions_only = actions.iter().filter(|(code, _)| !bytes.contains(code));
        // The first of two characters with one name is the one it means.
        let mut character = HashMap::new();
        for &(code, name) in &characters {
            character.entry(name).or_insert(code);
        }
        Some(Self {
            action: actions_only.map(|&(code, name)| (name, code)).collect(),
            named: characters.iter().copied().collect(),
            synonym: synonyms.iter().copied().collect(),
            character,
            actions,
            synonyms,
            charsets,
            compose,
        })
    }
}

pub fn symbols() -> &'static Symbols {
    static SYMBOLS: OnceLock<Symbols> = OnceLock::new();
    SYMBOLS.get_or_init(|| Symbols::read(include_str!("symbols.txt")).expect("symbols.txt"))
}

/// The console a text is for: whether it takes Unicode, and the character set
/// that the text names.
#[derive(Clone, Copy, Default)]
pub struct Encoding {
    pub unicode: bool,
    charset: Option<usize>,
}

/// Where a name is looked for when the character set of the text lacks it.
const FALLBACK: [&str; 5] = [
    "iso-8859-1",
    "iso-8859-15",
    "iso-8859-2",
    "iso-8859-3",
    "iso-8859-4",
];

impl Encoding {
    pub fn new(unicode: bool) -> Self {
        Self {
            unicode,
            charset: None,
        }
    }

    /// Use the character set `name`. False if there is none of that name.
    pub fn set_charset(&mut self, name: &[u8]) -> bool {
        let found = symbols()
            .charsets
            .iter()
            .position(|c| c.name.as_bytes().eq_ignore_ascii_case(name));
        self.charset = found.or(self.charset);
        found.is_some()
    }

    fn named(&self) -> Option<&'static Charset> {
        self.charset.map(|i| &symbols().charsets[i])
    }

    /// The character set, or else Latin-1.
    fn charset(&self) -> &'static Charset {
        self.named().unwrap_or(&symbols().charsets[0])
    }

    /// Latin-1's own bytes stay as they are when the text asks for it.
    fn is_latin1(&self) -> bool {
        self.charset == Some(0)
    }

    fn byte(&self, character: u32) -> Option<u8> {
        if character < 0x80 {
            return Some(character as u8);
        }
        let all = &symbols().charsets;
        let rest = FALLBACK
            .iter()
            .filter_map(|n| all.iter().find(|c| c.name == *n));
        let mut sets = self.named().into_iter().chain(rest);
        sets.find_map(|set| set.byte(character))
    }

    /// The action that types a character, if this console has one.
    pub fn typing(&self, character: u32) -> Option<u16> {
        if !self.unicode {
            return self.byte(character).map(u16::from);
        }
        match character {
            0..0x80 => Some(character as u16),
            0x80..0x100 if self.is_latin1() => Some(character as u16),
            0x80..0xf000 => Some(character as u16 ^ UNICODE),
            _ => None,
        }
    }

    /// Whether a number from 0x80 to 0xff is a byte of the character set and
    /// not an action.
    pub fn reads_bytes(&self) -> bool {
        self.unicode && !self.is_latin1()
    }

    /// The action that a number in the text stands for.
    pub fn number(&self, n: u32) -> Option<u16> {
        let code = u16::try_from(n).ok()?;
        if code >= CHARACTERS {
            return self.typing((code ^ UNICODE).into());
        }
        if self.reads_bytes() && (0x80..0x100).contains(&code) {
            // A byte without a name stays as it is.
            let character = self.charset().character(code as u8);
            return character.map_or(Some(code), |c| self.typing(c));
        }
        Some(code)
    }

    /// The action of a name.
    pub fn action(&self, name: &[u8]) -> Option<u16> {
        let table = symbols();
        let name = std::str::from_utf8(name).ok()?;
        let own = |name: &str| {
            let bytes = &self.named()?.bytes;
            let by_name = bytes.iter().find(|b| b.2 == Some(name));
            by_name
                .or_else(|| {
                    bytes
                        .iter()
                        .find(|b| b.2.is_none() && table.named.get(&b.1) == Some(&name))
                })
                .map(|b| b.1)
        };
        if let Some(code) = own(name).and_then(|c| self.typing(c)) {
            return Some(code);
        }
        let name = table.synonym.get(name).copied().unwrap_or(name);
        if let Some(&code) = table.action.get(name) {
            return Some(code);
        }
        if let Some(character) = own(name).or_else(|| table.character.get(name).copied()) {
            return self.typing(character);
        }
        // Meta_ goes with a character of the 8-bit set too.
        let base = name.strip_prefix("Meta_")?;
        let base = table.synonym.get(base).copied().unwrap_or(base);
        if let Some(code) = table.action.get(base).filter(|code| **code < 0x80) {
            return Some(META | code);
        }
        let character = own(base).or_else(|| table.character.get(base).copied())?;
        Some(META | u16::from(self.byte(character)?))
    }

    /// `+` before a symbol: the letter, which Caps Lock acts on.
    pub fn letter(&self, code: u16) -> u16 {
        match code {
            0..0x100 => LETTER | code,
            _ if self.unicode && (0x80..0x100).contains(&(code ^ UNICODE)) => {
                LETTER | (code ^ UNICODE)
            }
            _ => code,
        }
    }

    /// The character that an action types, for a compose line.
    pub fn typed(&self, code: u16) -> Option<u32> {
        match code {
            0..0x100 => Some(code.into()),
            CHARACTERS.. => Some((code ^ UNICODE).into()),
            _ if code & 0xff00 == LETTER => Some((code & 0xff).into()),
            _ => None,
        }
    }

    /// The name of a character, or its U+ number.
    fn character_name(&self, character: u32) -> String {
        match symbols().named.get(&character) {
            Some(name) => (*name).to_owned(),
            None => format!("U+{character:04x}"),
        }
    }

    /// The symbol of an action. Two characters can have one name, as U+00B5 and
    /// U+03BC have `mu`, and a character set can give a name to another one, so
    /// a character whose name does not read back has its number.
    pub fn symbol(&self, code: u16) -> String {
        let name = self.name(code);
        let Some(character) = self.typed(code) else {
            return name;
        };
        // An action without a name has its number already, and an 8-bit console
        // has none for a character over 0xff.
        if name.starts_with("0x") || !self.unicode && character > 0xff {
            return name;
        }
        let bare = name.strip_prefix('+').unwrap_or(&name);
        let read = self.action(bare.as_bytes()).and_then(|c| self.typed(c));
        if read == Some(character) {
            return name;
        }
        let letter = if code & 0xff00 == LETTER { "+" } else { "" };
        match self.unicode {
            true => format!("{letter}U+{character:04x}"),
            false => format!("{letter}0x{character:04x}"),
        }
    }

    fn name(&self, code: u16) -> String {
        let table = symbols();
        if code >= CHARACTERS {
            return self.character_name((code ^ UNICODE).into());
        }
        let low = code as u8;
        let named = match code & 0xff00 {
            0 | LETTER if low >= 0x80 => {
                let entry = self.charset().bytes.iter().find(|b| b.0 == low);
                entry.and_then(|b| b.2.or_else(|| table.named.get(&b.1).copied()))
            }
            0 | LETTER => Some(table.actions[usize::from(low)].1),
            _ => {
                let found = table.actions.binary_search_by_key(&code, |a| a.0);
                found.ok().map(|i| table.actions[i].1)
            }
        };
        match named {
            Some(name) if code & 0xff00 == LETTER => format!("+{name}"),
            Some(name) => name.to_owned(),
            None => format!("0x{code:04x}"),
        }
    }

    /// The number of an action, as keymaps(5) writes one.
    pub fn numeral(code: u16) -> String {
        match code {
            CHARACTERS.. => format!("U+{:04x}", code ^ UNICODE),
            _ if code & 0xff00 == LETTER => format!("+0x{code:04x}"),
            _ => format!("0x{code:04x}"),
        }
    }
}

/// The letter that a plain or a `+` action types, if it is one of A to Z.
pub fn latin_letter(code: u16) -> Option<u8> {
    let low = code as u8;
    (matches!(code & 0xff00, 0 | LETTER) && low.is_ascii_alphabetic()).then_some(low)
}

/// The Meta form of an action, for `alt_is_meta`.
pub fn meta(code: u16) -> Option<u16> {
    (matches!(code & 0xff00, 0 | LETTER) && code & 0xff < 0x80).then_some(META | (code & 0xff))
}

const SHIFT: u8 = 1;
const CONTROL: u8 = 4;
pub const ALT: u8 = 8;

/// What a key bound to `code` alone does under the modifiers of `map`.
pub fn expanded(code: u16, map: u8) -> u16 {
    let Some(letter) = latin_letter(code) else {
        return code;
    };
    let shifted = if map & SHIFT != 0 {
        letter ^ 0x20
    } else {
        letter
    };
    let alt = map & ALT != 0;
    match (map & CONTROL != 0, alt) {
        (true, _) => (letter & 0x1f) as u16 | if alt { META } else { 0 },
        (false, true) => META | u16::from(shifted),
        (false, false) => LETTER | u16::from(shifted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_is_named_by_the_set_and_the_mode() {
        let mut e = Encoding::new(true);
        assert_eq!(e.action(b"eacute"), Some(0xf0e9));
        assert_eq!(e.number(0xe9), Some(0xf0e9));
        assert_eq!(e.action(b"euro"), Some(0xd0ac));
        assert!(e.set_charset(b"ISO-8859-2"));
        assert_eq!(e.number(0xb1), Some(0x0105 ^ 0xf000));
        assert!(e.set_charset(b"iso-8859-1"));
        assert_eq!(e.action(b"eacute"), Some(0xe9));
        assert!(!e.set_charset(b"nope"));
        // A console in 8-bit mode takes the byte of the set, or of the first
        // set after it that has the character.
        let mut e = Encoding::new(false);
        assert_eq!(e.action(b"euro"), Some(0xa4));
        assert_eq!(e.action(b"aogonek"), Some(0xb1));
        assert_eq!(e.action(b"Alpha"), None);
        assert!(e.set_charset(b"iso-8859-7"));
        assert_eq!(e.action(b"Alpha"), Some(0xc1));
        assert_eq!(e.symbol(0xc1), "Alpha");
    }

    #[test]
    fn a_name_reads_back_as_its_action() {
        let e = Encoding::new(true);
        for &(code, name) in &symbols().actions {
            if (0x80..0x100).contains(&code) {
                continue;
            }
            assert_eq!(e.action(name.as_bytes()), Some(code), "{name}");
        }
        for &(name, _) in &symbols().synonyms {
            assert!(e.action(name.as_bytes()).is_some(), "{name}");
        }
        assert_eq!(e.symbol(0x0b61), "+a");
        assert_eq!(e.symbol(0xf430), "cyrillic_small_letter_a");
        assert_eq!(e.symbol(0x0ce0), "0x0ce0");
        assert_eq!(e.symbol(0x0091), "0x0091");
        assert_eq!(e.symbol(0xf0b5), "mu");
        assert_eq!(e.symbol(0xf3bc), "U+03bc");
        let mut greek = e;
        assert!(greek.set_charset(b"iso-8859-7"));
        assert_eq!(greek.symbol(0xf3bc), "mu");
        assert_eq!(greek.symbol(0xf0b5), "U+00b5");
    }
}
