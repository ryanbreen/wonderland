//! Shell patterns, POSIX.1-2024 XCU 2.14. Text matches by character of the
//! locale. Where the pattern or the text is not valid UTF-8, it matches byte
//! by byte.
#![forbid(unsafe_code)]
mod program;
mod quick;
mod text;
pub use bu_bytes::Charset;
use bu_bytes::Unit;
use bu_collate::Collation;
use bu_locale::Class;
use program::Program;
pub use quick::Quick;
pub use text::{Text, EMPTY, QUOTED, SPLIT};
use std::{
    borrow::Cow, cell::OnceCell, ffi::OsString, fs, ops::Range, os::unix::ffi::OsStrExt,
    path::Path, rc::Rc,
};

#[derive(Clone)]
enum Token {
    One(Unit),
    Any,
    Many,
    Set {
        negated: bool,
        items: Vec<Element>,
    },
    /// A list of patterns in `?(...)`, `*(...)`, `+(...)`, `@(...)`, or
    /// `!(...)`.
    Group {
        kind: char,
        options: Vec<Vec<Token>>,
    },
}

#[derive(Clone)]
enum Element {
    Span(Span),
    Class(Class),
}

/// The characters from one to another, with both.
#[derive(Clone)]
struct Span {
    low: Unit,
    high: Unit,
    ranges: Ranges,
    /// Nothing where the numbers of the characters decide.
    collation: Option<Rc<Collation>>,
    /// Whether the characters of the text come with their case.
    folds: bool,
}

impl Span {
    fn new(low: Unit, high: Unit, ranges: Ranges) -> Self {
        Self {
            low,
            high,
            ranges,
            collation: None,
            folds: false,
        }
    }

    fn has(&self, unit: Unit) -> bool {
        let unit = if self.folds { fold(unit) } else { unit };
        match (self.low, self.high, unit) {
            (Unit::Scalar(low), Unit::Scalar(high), Unit::Scalar(c)) => {
                // The ends can be in order by their numbers alone.
                let is_in = self.are_ordered(low, c) && self.are_ordered(c, high);
                is_in && self.are_ordered(low, high)
            }
            (low, high, unit) => match (byte(low), byte(high), byte(unit)) {
                (Some(low), Some(high), Some(b)) => low <= b && b <= high,
                _ => low == unit,
            },
        }
    }

    fn are_ordered(&self, a: char, b: char) -> bool {
        match &self.collation {
            Some(collation) if self.ranges == Ranges::Localized || a.max(b) > '\u{ff}' => {
                let (mut one, mut other) = ([0; 4], [0; 4]);
                let (a, b) = (a.encode_utf8(&mut one), b.encode_utf8(&mut other));
                collation.compare(a.as_bytes(), b.as_bytes()).is_le()
            }
            _ => a <= b,
        }
    }
}

/// The byte of a character that has only one.
fn byte(unit: Unit) -> Option<u8> {
    match unit {
        Unit::Scalar(c) => c.is_ascii().then_some(c as u8),
        Unit::Invalid(b) => Some(b),
    }
}

impl Token {
    fn matches(&self, unit: Unit) -> bool {
        match self {
            Self::One(own) => *own == unit,
            Self::Any | Self::Many => true,
            Self::Set { negated, items } => {
                let found = items.iter().any(|item| match (item, unit) {
                    (Element::Span(span), _) => span.has(unit),
                    (Element::Class(class), Unit::Scalar(c)) => class.matches(c),
                    (Element::Class(_), Unit::Invalid(_)) => false,
                });
                found != *negated
            }
            Self::Group { .. } => false,
        }
    }
}

/// Groups inside this many others are ordinary text.
const MOST_GROUPS: usize = 64;

/// The place of the `)` for each `(` that has one, and 0 elsewhere.
fn closings(chars: &[Char]) -> Vec<usize> {
    let mut closings = vec![0; chars.len()];
    let mut open = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let start = i;
        i = next_char(chars, i);
        match chars[start] {
            (Unit::Scalar('('), false) => open.push(start),
            (Unit::Scalar(')'), false) => {
                if let Some(open) = open.pop() {
                    closings[open] = start;
                }
            }
            _ => {}
        }
    }
    closings
}

/// Where the character, escape, or bracket expression at `i` ends.
fn next_char(chars: &[Char], i: usize) -> usize {
    match chars[i] {
        (Unit::Scalar('\\'), false) => (i + 2).min(chars.len()),
        (Unit::Scalar('['), false) => set(&chars[i + 1..]).map_or(i + 1, |(_, len)| i + 1 + len),
        _ => i + 1,
    }
}

/// The patterns between the parentheses of a group.
fn options(
    chars: &[Char],
    range: Range<usize>,
    closings: &[usize],
    depth: usize,
) -> Vec<Vec<Token>> {
    let mut options = Vec::new();
    let mut start = range.start;
    let mut i = start;
    while i < range.end {
        match chars[i] {
            (Unit::Scalar('('), false) if closings[i] != 0 => i = closings[i] + 1,
            (Unit::Scalar('|'), false) => {
                options.push(tokens(chars, start..i, closings, depth));
                i += 1;
                start = i;
            }
            _ => i = next_char(chars, i),
        }
    }
    options.push(tokens(chars, start..range.end, closings, depth));
    options
}

/// Read a pattern. `closings` is empty where there are no groups.
fn tokens(chars: &[Char], range: Range<usize>, closings: &[usize], depth: usize) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut i = range.start;
    while i < range.end {
        let (unit, quoted) = chars[i];
        i += 1;
        let special = unit.scalar().filter(|_| !quoted);
        let kind = special.filter(|c| "?*+@!".contains(*c));
        let close = closings.get(i).filter(|&&close| close != 0);
        if let (Some(kind), Some(&close)) = (kind.filter(|_| depth < MOST_GROUPS), close) {
            let options = options(chars, i + 1..close, closings, depth + 1);
            tokens.push(Token::Group { kind, options });
            i = close + 1;
            continue;
        }
        // From a group without an end on, a pattern is ordinary text.
        let open = chars.get(i) == Some(&(Unit::Scalar('('), false));
        if kind.is_some() && open && closings.get(i) == Some(&0) {
            let rest = &chars[i - 1..range.end];
            tokens.extend(rest.iter().map(|(unit, _)| Token::One(*unit)));
            break;
        }
        tokens.push(match special {
            Some('*') => {
                if matches!(tokens.last(), Some(Token::Many)) {
                    continue;
                }
                Token::Many
            }
            Some('?') => Token::Any,
            Some('[') => match set(&chars[i..range.end]) {
                Some((token, len)) => {
                    i += len;
                    token
                }
                None => Token::One(unit),
            },
            Some('\\') if i < range.end => {
                i += 1;
                Token::One(chars[i - 1].0)
            }
            _ => Token::One(unit),
        });
    }
    tokens
}

/// Give the ranges the order that the locale has for characters.
fn localize(tokens: &mut [Token], ranges: Ranges, collation: &dyn Fn() -> Rc<Collation>) {
    for token in tokens {
        match token {
            Token::Set { items, .. } => {
                for item in items {
                    let Element::Span(span) = item else { continue };
                    if span.low != span.high && span.ranges != Ranges::Numbered {
                        if ranges == Ranges::Localized {
                            span.ranges = ranges;
                        }
                        span.collation = Some(collation()).filter(|c| c.weights().is_some());
                    }
                }
            }
            Token::Group { options, .. } => {
                for tokens in options {
                    localize(tokens, ranges, collation);
                }
            }
            _ => {}
        }
    }
}

/// The same tokens for text that is reversed.
fn reversed(tokens: &[Token]) -> Vec<Token> {
    let turn = |token: &Token| match token {
        Token::Group { kind, options } => Token::Group {
            kind: *kind,
            options: options.iter().map(|tokens| reversed(tokens)).collect(),
        },
        token => token.clone(),
    };
    tokens.iter().rev().map(turn).collect()
}

/// Whether a part needs the case of a letter also where that does not matter,
/// for `[:upper:]` and `[:lower:]`.
fn needs_case(token: &Token) -> bool {
    match token {
        Token::Set { items, .. } => items
            .iter()
            .any(|item| matches!(item, Element::Class(Class::Upper | Class::Lower))),
        Token::Group { options, .. } => options.iter().flatten().any(needs_case),
        _ => false,
    }
}

/// Let parts take the characters of a text with their case.
fn take_case(tokens: &mut [Token]) {
    for token in tokens {
        match token {
            Token::One(unit) => {
                let mut span = Span::new(*unit, *unit, Ranges::Numbered);
                span.folds = true;
                *token = Token::Set {
                    negated: false,
                    items: vec![Element::Span(span)],
                };
            }
            Token::Set { items, .. } => {
                for item in items {
                    if let Element::Span(span) = item {
                        span.folds = true;
                    }
                }
            }
            Token::Group { options, .. } => options.iter_mut().for_each(|t| take_case(t)),
            Token::Any | Token::Many => {}
        }
    }
}

/// A character without its case.
fn fold(unit: Unit) -> Unit {
    let Unit::Scalar(c) = unit else { return unit };
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(lower), None) => Unit::Scalar(lower),
        _ => unit,
    }
}

pub struct Pattern {
    /// The whole pattern, when it is text without special characters. It has
    /// no tokens then.
    own: Option<Vec<u8>>,
    tokens: Vec<Token>,
    charset: Charset,
    /// Whether the case of letters does not matter.
    folds: bool,
    /// Whether the characters of a text keep their case even so.
    cased: bool,
    /// The pattern as it was written, unless `own` has it.
    source: Vec<Char>,
    /// The same pattern for the bytes of a text.
    bytes: OnceCell<Box<Pattern>>,
    /// What follows a pattern with groups, from its start and from its end.
    programs: [OnceCell<Program>; 2],
}

/// What decides which characters a range such as `a-z` has.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Ranges {
    /// The numbers of the characters.
    #[default]
    Numbered,
    /// The same between the first 256 of them, and the locale for others.
    Mixed,
    /// The locale.
    Localized,
}

/// What a pattern can have, and what it does with letters.
#[derive(Clone, Copy, Debug, Default)]
pub struct Rules {
    pub charset: Charset,
    /// Groups such as `@(a|b)`.
    pub groups: bool,
    pub folds: bool,
    pub ranges: Ranges,
}

/// How pathnames are found.
#[derive(Clone, Debug, Default)]
pub struct Paths {
    pub rules: Rules,
    /// Patterns match names that begin with a period.
    pub dots: bool,
    /// `**` matches directories at any depth.
    pub deep: bool,
    /// A pattern that begins with a period matches `.` and `..` too.
    pub itself: bool,
}

/// A character and whether quoting makes it literal.
type Char = (Unit, bool);

fn class(name: &str) -> Option<Class> {
    Some(match name {
        "alnum" => Class::Alnum,
        "alpha" => Class::Alpha,
        "blank" => Class::Blank,
        "cntrl" => Class::Cntrl,
        "digit" => Class::Digit,
        "graph" => Class::Graph,
        "lower" => Class::Lower,
        "print" => Class::Print,
        "punct" => Class::Punct,
        "space" => Class::Space,
        "upper" => Class::Upper,
        "xdigit" => Class::Xdigit,
        _ => return None,
    })
}

/// Read `[:name:]`, `[.x.]`, or `[=x=]` at the start of the text.
fn bracketed(chars: &[Char]) -> Option<(char, String, usize)> {
    let plain = |i: usize| match chars.get(i) {
        Some((Unit::Scalar(c), false)) => Some(*c),
        _ => None,
    };
    let kind = plain(1).filter(|c| plain(0) == Some('[') && ":.=".contains(*c))?;
    let mut name = String::new();
    let mut i = 2;
    loop {
        if plain(i) == Some(kind) && plain(i + 1) == Some(']') && !name.is_empty() {
            return Some((kind, name, i + 2));
        }
        name.push(chars.get(i)?.0.scalar()?);
        i += 1;
    }
}

/// Read a bracket expression after its `[`, if it is closed.
fn set(chars: &[Char]) -> Option<(Token, usize)> {
    let is = |i: usize, c: char| chars.get(i) == Some(&(Unit::Scalar(c), false));
    let mut i = 0;
    let negated = is(0, '!') || is(0, '^');
    i += usize::from(negated);
    let first = i;
    let mut items = Vec::new();
    loop {
        if is(i, ']') && i > first {
            return Some((Token::Set { negated, items }, i + 1));
        }
        let mut low = chars.get(i)?.0;
        // A name such as `[.a.]` asks for the order of the locale.
        let mut ranges = Ranges::Mixed;
        if let Some((kind, name, len)) = bracketed(&chars[i..]) {
            i += len;
            if kind == ':' {
                // The two names that POSIX does not have.
                match &name[..] {
                    "word" => {
                        low = Unit::Scalar('_');
                        items.push(Element::Class(Class::Alnum));
                        items.push(Element::Span(Span::new(low, low, Ranges::Numbered)));
                    }
                    "ascii" => {
                        let [low, high] = ['\0', '\x7f'].map(Unit::Scalar);
                        items.push(Element::Span(Span::new(low, high, Ranges::Numbered)));
                    }
                    _ => items.push(Element::Class(class(&name)?)),
                }
                continue;
            }
            let mut name = name.chars();
            low = Unit::Scalar(name.next().filter(|_| name.next().is_none())?);
            if kind == '=' {
                // No range starts here.
                items.push(Element::Span(Span::new(low, low, Ranges::Numbered)));
                continue;
            }
            ranges = Ranges::Localized;
        } else {
            if is(i, '\\') {
                i += 1;
                low = chars.get(i)?.0;
            }
            i += 1;
        }
        let mut high = low;
        if is(i, '-') && !is(i + 1, ']') && i + 1 < chars.len() {
            i += 1;
            if let Some((_, name, len)) = bracketed(&chars[i..]) {
                high = Unit::Scalar(name.chars().next()?);
                ranges = Ranges::Localized;
                i += len;
            } else {
                i += usize::from(is(i, '\\'));
                high = chars.get(i)?.0;
                i += 1;
            }
        }
        items.push(Element::Span(Span::new(low, high, ranges)));
    }
}

fn marked(text: &Text, charset: Charset) -> Vec<Char> {
    let units = charset.unit_indices(text.bytes());
    units.map(|(i, unit)| (unit, text.is_quoted(i))).collect()
}

impl Pattern {
    pub fn is_empty(&self) -> bool {
        self.own
            .as_ref()
            .map_or(self.tokens.is_empty(), Vec::is_empty)
    }

    pub fn new(text: &Text, rules: Rules, collation: &dyn Fn() -> Rc<Collation>) -> Self {
        if !rules.folds && !text.is_special(b"*?[\\(") {
            return Self {
                own: Some(text.bytes().to_vec()),
                tokens: Vec::new(),
                charset: rules.charset,
                folds: false,
                cased: false,
                source: Vec::new(),
                bytes: OnceCell::new(),
                programs: Default::default(),
            };
        }
        Self::compiled(text, rules).localized(rules, collation)
    }

    fn compiled(text: &Text, rules: Rules) -> Self {
        Self::from_chars(marked(text, rules.charset), rules)
    }

    /// The same pattern with the order of the locale where the rules ask for
    /// it. A pattern without a range does not need the locale.
    pub fn localized(mut self, rules: Rules, collation: &dyn Fn() -> Rc<Collation>) -> Self {
        if rules.ranges != Ranges::Numbered {
            localize(&mut self.tokens, rules.ranges, collation);
        }
        self
    }

    fn from_chars(source: Vec<Char>, rules: Rules) -> Self {
        let is_invalid = |c: &Char| matches!(c.0, Unit::Invalid(_));
        if rules.charset == Charset::Utf8 && source.iter().any(is_invalid) {
            return Self::of_bytes(&source, rules);
        }
        let folds = rules.folds;
        let mut chars = Cow::from(&source);
        if folds {
            // The names of classes are in lower case already.
            let all = chars.to_mut().iter_mut();
            all.for_each(|(unit, _)| *unit = fold(*unit));
        }
        let groups = rules.groups && chars.iter().any(|c| *c == (Unit::Scalar('('), false));
        let closings = if groups { closings(&chars) } else { Vec::new() };
        let mut tokens = tokens(&chars, 0..chars.len(), &closings, 0);
        let cased = folds && tokens.iter().any(needs_case);
        if cased {
            take_case(&mut tokens);
        }
        Self {
            own: None,
            tokens,
            charset: rules.charset,
            folds,
            cased,
            source,
            bytes: OnceCell::new(),
            programs: Default::default(),
        }
    }

    fn of_bytes(source: &[Char], rules: Rules) -> Self {
        let mut chars = Vec::with_capacity(source.len());
        for &(unit, quoted) in source {
            let mut text = bu_bytes::ByteString::default();
            text.push_unit(unit);
            chars.extend(Charset::Bytes.units(&text).map(|unit| (unit, quoted)));
        }
        let rules = Rules {
            charset: Charset::Bytes,
            ..rules
        };
        Self::from_chars(chars, rules)
    }

    /// Whether some parts of a text match byte by byte: those that are not
    /// valid UTF-8.
    fn is_mixed(&self, text: &[u8]) -> bool {
        self.mixed_end(text) > 0
    }

    /// Where the last byte of the text ends that is not valid UTF-8, when the
    /// pattern can match by character.
    pub fn mixed_end(&self, text: &[u8]) -> usize {
        let by_character = self.own.is_none() && self.charset == Charset::Utf8;
        if !by_character || std::str::from_utf8(text).is_ok() {
            return 0;
        }
        let units = self.charset.units(text).rev();
        let valid = units.take_while(|unit| unit.scalar().is_some());
        text.len() - valid.map(Unit::width).sum::<usize>()
    }

    /// How many bytes a match in a mixed text has, if there is only one
    /// answer.
    fn mixed_width(&self) -> Option<usize> {
        let widths = self.tokens.iter().map(|token| match token {
            Token::One(unit) => Some(unit.width()),
            Token::Any | Token::Set { .. } => Some(1),
            Token::Many | Token::Group { .. } => None,
        });
        widths.sum()
    }

    /// The part at one end of a text that a replacement takes.
    pub fn replaced(&self, text: &[u8], suffix: bool) -> Option<Range<usize>> {
        let width = self.mixed_width().filter(|_| self.is_mixed(text));
        let len = match width {
            Some(width) if width > text.len() => return None,
            Some(width) => {
                let part = if suffix {
                    &text[text.len() - width..]
                } else {
                    &text[..width]
                };
                self.matches(part).then_some(width)?
            }
            None => self.part(text, suffix, true)?,
        };
        Some(if suffix {
            text.len() - len..text.len()
        } else {
            0..len
        })
    }

    /// The pattern for the bytes of a text that is mixed.
    fn bytes(&self) -> &Self {
        self.bytes.get_or_init(|| {
            let rules = Rules {
                groups: self.has_groups(),
                folds: self.folds,
                ..Rules::default()
            };
            Box::new(Self::of_bytes(&self.source, rules))
        })
    }

    /// The lengths of the parts at one end of a mixed text that match. Those
    /// that are valid match by character, and the others by byte.
    fn mixed_parts(&self, text: &[u8], suffix: bool) -> Vec<usize> {
        let ends = |pattern: &Self| {
            let mut ends = Vec::new();
            pattern.scan(text, suffix, |len, _| {
                ends.push(len);
                false
            });
            ends
        };
        let (chars, bytes) = (ends(self), ends(self.bytes()));
        let mut widths: Vec<_> = self.charset.units(text).collect();
        if suffix {
            widths.reverse();
        }
        let mut valid = vec![0];
        let mut end = 0;
        for unit in widths.iter().take_while(|unit| unit.scalar().is_some()) {
            end += unit.width();
            valid.push(end);
        }
        let matches = |len: &usize| {
            let ends = match valid.binary_search(len) {
                Ok(_) => &chars,
                Err(_) => &bytes,
            };
            ends.binary_search(len).is_ok()
        };
        (0..=text.len()).filter(matches).collect()
    }

    /// The characters of a text, each with the width that it has there.
    fn units<'a>(&self, text: &'a [u8]) -> impl DoubleEndedIterator<Item = (Unit, usize)> + 'a {
        let folds = self.folds && !self.cased;
        let units = self.charset.units(text);
        units.map(move |unit| (if folds { fold(unit) } else { unit }, unit.width()))
    }

    fn has_groups(&self) -> bool {
        self.tokens.iter().any(|t| matches!(t, Token::Group { .. }))
    }

    /// The whole pattern as text, when it has no special characters.
    fn literal(&self) -> Option<Cow<'_, [u8]>> {
        if let Some(own) = &self.own {
            return Some(own.into());
        }
        let plain = |token: &Token| matches!(token, Token::One(_));
        if self.folds || !self.tokens.iter().all(plain) {
            return None;
        }
        let mut text = bu_bytes::ByteString::default();
        for token in &self.tokens {
            let Token::One(unit) = token else { return None };
            text.push_unit(*unit);
        }
        Some(text.0.into())
    }

    /// Follow the ways to match side by side, so the time is the product of the
    /// lengths. `accept` gets the length of each part at one end that matches,
    /// in order, and whether all that are longer match too. It stops the scan
    /// by returning true. The result is how much of the text it saw.
    fn scan(&self, text: &[u8], suffix: bool, accept: impl FnMut(usize, bool) -> bool) -> usize {
        let units = self.units(text);
        match (self.has_groups(), suffix) {
            (true, false) => self.scan_groups(units, false, accept),
            (true, true) => self.scan_groups(units.rev(), true, accept),
            (false, false) => self.scan_tokens(units, false, accept),
            (false, true) => self.scan_tokens(units.rev(), true, accept),
        }
    }

    fn program(&self, reverse: bool) -> &Program {
        self.programs[usize::from(reverse)].get_or_init(|| {
            if reverse {
                Program::new(&reversed(&self.tokens))
            } else {
                Program::new(&self.tokens)
            }
        })
    }

    fn scan_groups(
        &self,
        units: impl Iterator<Item = (Unit, usize)>,
        reverse: bool,
        mut accept: impl FnMut(usize, bool) -> bool,
    ) -> usize {
        let program = self.program(reverse);
        let mut state = program.start();
        let mut next = state.clone();
        let mut len = 0;
        if state.is_match() && accept(0, program.is_full(&state)) {
            return 0;
        }
        for (unit, width) in units {
            len += width;
            program.step(&state, unit, &mut next);
            std::mem::swap(&mut state, &mut next);
            if state.is_match() && accept(len, program.is_full(&state)) || state.is_dead() {
                break;
            }
        }
        len
    }

    fn scan_tokens(
        &self,
        units: impl Iterator<Item = (Unit, usize)>,
        reversed: bool,
        mut accept: impl FnMut(usize, bool) -> bool,
    ) -> usize {
        let count = self.tokens.len();
        let token = |i: usize| &self.tokens[if reversed { count - 1 - i } else { i }];
        // A position stands for the tokens before it. `*` also matches an
        // empty string, so reaching it reaches the next one.
        let reach = |states: &mut [bool]| {
            for i in 0..count {
                if states[i] && matches!(token(i), Token::Many) {
                    states[i + 1] = true;
                }
            }
        };
        let ends_open = count > 0 && matches!(token(count - 1), Token::Many);
        let is_full = |states: &[bool]| ends_open && states[count - 1];
        let mut states = vec![false; count + 1];
        states[0] = true;
        reach(&mut states);
        let mut len = 0;
        if states[count] && accept(0, is_full(&states)) {
            return 0;
        }
        let mut next = vec![false; count + 1];
        for (unit, width) in units {
            len += width;
            next.fill(false);
            let mut alive = false;
            for i in 0..count {
                if states[i] && token(i).matches(unit) {
                    let stays = matches!(token(i), Token::Many);
                    next[if stays { i } else { i + 1 }] = true;
                    alive = true;
                }
            }
            if !alive {
                break;
            }
            reach(&mut next);
            std::mem::swap(&mut states, &mut next);
            if states[count] && accept(len, is_full(&states)) {
                break;
            }
        }
        len
    }

    /// A pattern in which only a backslash quotes.
    pub fn plain(text: &[u8], charset: Charset) -> Self {
        let mut chars: Vec<Char> = Vec::new();
        let mut quoted = false;
        for unit in charset.units(text) {
            if !quoted && unit.scalar() == Some('\\') {
                quoted = true;
            } else {
                chars.push((unit, quoted));
                quoted = false;
            }
        }
        let rules = Rules {
            charset,
            ..Rules::default()
        };
        Self::from_chars(chars, rules)
    }

    pub fn matches(&self, text: &[u8]) -> bool {
        if let Some(own) = self.literal() {
            return own == text;
        }
        if self.is_mixed(text) {
            return self.bytes().matches(text);
        }
        let mut whole = false;
        self.scan(text, false, |len, full| {
            whole = full || len == text.len();
            full
        });
        whole
    }

    /// The length of the shortest or longest part that matches at one end.
    pub fn part(&self, text: &[u8], suffix: bool, longest: bool) -> Option<usize> {
        if let Some(own) = &self.own {
            let matches = match suffix {
                true => text.ends_with(own),
                false => text.starts_with(own),
            };
            return matches.then_some(own.len());
        }
        if self.is_mixed(text) {
            let parts = self.mixed_parts(text, suffix);
            let end = if longest { parts.last() } else { parts.first() };
            return end.copied();
        }
        self.end(text, suffix, longest).0
    }

    /// The same for a text that is not mixed, with how much of it was seen.
    fn end(&self, text: &[u8], suffix: bool, longest: bool) -> (Option<usize>, usize) {
        let mut found = None;
        let seen = self.scan(text, suffix, |len, full| {
            found = Some(if longest && full { text.len() } else { len });
            !longest || full
        });
        (found, seen)
    }

    /// The length of the longest prefix that matches.
    pub fn prefix(&self, text: &[u8]) -> Option<usize> {
        self.part(text, false, true)
    }

    /// Whether it starts with `*`, alone or before a group.
    pub fn is_repeated(&self) -> bool {
        matches!(
            self.tokens.first(),
            Some(Token::Many | Token::Group { kind: '*', .. })
        )
    }

    /// Look for the pattern in a text, from its start on.
    pub fn search<'a>(&'a self, text: &'a [u8]) -> Search<'a> {
        Search {
            pattern: self,
            text,
            tried: 0,
            starts: None,
        }
    }

    /// For each place in the text whether a match starts there, in one pass
    /// from its end.
    fn starts(&self, text: &[u8]) -> Vec<bool> {
        let program = self.program(true);
        let mut starts = vec![false; text.len() + 1];
        let mut state = program.start();
        let mut next = state.clone();
        let mut at = text.len();
        for (unit, width) in self.units(text).rev() {
            at -= width;
            program.step(&state, unit, &mut next);
            program.begin(&mut next);
            std::mem::swap(&mut state, &mut next);
            starts[at] = state.is_match();
        }
        starts
    }

    /// The length of the text that single characters match from its start.
    fn fits(&self, text: &[u8]) -> Option<usize> {
        let mut len = 0;
        let mut units = self.units(text);
        for token in &self.tokens {
            let (_, width) = units.next().filter(|(unit, _)| token.matches(*unit))?;
            len += width;
        }
        Some(len)
    }
}

/// A search for one match of a pattern after the other.
pub struct Search<'a> {
    pattern: &'a Pattern,
    text: &'a [u8],
    /// How much of the text was seen without a match.
    tried: usize,
    /// The places where matches start, once looking for them pays.
    starts: Option<Vec<bool>>,
}

impl Search<'_> {
    /// The first place from `start` on where the pattern matches, and where the
    /// longest match there ends. The match can be empty, but not at the end of
    /// the text. In a `mixed` text, parts match byte by byte.
    pub fn next(&mut self, start: usize, mixed: bool) -> Option<(usize, usize)> {
        let (pattern, text) = (self.pattern, self.text);
        if let Some(own) = pattern.literal() {
            let at = find_text(&text[start..], &own)?;
            return Some((start + at, start + at + own.len()));
        }
        // A pattern of single characters has only one length to try.
        let single = |t: &Token| !matches!(t, Token::Many | Token::Group { .. });
        let fixed = pattern.tokens.iter().all(single);
        // Where the first character does not match, nothing does.
        let first = pattern.tokens.first().filter(|token| single(token));
        if mixed {
            let width = pattern.mixed_width();
            let bytes = pattern.bytes();
            let first_byte = bytes.tokens.first().filter(|token| single(token));
            let fits = |own: &Pattern, first: Option<&Token>, rest| {
                let unit = own.units(rest).next();
                first.is_none_or(|token| unit.is_some_and(|(unit, _)| token.matches(unit)))
            };
            return (start..text.len()).find_map(|at| {
                let rest = &text[at..];
                if !fits(pattern, first, rest) && !fits(bytes, first_byte, rest) {
                    return None;
                }
                let len = match width {
                    Some(width) => rest
                        .get(..width)
                        .filter(|part| pattern.matches(part))?
                        .len(),
                    None => pattern.prefix(rest)?,
                };
                Some((at, at + len))
            });
        }
        let mut at = start;
        while at < text.len() {
            if self.tried > 4 * text.len() + 4096 {
                // Most of the text was seen again and again without a match.
                let starts = self.starts.get_or_insert_with(|| pattern.starts(text));
                at += starts[at..].iter().position(|starts| *starts)?;
            }
            let rest = &text[at..];
            let (unit, width) = pattern.units(rest).next()?;
            if first.is_none_or(|token| token.matches(unit)) {
                let end = if fixed {
                    pattern.fits(rest)
                } else {
                    let (end, seen) = pattern.end(rest, false, true);
                    self.tried += end.map_or(seen, |end| seen.saturating_sub(end));
                    end
                };
                if let Some(end) = end {
                    return Some((at, at + end));
                }
            }
            at += width;
        }
        None
    }
}

fn find_text(text: &[u8], own: &[u8]) -> Option<usize> {
    let (&first, rest) = own.split_first()?;
    let mut from = 0;
    loop {
        from += text[from..].iter().position(|&b| b == first)?;
        if text[from + 1..].starts_with(rest) {
            return Some(from);
        }
        from += 1;
    }
}

/// Whether a field can name more than itself.
pub fn is_active(bytes: &[u8], flags: &[u8], groups: bool) -> bool {
    if !bytes.iter().any(|b| b"*?[+@!".contains(b)) {
        return false;
    }
    let mut escaped = false;
    (0..bytes.len()).any(|i| {
        // A backslash in the value of a variable quotes the next character.
        if std::mem::take(&mut escaped) || flags[i] & QUOTED != 0 {
            return false;
        }
        match bytes[i] {
            b'\\' => {
                escaped = true;
                false
            }
            b'*' | b'?' => true,
            b'[' => bytes[i + 1..].contains(&b']'),
            b'+' | b'@' | b'!' => groups && bytes.get(i + 1) == Some(&b'('),
            _ => false,
        }
    })
}

/// The existing paths that match, sorted. The list can be empty.
pub fn glob(text: &Text, how: &Paths, collation: &dyn Fn() -> Rc<Collation>) -> Vec<Vec<u8>> {
    let mut found = Vec::new();
    // Paths still to extend, with the place in the text each has reached.
    let mut paths = vec![(Vec::new(), 0)];
    while let Some((prefix, start)) = paths.pop() {
        walk(prefix, text, start, how, collation, &mut paths, &mut found);
    }
    if found.len() > 1 {
        let collation = collation();
        // The bytes decide between paths that a locale has as equal.
        found.sort_unstable_by(|a, b| collation.compare(a, b).then_with(|| a.cmp(b)));
    }
    if how.deep {
        // Two `**` can reach the same file in more than one way.
        found.dedup();
    }
    found
}

/// Whether a pattern asks for a period at the start of a name.
fn starts_with_dot(tokens: &[Token]) -> bool {
    match tokens.first() {
        Some(Token::One(Unit::Scalar('.'))) => true,
        Some(Token::Group { kind, options }) => {
            *kind != '!' && options.iter().any(|tokens| starts_with_dot(tokens))
        }
        _ => false,
    }
}

/// Where the component of a pathname pattern at `start` ends. A slash in a
/// group is part of the group.
fn component(text: &Text, start: usize, groups: bool) -> usize {
    let bytes = text.bytes();
    let mut depth = 0;
    for i in start..bytes.len() {
        let quoted = text.is_quoted(i);
        match bytes[i] {
            b'/' if depth == 0 => return i,
            b'(' if groups && !quoted => depth += 1,
            b')' if groups && !quoted && depth > 0 => depth -= 1,
            _ => {}
        }
    }
    if depth > 0 {
        return component(text, start, false);
    }
    bytes.len()
}

/// Extend a path by any number of directories, for `**`. With `last`, nothing
/// comes after it. `found_before` says that a pattern named the directory.
/// With `links`, a link to a directory is one of them, but no way further down.
fn descend(
    prefix: Vec<u8>,
    how: &Paths,
    end: usize,
    [last, found_before, links]: [bool; 3],
    paths: &mut Vec<(Vec<u8>, usize)>,
    found: &mut Vec<Vec<u8>>,
) {
    let path = |name: &[u8]| Path::new(std::ffi::OsStr::from_bytes(name)).to_owned();
    if !last {
        // The slash after `**` belongs to each of the directories.
        paths.push((prefix.clone(), end + 1));
    } else if !prefix.is_empty() && fs::metadata(path(&prefix)).is_ok_and(|m| m.is_dir()) {
        let own = prefix.strip_suffix(b"/").filter(|_| found_before);
        found.push(own.unwrap_or(&prefix).to_vec());
    }
    let mut waiting = vec![prefix];
    while let Some(prefix) = waiting.pop() {
        let directory = if prefix.is_empty() { b"." } else { &prefix[..] };
        let Ok(entries) = fs::read_dir(path(directory)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name.as_bytes().starts_with(b".") && !how.dots {
                continue;
            }
            let mut next = prefix.clone();
            next.extend(name.as_bytes());
            let kind = entry.file_type().ok();
            let is_link = kind.is_some_and(|kind| kind.is_symlink());
            if last {
                found.push(next.clone());
            } else if links && is_link && fs::metadata(path(&next)).is_ok_and(|m| m.is_dir()) {
                next.push(b'/');
                paths.push((next, end + 1));
                continue;
            }
            if kind.is_some_and(|kind| kind.is_dir()) {
                next.push(b'/');
                if !last {
                    paths.push((next.clone(), end + 1));
                }
                waiting.push(next);
            }
        }
    }
}

/// Extend a path by one component.
fn walk(
    mut prefix: Vec<u8>,
    text: &Text,
    mut start: usize,
    how: &Paths,
    collation: &dyn Fn() -> Rc<Collation>,
    paths: &mut Vec<(Vec<u8>, usize)>,
    found: &mut Vec<Vec<u8>>,
) {
    let charset = how.rules.charset;
    let bytes = text.bytes();
    while bytes.get(start) == Some(&b'/') {
        prefix.push(b'/');
        start += 1;
    }
    let path = |name: &[u8]| Path::new(std::ffi::OsStr::from_bytes(name)).to_owned();
    if start == bytes.len() {
        if fs::symlink_metadata(path(&prefix)).is_ok() {
            found.push(prefix);
        }
        return;
    }
    let end = component(text, start, how.rules.groups);
    let quoted = (start..end).any(|i| text.is_quoted(i));
    if how.deep && &bytes[start..end] == b"**" && !quoted {
        // A second `**` adds nothing.
        let first = end;
        let mut end = end;
        while bytes[end..].starts_with(b"/**")
            && matches!(bytes.get(end + 3), None | Some(b'/'))
            && !(end + 1..end + 3).any(|i| text.is_quoted(i))
        {
            end += 3;
        }
        let last = end == bytes.len();
        let found_before = last
            && (end > first
                || is_active(&bytes[..start], &text.flags()[..start], how.rules.groups));
        // At the start of a pattern that names more, bash leaves links out.
        let links = !prefix.is_empty() || bytes[end..].iter().all(|&b| b == b'/');
        return descend(prefix, how, end, [last, found_before, links], paths, found);
    }
    let chars: Vec<Char> = charset
        .unit_indices(&bytes[start..end])
        .map(|(i, unit)| (unit, text.is_quoted(start + i)))
        .collect();
    // Only `**` and groups are special without these.
    let plain = !chars
        .iter()
        .any(|(unit, quoted)| !quoted && unit.scalar().is_some_and(|c| "*?[\\+@!".contains(c)));
    let pattern = Pattern::from_chars(chars, how.rules).localized(how.rules, collation);
    if plain && how.rules.folds {
        prefix.extend(&bytes[start..end]);
        paths.push((prefix, end));
        return;
    }
    if let Some(name) = pattern.literal() {
        prefix.extend(name.iter());
        paths.push((prefix, end));
        return;
    }
    let asks = starts_with_dot(&pattern.tokens);
    let dot = how.dots || asks;
    let directory = if prefix.is_empty() { b"." } else { &prefix[..] };
    let Ok(entries) = fs::read_dir(path(directory)) else {
        return;
    };
    let names = entries.flatten().map(|entry| {
        // The last part of a pattern names files of any kind.
        let kind = (end < bytes.len())
            .then(|| entry.file_type().ok())
            .flatten();
        (entry.file_name(), kind)
    });
    let own = [".", ".."].map(|name| (OsString::from(name), None));
    let own = own.into_iter().filter(|_| how.itself && asks);
    for (name, kind) in own.chain(names) {
        let name = name.as_bytes();
        if name.starts_with(b".") && !dot || !pattern.matches(name) {
            continue;
        }
        let mut next = prefix.clone();
        next.extend(name);
        if end == bytes.len() {
            found.push(next);
            continue;
        }
        let is_directory = match kind.filter(|kind| !kind.is_symlink()) {
            Some(kind) => kind.is_dir(),
            None => fs::metadata(path(&next)).is_ok_and(|m| m.is_dir()),
        };
        if is_directory {
            paths.push((next, end));
        }
    }
}
