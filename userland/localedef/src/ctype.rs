//! LC_CTYPE: character classes, mappings, digits, and transliterations.
use crate::charmap::{sequence, Charmap, Encoded};
use crate::lexer::{Lexer, Names, Range, Token};
use crate::source::{Context, Fatal, MAX_DEPTH};
use crate::table::Table;
use bu_nls::format::{Builder, Category};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

const CLASSES: [&str; 12] = [
    "upper", "lower", "alpha", "digit", "xdigit", "space", "print", "graph", "blank", "cntrl",
    "punct", "alnum",
];
const UPPER: usize = 0;
const LOWER: usize = 1;
const ALPHA: usize = 2;
const DIGIT: usize = 3;
const XDIGIT: usize = 4;
const SPACE: usize = 5;
const PRINT: usize = 6;
const GRAPH: usize = 7;
const BLANK: usize = 8;
const CNTRL: usize = 9;
const PUNCT: usize = 10;
const ALNUM: usize = 11;

/// What each class says of the others, from the table of POSIX for LC_CTYPE:
/// the classes that its characters must be in, and those they must not.
const RULES: [(usize, &[usize], &[usize]); 12] = [
    (UPPER, &[ALPHA], &[DIGIT, SPACE, BLANK, CNTRL, PUNCT]),
    (LOWER, &[ALPHA], &[DIGIT, SPACE, BLANK, CNTRL, PUNCT]),
    (ALPHA, &[], &[DIGIT, SPACE, BLANK, CNTRL, PUNCT]),
    (
        DIGIT,
        &[],
        &[UPPER, LOWER, ALPHA, SPACE, BLANK, CNTRL, PUNCT],
    ),
    (XDIGIT, &[], &[SPACE, BLANK, CNTRL, PUNCT]),
    (SPACE, &[], &[UPPER, LOWER, ALPHA, DIGIT, XDIGIT, ALNUM]),
    (PRINT, &[], &[CNTRL]),
    (GRAPH, &[], &[CNTRL]),
    (
        BLANK,
        &[SPACE],
        &[UPPER, LOWER, ALPHA, DIGIT, XDIGIT, ALNUM],
    ),
    (
        CNTRL,
        &[],
        &[
            UPPER, LOWER, ALPHA, DIGIT, XDIGIT, PUNCT, GRAPH, PRINT, ALNUM,
        ],
    ),
    (
        PUNCT,
        &[],
        &[UPPER, LOWER, ALPHA, DIGIT, XDIGIT, CNTRL, ALNUM],
    ),
    (ALNUM, &[], &[SPACE, BLANK, CNTRL, PUNCT]),
];

/// The elements before the tables of the classes.
const FIXED: u32 = 72;

type Wide = Vec<u32>;

#[derive(Default)]
pub struct Translit {
    own: BTreeMap<Wide, Vec<Wide>>,
    included: Vec<Rc<Translit>>,
    missing: Option<(Wide, usize)>,
    ignored: Vec<[u32; 3]>,
}

impl Translit {
    /// The replacements of a text. The entries of a file count before those
    /// it includes, and a later file before an earlier one.
    fn find(&self, from: &[u32]) -> Option<&Vec<Wide>> {
        self.own
            .get(from)
            .or_else(|| self.included.iter().rev().find_map(|t| t.find(from)))
    }
    fn missing(&self) -> Option<&Wide> {
        self.missing
            .as_ref()
            .map(|(text, _)| text)
            .or_else(|| self.included.iter().rev().find_map(|t| t.missing()))
    }
    fn collect<'a>(&'a self, all: &mut BTreeMap<&'a [u32], &'a [Wide]>) {
        for (from, to) in &self.own {
            all.entry(from).or_insert(to);
        }
        for t in self.included.iter().rev() {
            t.collect(all);
        }
    }
    /// The first replacement of a character that the character map has.
    pub fn representable(&self, c: u32, charmap: &Charmap) -> Option<Vec<u8>> {
        self.find(&[c])?
            .iter()
            .filter(|text| !text.is_empty())
            .find_map(|text| encode(text, charmap))
    }
}

fn encode(text: &[u32], charmap: &Charmap) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for &c in text {
        out.extend(charmap.encode(c)?.iter());
    }
    Some(out)
}

struct Map {
    name: Vec<u8>,
    pairs: Vec<(u32, u32)>,
    defined: bool,
}

pub struct Ctype {
    /// The characters, first those up to 255 and then the others in the order
    /// the source names them, with a bit for each class they are in.
    chars: Vec<(u32, u64)>,
    index: HashMap<u32, usize>,
    classes: Vec<Vec<u8>>,
    defined: u64,
    maps: Vec<Map>,
    digits: Wide,
    outdigits: Option<Wide>,
    pub translit: Translit,
}

impl Default for Ctype {
    fn default() -> Self {
        Self {
            chars: (0..=255).map(|c| (c, 0)).collect(),
            index: (0..=255).map(|c| (c, c as usize)).collect(),
            classes: CLASSES.map(|c| c.as_bytes().to_vec()).to_vec(),
            defined: 0,
            maps: ["toupper", "tolower"]
                .map(|name| Map {
                    name: name.as_bytes().to_vec(),
                    pairs: Vec::new(),
                    defined: false,
                })
                .into(),
            digits: Vec::new(),
            outdigits: None,
            translit: Translit::default(),
        }
    }
}

impl Ctype {
    fn add(&mut self, c: u32, class: usize) {
        let at = self.number(c);
        self.chars[at].1 |= 1 << class;
    }

    /// The place of a character in the order of the source.
    fn number(&mut self, c: u32) -> usize {
        let chars = &mut self.chars;
        *self.index.entry(c).or_insert_with(|| {
            chars.push((c, 0));
            chars.len() - 1
        })
    }

    fn classes(&self, c: u32) -> u64 {
        self.index.get(&c).map_or(0, |&at| self.chars[at].1)
    }

    /// Read a section up to its end.
    pub fn section(
        &mut self,
        context: &Context<'_>,
        lexer: &mut Lexer<'_>,
        category: Category,
        depth: usize,
    ) -> Result<(), Fatal> {
        let names = context.names(None);
        let mut started = false;
        loop {
            let word = match lexer.next(&names) {
                Token::Eol => continue,
                Token::Eof => {
                    lexer.error("LC_CTYPE: premature end of file");
                    return Ok(());
                }
                Token::Word(word) => word,
                _ => {
                    syntax_error(lexer);
                    continue;
                }
            };
            let first = !std::mem::replace(&mut started, true);
            match word.as_slice() {
                b"END" => {
                    context.end(lexer, category);
                    return Ok(());
                }
                b"copy" if first => {
                    if let Some(name) = context.copied(lexer) {
                        context.copy(&name, category, depth, |context, lexer, depth| {
                            self.section(context, lexer, category, depth)
                        })?;
                    }
                }
                b"charclass" | b"charconv" => self.declare(lexer, &names, &word),
                b"class" | b"map" => match lexer.next(&names) {
                    Token::Word(name) | Token::Text(Some(name), _) => {
                        let is_class = word == b"class";
                        let at = if is_class {
                            self.class(&name, lexer)
                        } else {
                            self.map(&name)
                        };
                        if lexer.next(&names) != Token::Semicolon {
                            syntax_error(lexer);
                        } else if is_class {
                            self.members(lexer, &names, at);
                        } else {
                            self.pairs(lexer, &names, at);
                        }
                    }
                    _ => syntax_error(lexer),
                },
                b"outdigit" => {
                    if self.outdigits.is_some() {
                        lexer.error("LC_CTYPE: field `outdigit' declared more than once");
                    }
                    let mut list = Vec::new();
                    characters(lexer, &names, |c| list.push(c));
                    let all = self.outdigits.get_or_insert_default();
                    let room = 10 - all.len();
                    if list.len() > room {
                        lexer.error(
                            "LC_CTYPE: field `outdigit' does not contain exactly ten entries",
                        );
                    }
                    all.extend(list.into_iter().take(room));
                }
                b"translit_start" => {
                    lexer.finish_line(&names, garbage);
                    translit(&mut self.translit, context, lexer, depth)?;
                }
                _ => {
                    if let Some(at) = self.classes.iter().position(|c| *c == word) {
                        self.members(lexer, &names, at);
                    } else if let Some(at) = self.maps.iter().position(|m| m.name == word) {
                        self.pairs(lexer, &names, at);
                    } else {
                        syntax_error(lexer);
                    }
                }
            }
        }
    }

    fn class(&mut self, name: &[u8], lexer: &Lexer<'_>) -> usize {
        if let Some(at) = self.classes.iter().position(|c| c == name) {
            return at;
        }
        if self.classes.len() == 64 {
            lexer.error("LC_CTYPE: no more than 64 character classes are allowed");
            return 63;
        }
        self.classes.push(name.to_vec());
        self.classes.len() - 1
    }
    fn map(&mut self, name: &[u8]) -> usize {
        if let Some(at) = self.maps.iter().position(|m| m.name == name) {
            return at;
        }
        self.maps.push(Map {
            name: name.to_vec(),
            pairs: Vec::new(),
            defined: false,
        });
        self.maps.len() - 1
    }

    /// `charclass` and `charconv`: a list of new names.
    fn declare(&mut self, lexer: &mut Lexer<'_>, names: &Names<'_>, keyword: &[u8]) {
        loop {
            let (Token::Word(name) | Token::Text(Some(name), _)) = lexer.next(names) else {
                return syntax_error(lexer);
            };
            let (kind, known) = if keyword == b"charclass" {
                ("class", self.classes.contains(&name))
            } else {
                ("map", self.maps.iter().any(|m| m.name == name))
            };
            if known {
                lexer.error(
                    [
                        format!("character {kind} `").as_bytes(),
                        &name,
                        b"' already defined",
                    ]
                    .concat(),
                );
            } else if kind == "class" {
                self.class(&name, lexer);
            } else {
                self.map(&name);
            }
            match lexer.next(names) {
                Token::Semicolon => {}
                Token::Eol | Token::Eof => return,
                _ => return syntax_error(lexer),
            }
        }
    }

    fn members(&mut self, lexer: &mut Lexer<'_>, names: &Names<'_>, class: usize) {
        self.defined |= 1 << class;
        characters(lexer, names, |c| {
            self.add(c, class);
            if class == DIGIT {
                self.digits.push(c);
            }
        });
    }

    fn pairs(&mut self, lexer: &mut Lexer<'_>, names: &Names<'_>, at: usize) {
        let map = &mut self.maps[at];
        if std::mem::replace(&mut map.defined, true) {
            lexer.error([b"duplicated definition for mapping `", &map.name[..], b"'"].concat());
            return lexer.skip_line();
        }
        loop {
            // Stop at the first token that is wrong, which may end the line.
            let mut expect = |token: Token| lexer.next(names) == token;
            if !expect(Token::Open) {
                return syntax_error(lexer);
            }
            let from = lexer.next(names);
            if !is_text(&from) || lexer.next(names) != Token::Comma {
                return syntax_error(lexer);
            }
            let to = lexer.next(names);
            if !is_text(&to) || lexer.next(names) != Token::Close {
                return syntax_error(lexer);
            }
            if let (Some(from), Some(to)) = (character(&from, names), character(&to, names)) {
                self.number(from);
                self.maps[at].pairs.push((from, to));
            }
            match lexer.next(names) {
                Token::Eol | Token::Eof => return,
                Token::Semicolon if lexer.at_line_end(names) => return,
                Token::Semicolon => {}
                _ => return syntax_error(lexer),
            }
        }
    }

    /// Fill in what the source leaves out, and say what is wrong.
    pub fn complete(&mut self, context: &Context<'_>) {
        for (class, default) in [
            (UPPER, ('A'..='Z').collect::<Vec<_>>()),
            (LOWER, ('a'..='z').collect()),
            (DIGIT, ('0'..='9').collect()),
            (SPACE, "\t\n\x0b\x0c\r ".chars().collect()),
            (
                XDIGIT,
                ('0'..='9').chain('A'..='F').chain('a'..='f').collect(),
            ),
            (BLANK, vec!['\t', ' ']),
        ] {
            if self.defined & (1 << class) == 0 {
                for c in default {
                    self.add(c as u32, class);
                }
            }
        }
        let has = |bits: u64, classes: &[usize]| classes.iter().any(|c| bits >> c & 1 != 0);
        let alpha = self.defined & (1 << ALPHA) != 0;
        self.add(u32::from(b' '), PRINT);
        for (_, bits) in &mut self.chars {
            if !alpha && has(*bits, &[UPPER, LOWER]) {
                *bits |= 1 << ALPHA;
            }
            if has(*bits, &[ALPHA, DIGIT]) {
                *bits |= 1 << ALNUM;
            }
            if has(*bits, &[UPPER, LOWER, ALPHA, DIGIT, XDIGIT, PUNCT]) {
                *bits |= 1 << GRAPH | 1 << PRINT;
            }
        }
        if !self.maps[0].defined {
            self.maps[0].pairs = ('a'..='z')
                .map(|c| (c as u32, c.to_ascii_uppercase() as u32))
                .collect();
        }
        for n in 0..self.maps[0].pairs.len() {
            self.number(self.maps[0].pairs[n].0);
        }
        if !self.maps[1].defined {
            // The last character with an upper case is its lower case.
            let upper: HashMap<u32, u32> = self.maps[0].pairs.iter().copied().collect();
            let known = self.chars.iter();
            let pairs: Vec<(u32, u32)> = known
                .filter_map(|&(c, _)| Some((*upper.get(&c)?, c)))
                .collect();
            for &(from, _) in &pairs {
                self.number(from);
            }
            self.maps[1].pairs = pairs;
        }
        self.check(context);
    }

    fn check(&self, context: &Context<'_>) {
        let report = context.report;
        let complain = |c: String, class: usize, must: &str, other: usize| {
            report.error(format!(
                "character {c} in class `{}' {must} be in class `{}'",
                CLASSES[class], CLASSES[other]
            ));
        };
        let check = |bits: u64, name: &dyn Fn() -> String| {
            for (class, must, not) in RULES {
                if bits >> class & 1 == 0 {
                    continue;
                }
                for other in 0..CLASSES.len() {
                    let is_in = bits >> other & 1 != 0;
                    if !is_in && must.contains(&other) {
                        complain(name(), class, "must", other);
                    }
                    if is_in && not.contains(&other) {
                        complain(name(), class, "must not", other);
                    }
                }
            }
        };
        for &(c, bits) in &self.chars {
            check(bits, &|| {
                if c > 0xffff {
                    format!("L'\\U{c:08x}'")
                } else {
                    format!("L'\\u{c:04x}'")
                }
            });
        }
        // Then what the bytes of the character map stand for.
        for b in 0..=255u8 {
            if let Some(c) = context.charmap.decode(&[b]) {
                check(self.classes(c), &|| format!("'\\{b:o}'"));
            }
        }
        let space = self.classes(u32::from(b' '));
        let is_in = |class: usize| space >> class & 1 != 0;
        let missing = [SPACE, BLANK].into_iter().find(|&class| !is_in(class));
        let wrong = match missing {
            Some(class) => Some((class, "")),
            None => [PUNCT, GRAPH]
                .into_iter()
                .find(|&class| is_in(class))
                .map(|class| (class, " must")),
        };
        if let Some((class, must)) = wrong {
            // Once for the character, and once for its byte.
            for _ in 0..2 {
                report.error(format!(
                    "<SP> character{must} not {}in class `{}'",
                    if must.is_empty() { "" } else { "be " },
                    CLASSES[class]
                ));
            }
        }
        if !self.digits.len().is_multiple_of(10) {
            report.error("`digit' category has not entries in groups of ten");
        }
        if self.outdigits.as_ref().is_some_and(|d| d.len() < 10) {
            report.error("LC_CTYPE: field `outdigit' does not contain exactly ten entries");
        }
        if let Some(digits) = &self.outdigits {
            if digits.iter().any(|&c| context.charmap.encode(c).is_none()) {
                report.error("not all characters used in `outdigit' are available in the charmap");
            }
        }
    }

    pub fn encode(&self, context: &Context<'_>, category: Category, big: bool) -> Vec<u8> {
        let charmap = context.charmap;
        let single: Vec<u32> = (0..=255u8)
            .map(|b| charmap.decode(&[b]).unwrap_or(u32::MAX))
            .collect();
        let byte_of = |c: u32| -> Option<u8> {
            match *charmap.encode(c)? {
                [b] => Some(b),
                _ => None,
            }
        };
        let maps: Vec<HashMap<u32, u32>> = self
            .maps
            .iter()
            .map(|m| m.pairs.iter().copied().collect())
            .collect();
        let mut out = Builder::new(category, big);
        // The tables for bytes go from -128 to 255, where -1 is no byte.
        let bytes = (128..255u32)
            .map(Some)
            .chain([None])
            .chain((0..256).map(Some));
        // Bytes are in the standard classes alone, as in the reference.
        let of_byte = |b: u32| self.classes(single[b as usize]) & ((1 << CLASSES.len()) - 1);
        let bits: Vec<u8> = bytes
            .clone()
            .flat_map(|b| {
                let bits = b.map_or(0, of_byte);
                // These two tables have one order of bytes on every machine.
                [(bits >> 8) as u8, bits as u8]
            })
            .collect();
        out.bytes(&bits);
        let mut nonascii = false;
        let mut cases = Vec::new();
        for (map, fold) in [
            (&maps[0], u8::to_ascii_uppercase as fn(&u8) -> u8),
            (&maps[1], u8::to_ascii_lowercase),
        ] {
            let table: Vec<u32> = (0..=255u8)
                .map(|b| {
                    let to = map.get(&single[usize::from(b)]).and_then(|&to| byte_of(to));
                    let to = to.unwrap_or(b);
                    nonascii |= to != fold(&b);
                    u32::from(to)
                })
                .collect();
            cases.push(table);
        }
        for table in &cases {
            out.words(
                bytes
                    .clone()
                    .map(|b| b.map_or(u32::MAX, |b| table[b as usize])),
            );
            out.bytes(b"");
        }
        out.align();
        out.bytes(b"");
        for c in 0..256 {
            out.append(&(self.classes(c) as u32).to_be_bytes());
        }
        for _ in 0..4 {
            out.bytes(b"");
        }
        out.strings(&self.classes, true);
        out.align();
        let names: Vec<&[u8]> = self.maps.iter().map(|m| &m.name[..]).collect();
        out.strings(&names, true);
        out.align();
        out.bytes(&self.widths(charmap, big));
        out.words([charmap.max]);
        out.string(&charmap.name);
        for map in &maps[..2] {
            out.words((0..256).map(|c| map.get(&c).copied().unwrap_or(c)));
        }
        out.words([FIXED]);
        out.words([FIXED + self.classes.len() as u32]);
        self.write_digits(charmap, &mut out);
        self.write_translit(&mut out);
        // Programs that change letters byte by byte need to know of a map that
        // leads out of the first 128 bytes.
        let is_low = |c| charmap.encode(c).map(|bytes| bytes[0] < 128);
        let leaves_ascii = |m: &Map| {
            let mut pairs = m.pairs.iter().filter(|_| m.defined);
            pairs.any(|&(a, b)| is_low(a) == Some(true) && is_low(b) == Some(false))
        };
        let leaves = !charmap.is_ascii_compatible() || self.maps.iter().any(leaves_ascii);
        out.words([u32::from(leaves)]);
        out.words([u32::from(nonascii)]);
        for class in 0..self.classes.len() {
            // A map of the bytes in the class comes before its table.
            let mut set = [0u32; 8];
            for b in 0..256 {
                if of_byte(b as u32) >> class & 1 != 0 {
                    set[b >> 5] |= 1 << (b & 31);
                }
            }
            for word in set {
                out.word(word);
            }
            let mut table = Table::bits();
            for &(c, bits) in &self.chars {
                if bits >> class & 1 != 0 {
                    table.set_bit(c);
                }
            }
            out.bytes(&table.encode(5, false, big));
        }
        for map in &maps {
            let mut table = Table::values(0);
            for (from, _) in &self.chars {
                if let Some(to) = map.get(from) {
                    *table.slot(*from) = to.wrapping_sub(*from);
                }
            }
            out.bytes(&table.encode(0, false, big));
        }
        out.finish()
    }

    /// The columns of the printable characters in the character map.
    fn widths(&self, charmap: &Charmap, big: bool) -> Vec<u8> {
        let mut table = Table::values(0xff);
        for (c, width) in charmap.widths() {
            if c == 0 || self.classes(c) >> PRINT & 1 != 0 {
                *table.slot(c) = if c == 0 { 0 } else { u32::from(width) };
            }
        }
        let mut bytes = table.encode(0, true, big);
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        bytes
    }

    fn write_digits(&self, charmap: &Charmap, out: &mut Builder) {
        let ascii: Wide = (0x30..0x3a).collect();
        let sets: Vec<&[u32]> = self.digits.chunks_exact(10).collect();
        let mut encoded: Vec<Vec<Vec<u8>>> = Vec::new();
        for set in &sets {
            let digits = set.iter().map(|&c| charmap.encode(c).map(|b| b.to_vec()));
            if let Some(digits) = digits.collect() {
                encoded.push(digits);
            }
        }
        if encoded.is_empty() {
            encoded.push((b'0'..=b'9').map(|b| vec![b]).collect());
        }
        out.words([encoded.len() as u32]);
        for n in 0..10 {
            let all: Vec<&Vec<u8>> = encoded.iter().map(|set| &set[n]).collect();
            out.strings(&all, false);
        }
        out.words([sets.len() as u32]);
        for n in 0..10 {
            out.words(sets.iter().map(|set| set[n]));
        }
        let chosen = self.outdigits.as_ref().unwrap_or(&ascii);
        let digit = |n: usize| chosen.get(n).copied().unwrap_or(ascii[n]);
        for n in 0..10 {
            out.string(charmap.encode(digit(n)).unwrap_or(b"?"));
        }
        for n in 0..10 {
            out.words([digit(n)]);
        }
    }

    fn write_translit(&self, out: &mut Builder) {
        let mut all = BTreeMap::new();
        self.translit.collect(&mut all);
        let mut from_index = Vec::new();
        let mut from = Vec::new();
        let mut to_index = Vec::new();
        let mut to = Vec::new();
        for (text, choices) in all {
            from_index.push(from.len() as u32);
            from.extend(text);
            from.push(0);
            to_index.push(to.len() as u32);
            for choice in choices.iter().filter(|choice| !choice.is_empty()) {
                to.extend(choice);
                to.push(0);
            }
            to.push(0);
        }
        out.words([from_index.len() as u32]);
        out.words(from_index);
        out.words(from);
        out.words(to_index);
        out.words(to);
        let missing = self.translit.missing().map_or(&[][..], Vec::as_slice);
        out.words([missing.len() as u32]);
        out.words(missing.iter().copied());
        out.words([self.translit.ignored.len() as u32]);
        out.words(self.translit.ignored.iter().flatten().copied());
    }
}

pub fn garbage(lexer: &Lexer<'_>) {
    lexer.error("trailing garbage at end of line");
}

fn syntax_error(lexer: &mut Lexer<'_>) {
    lexer.error("LC_CTYPE: syntax error");
    lexer.skip_line();
}

/// The character that a token names, if the source tells its code point.
pub fn character(token: &Token, names: &Names<'_>) -> Option<u32> {
    match token {
        Token::Code(c) => Some(*c),
        Token::Symbol(name) => names
            .repertoire
            .code(name)
            .or_else(|| names.charmap.decode(names.charmap.named(name)?)),
        Token::Bytes(bytes) => names.charmap.decode(bytes),
        _ => None,
    }
}

/// A list of characters and ranges of them, up to the end of its line.
fn characters(lexer: &mut Lexer<'_>, names: &Names<'_>, mut each: impl FnMut(u32)) {
    let mut last = Token::Semicolon;
    loop {
        match lexer.next(names) {
            Token::Eol | Token::Eof => return,
            token @ (Token::Code(_) | Token::Symbol(_) | Token::Bytes(_))
                if last == Token::Semicolon =>
            {
                if let Some(c) = character(&token, names) {
                    each(c);
                }
                last = token;
            }
            Token::Semicolon if last != Token::Semicolon => last = Token::Semicolon,
            Token::Range(range)
                if matches!(last, Token::Code(_) | Token::Symbol(_) | Token::Bytes(_)) =>
            {
                let to = lexer.next(names);
                let from = std::mem::replace(&mut last, Token::Eol);
                match to {
                    Token::Eol | Token::Eof => return,
                    Token::Semicolon => last = Token::Semicolon,
                    _ => {}
                }
                expand(lexer, names, &from, &to, range, &mut each);
            }
            _ => return syntax_error(lexer),
        }
    }
}

/// The characters after the first one of a range.
fn expand(
    lexer: &Lexer<'_>,
    names: &Names<'_>,
    from: &Token,
    to: &Token,
    range: Range,
    each: &mut impl FnMut(u32),
) {
    match (from, to) {
        (&Token::Code(from), &Token::Code(to)) => {
            let step = match range {
                Range::Hexadecimal(step) => step,
                Range::Decimal(_) | Range::Absolute => {
                    lexer.error(
                        "with UCS range values one must use the hexadecimal symbolic ellipsis `..'",
                    );
                    1
                }
            };
            if to < from {
                return lexer.error(format!(
                    "to-value <U{to:04X}> of range is smaller than from-value <U{from:04X}>"
                ));
            }
            if to > 0x10_ffff {
                return lexer.error("value out of range");
            }
            (from..=to)
                .step_by(step.max(1) as usize)
                .skip(1)
                .for_each(each);
        }
        (Token::Symbol(from), Token::Symbol(to)) => {
            let Some(list) = sequence(from, to, matches!(range, Range::Hexadecimal(_))) else {
                return lexer.error(
                    [
                        b"`",
                        &from[..],
                        b"' and `",
                        to,
                        b"' are not valid names for symbolic range",
                    ]
                    .concat(),
                );
            };
            list.into_iter()
                .skip(1)
                .filter_map(|name| character(&Token::Symbol(name), names))
                .for_each(each);
        }
        (Token::Bytes(from), Token::Bytes(to)) => {
            if range != Range::Absolute {
                lexer.error(
                    "with character code range values one must use the absolute ellipsis `...'",
                );
            }
            let (Some(from), Some(to)) = (Encoded::new(from), Encoded::new(to)) else {
                return lexer.error("value out of range");
            };
            names.charmap.between(from, to).skip(1).for_each(each);
        }
        _ => lexer.error("ellipsis range must be marked by two operands of same type"),
    }
}

/// Whether this token stands for one or more characters.
fn is_text(token: &Token) -> bool {
    matches!(
        token,
        Token::Code(_) | Token::Symbol(_) | Token::Bytes(_) | Token::Text(..)
    )
}

fn wide(token: Token, names: &Names<'_>) -> Option<Wide> {
    match token {
        Token::Text(_, wide) => wide,
        token => Some(vec![character(&token, names)?]),
    }
}

/// One replacement, of strings and characters up to the next semicolon, and
/// the token after it. A string that the character map has not is no
/// replacement. A character is one all the same, as in the reference.
fn choice(mut token: Token, lexer: &mut Lexer<'_>, names: &Names<'_>) -> (Option<Wide>, Token) {
    let mut out = Some(Vec::new());
    while is_text(&token) {
        let is_missing = matches!(token, Token::Text(None, _));
        match (wide(token, names), out.as_mut()) {
            (Some(more), Some(out)) if !is_missing => out.extend(more),
            _ => out = None,
        }
        token = lexer.next(names);
    }
    (out, token)
}

/// The lines between `translit_start` and `translit_end`.
fn translit(
    table: &mut Translit,
    context: &Context<'_>,
    lexer: &mut Lexer<'_>,
    depth: usize,
) -> Result<(), Fatal> {
    let names = context.names(None);
    loop {
        match lexer.next(&names) {
            Token::Eol => {}
            Token::Eof => {
                lexer.error("LC_CTYPE: `translit_start' section does not end with `translit_end'");
                return Ok(());
            }
            Token::Word(word) => match word.as_slice() {
                b"translit_end" => {
                    lexer.finish_line(&names, garbage);
                    return Ok(());
                }
                b"include" => {
                    let file = lexer.next(&names);
                    let is_file = matches!(file, Token::Text(Some(_), _));
                    if !is_file || lexer.next(&names) != Token::Semicolon {
                        syntax_error(lexer);
                        continue;
                    }
                    let (Token::Text(Some(file), _), Token::Text(..)) = (file, lexer.next(&names))
                    else {
                        syntax_error(lexer);
                        continue;
                    };
                    lexer.finish_line(&names, garbage);
                    if depth == MAX_DEPTH {
                        lexer.error("LC_CTYPE: too many files include one another");
                        continue;
                    }
                    table
                        .included
                        .push(Rc::new(included(&file, context, depth + 1)?));
                }
                b"default_missing" => default_missing(table, lexer, &names),
                b"translit_ignore" => ignore(table, lexer, &names),
                _ => syntax_error(lexer),
            },
            token if is_text(&token) && !matches!(token, Token::Text(None, _)) => {
                let from = wide(token, &names);
                let mut choices = Vec::new();
                let is_right = loop {
                    let next = lexer.next(&names);
                    if !is_text(&next) {
                        break false;
                    }
                    let (choice, after) = choice(next, lexer, &names);
                    choices.push(choice.unwrap_or_default());
                    match after {
                        Token::Eol | Token::Eof => break true,
                        Token::Semicolon => {}
                        _ => break false,
                    }
                };
                if !is_right {
                    syntax_error(lexer);
                } else if let Some(from) = from.filter(|f| !f.is_empty()) {
                    table.own.entry(from).or_insert(choices);
                }
            }
            _ => syntax_error(lexer),
        }
    }
}

fn default_missing(table: &mut Translit, lexer: &mut Lexer<'_>, names: &Names<'_>) {
    let line = lexer.line;
    let mut token = lexer.next(names);
    let mut found = None;
    loop {
        let (choice, after) = choice(token, lexer, names);
        if found.is_none() {
            found = choice.filter(|c| !c.is_empty());
        }
        match after {
            Token::Eol | Token::Eof => break,
            Token::Semicolon => token = lexer.next(names),
            _ => return syntax_error(lexer),
        }
    }
    let at = |message: &str, line: usize| lexer.report.source(&lexer.file, line, message);
    match (&table.missing, found) {
        (_, None) => at(
            "LC_CTYPE: no representable `default_missing' definition found",
            line,
        ),
        (Some((_, before)), Some(_)) => {
            at("LC_CTYPE: duplicate `default_missing' definition", line);
            at("[error] previous definition was here", *before);
        }
        (None, Some(text)) => table.missing = Some((text, line)),
    }
}

fn ignore(table: &mut Translit, lexer: &mut Lexer<'_>, names: &Names<'_>) {
    loop {
        let token = lexer.next(names);
        if token == Token::Eol || token == Token::Eof {
            return;
        }
        let from = character(&token, names);
        if from.is_none() && !matches!(token, Token::Code(_) | Token::Symbol(_)) {
            return syntax_error(lexer);
        }
        let mut next = lexer.next(names);
        if let Token::Range(range) = next {
            let to = character(&lexer.next(names), names);
            let step = match range {
                Range::Hexadecimal(step) | Range::Decimal(step) => step.max(1),
                Range::Absolute => 1,
            };
            if let (Some(from), Some(to)) = (from, to) {
                if from > to {
                    lexer.error(format!(
                        "to-value <U{to:04X}> of range is smaller than from-value <U{from:04X}>"
                    ));
                } else {
                    table.ignored.push([from, to, step]);
                }
            }
            next = lexer.next(names);
        } else if let Some(c) = from {
            table.ignored.push([c, c, 1]);
        }
        match next {
            Token::Semicolon => {}
            Token::Eol | Token::Eof => return,
            _ => return syntax_error(lexer),
        }
    }
}

/// The transliterations in the LC_CTYPE section of another locale.
pub fn included(name: &[u8], context: &Context<'_>, depth: usize) -> Result<Translit, Fatal> {
    let mut other = Ctype::default();
    let category = Category::named(b"LC_CTYPE").ok_or(Fatal)?;
    context.copy(name, category, depth, |context, lexer, depth| {
        other.section(context, lexer, category, depth)
    })?;
    Ok(other.translit)
}
