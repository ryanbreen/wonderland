//! What kind of word is where in code. A scanner takes one line at a time, and what goes on in
//! the next line, such as a comment, is a small number, so that an edit has only the lines
//! after it read again until that number is the same as before.
//!
//! What counts as what comes from the languages' own published descriptions, and which group
//! of colors it gets from what the reference shows for texts that were written for that.
use super::{buffer::hunks::Hunk, Buffer};
use std::{
    cell::{Cell, OnceCell},
    collections::HashMap,
    hash::{BuildHasherDefault, Hasher},
    rc::Rc,
};

pub(crate) mod blocks;
mod code;
mod markup;
mod perl;
mod shell;
mod typed;
mod vim;
mod words;
use words::LANGUAGES;

/// A part of a line, and the letter of its kind, as colors.rs has them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub from: u32,
    pub to: u32,
    pub kind: u8,
}

/// A language, with its names as the option syntax has them.
struct Language {
    names: &'static str,
    /// Words by their kinds.
    words: &'static [(u8, &'static str)],
    /// Case does not count in them.
    folds: bool,
    scan: fn(&mut Scan),
    /// What the first line starts in.
    start: u8,
}

/// FNV-1a, which is quick for short words.
struct Quick(u64);
impl Default for Quick {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}
impl Hasher for Quick {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
}
type Words = HashMap<&'static [u8], u8, BuildHasherDefault<Quick>>;

/// The words of each language that was asked for.
struct Tables([OnceCell<Words>; LANGUAGES.len()]);
impl Default for Tables {
    fn default() -> Self {
        Self([const { OnceCell::new() }; LANGUAGES.len()])
    }
}
impl Tables {
    fn kind(&self, language: usize, word: &[u8]) -> u8 {
        let own = &LANGUAGES[language];
        let words = self.0[language].get_or_init(|| {
            let mut words = Words::default();
            for (kind, list) in own.words {
                for word in list.split_ascii_whitespace() {
                    words.entry(word.as_bytes()).or_insert(*kind);
                }
            }
            words
        });
        let mut lower = [0; 32];
        let key = match own.folds {
            true if word.len() > lower.len() => return 0,
            true => {
                let lower = &mut lower[..word.len()];
                lower.copy_from_slice(word);
                lower.make_ascii_lowercase();
                &*lower
            }
            false => word,
        };
        words.get(key).copied().unwrap_or(0)
    }
}

/// The words that end a text, by their numbers, and the numbers by the words.
#[derive(Default)]
struct Ends {
    words: Vec<Rc<[u8]>>,
    numbers: HashMap<Rc<[u8]>, usize>,
}
impl Ends {
    fn number(&mut self, word: &[u8]) -> usize {
        if let Some(&number) = self.numbers.get(word) {
            return number;
        }
        // More than so many are not in one text.
        if self.words.len() < 0xffff {
            let word: Rc<[u8]> = word.into();
            self.numbers.insert(word.clone(), self.words.len());
            self.words.push(word);
        }
        self.words.len() - 1
    }
    fn clear(&mut self) {
        self.words.clear();
        self.numbers.clear();
    }
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 128
}
fn is_blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t')
}

/// Reads a line, and says of its parts what they are.
///
/// What is open where the line starts is a stack of modes in one number, with the innermost
/// one in the lowest byte and 14 of them at most: code that is deeper forgets the outermost.
/// Mode 0 is the language's own code. Above them is the number of a word that ends a text,
/// such as the one after << in a shell.
struct Scan<'a> {
    s: &'a [u8],
    /// The line after it, for what a line of text is.
    next: &'a [u8],
    at: usize,
    out: Option<&'a mut Vec<Span>>,
    state: u128,
    /// Where the end was asked for last, and how often in a row.
    idle: Cell<(usize, u8)>,
    /// Where the blanks at the start of the line end.
    indent: usize,
    /// No pattern of a case starts up to here.
    no_pattern: usize,
    /// How many scanners are in each other.
    deep: usize,
    ends: &'a mut Ends,
    tables: &'a Tables,
}
const MODES: u128 = (1 << 112) - 1;

/// How many bytes of a line the scanners see, also where synmaxcol is 0, because some lines take
/// a time that grows with the square of that. What lies behind has no colors, and leaves what
/// is open as it was there.
const WIDEST: usize = 10_000;
/// How long a word can be that ends a text in another line. A longer one counts as none.
const LONGEST: usize = 255;
/// How many scanners can be in each other, as for code in the text of other code. Each takes
/// a part of the stack.
const DEEPEST: usize = 100;
/// After how many lines there is a look for Ctrl-C.
const OFTEN: usize = 16;

impl Scan<'_> {
    /// Whether the line is read. A scanner that finds its way back to nothing it knows, in code
    /// that is too deep, would stay where it is, and is done as well.
    fn done(&self) -> bool {
        let (at, times) = self.idle.get();
        let times = if at == self.at {
            times.saturating_add(1)
        } else {
            0
        };
        self.idle.set((self.at, times));
        self.at >= self.s.len() || times > 100
    }
    /// Read what is in something else, unless that is in too many others: then the line has no
    /// more colors.
    fn deeper(&mut self, read: impl FnOnce(&mut Self)) {
        if self.deep == DEEPEST {
            self.at = self.s.len();
            return;
        }
        self.deep += 1;
        read(self);
        self.deep -= 1;
    }
    /// The byte some places from here, or 0 after the end.
    fn peek(&self, ahead: usize) -> u8 {
        self.s.get(self.at + ahead).copied().unwrap_or(0)
    }
    fn before(&self) -> u8 {
        match self.at {
            0 => 0,
            at => self.s[at - 1],
        }
    }
    fn rest(&self) -> &[u8] {
        &self.s[self.at.min(self.s.len())..]
    }
    fn starts(&self, text: &[u8]) -> bool {
        self.rest().starts_with(text)
    }
    /// Where the next of some bytes is, or the end.
    fn find(&self, from: usize, is: impl Fn(u8) -> bool) -> usize {
        self.find_before(from, self.s.len(), is)
    }
    /// The same up to a place, which is what it returns if there is none before.
    fn find_before(&self, from: usize, end: usize, is: impl Fn(u8) -> bool) -> usize {
        let end = end.min(self.s.len());
        let from = from.min(end);
        let found = self.s[from..end].iter().position(|&b| is(b));
        found.map_or(end, |n| from + n)
    }
    fn find_text(&self, from: usize, text: &[u8]) -> Option<usize> {
        let mut from = from.min(self.s.len());
        loop {
            from += bu_bytes::find_byte(&self.s[from..], text[0])?;
            if self.s[from..].starts_with(text) {
                return Some(from);
            }
            from += 1;
        }
    }
    /// Whether nothing is in front of a place.
    fn is_first(&self, at: usize) -> bool {
        at <= self.indent
    }
    fn word_end(&self, from: usize) -> usize {
        self.find(from, |b| !is_word(b))
    }
    fn blanks(&mut self) {
        self.at = self.find(self.at, |b| !is_blank(b));
    }

    fn mark(&mut self, from: usize, to: usize, kind: u8) {
        if let Some(out) = self.out.as_mut().filter(|_| to > from && kind > 0) {
            out.push(Span {
                from: from as u32,
                to: to as u32,
                kind,
            });
        }
    }
    /// What was read last, from a place on, is of another kind.
    fn again(&mut self, from: usize, kind: u8) {
        if let Some(out) = self.out.as_mut() {
            while out.last().is_some_and(|span| span.from as usize >= from) {
                out.pop();
            }
            if let Some(last) = out.last_mut() {
                last.to = last.to.min(from as u32);
            }
        }
        self.mark(from, self.at, kind);
    }
    /// The text up to a place is of one kind, and the line is read on from there.
    fn to(&mut self, end: usize, kind: u8) {
        let end = end.min(self.s.len());
        self.mark(self.at, end, kind);
        self.at = end.max(self.at);
    }
    fn put(&mut self, count: usize, kind: u8) {
        self.to(self.at + count, kind);
    }

    fn mode(&self) -> u8 {
        self.state as u8
    }
    fn outer(&self) -> u8 {
        (self.state >> 8) as u8
    }
    fn push(&mut self, mode: u8) {
        let modes = (self.state << 8 | u128::from(mode)) & MODES;
        self.state = self.state & !MODES | modes;
    }
    fn pop(&mut self) {
        self.state = self.state & !MODES | (self.state & MODES) >> 8;
    }
    fn change(&mut self, mode: u8) {
        self.pop();
        self.push(mode);
    }
    /// Keep the word that ends a text, unless it is too long for one.
    fn remember(&mut self, word: &[u8]) -> bool {
        if word.len() > LONGEST {
            return false;
        }
        let number = self.ends.number(word);
        self.state = self.state & MODES | (number as u128) << 112;
        true
    }
    fn remembered(&self) -> Vec<u8> {
        let word = self.ends.words.get((self.state >> 112) as usize);
        word.map(|word| word.to_vec()).unwrap_or_default()
    }
    fn kind_of(&self, language: usize, word: &[u8]) -> u8 {
        self.tables.kind(language, word)
    }

    /// A comment up to a place, in which TODO and the like stand out.
    fn comment(&mut self, end: usize, kind: u8) {
        let end = end.min(self.s.len());
        if self.out.is_some() {
            while self.at < end {
                let from = self.find_before(self.at, end, |b| matches!(b, b'T' | b'F' | b'X'));
                if from == end {
                    break;
                }
                let to = self.word_end(from);
                let whole = from == 0 || !is_word(self.s[from - 1]);
                let marked = matches!(&self.s[from..to], b"TODO" | b"FIXME" | b"XXX");
                self.to(from, kind);
                self.to(to.min(end), if whole && marked { b'!' } else { kind });
            }
        }
        self.to(end, kind);
    }
    /// A comment that goes on up to some text, which can be in another line. The mode that
    /// is open is for it.
    fn block(&mut self, end: &[u8], kind: u8) {
        match self.find_text(self.at, end) {
            Some(at) => {
                self.comment(at + end.len(), kind);
                self.pop();
            }
            None => self.comment(self.s.len(), kind),
        }
    }
    /// The start of such a comment, with a mode for it.
    fn open_block(&mut self, start: usize, mode: u8, end: &[u8], kind: u8) {
        self.push(mode);
        let from = self.at;
        self.at += start;
        match self.find_text(self.at, end) {
            Some(at) => {
                self.at = from;
                self.comment(at + end.len(), kind);
                self.pop();
            }
            None => {
                self.at = from;
                self.comment(self.s.len(), kind);
            }
        }
    }

    /// The end of a number that starts here, and whether it has a point or an exponent.
    fn number(&self) -> (usize, bool) {
        let s = self.s;
        let digit = |at: usize| s.get(at).is_some_and(u8::is_ascii_digit);
        let part = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
        if s[self.at] == b'0' && matches!(self.peek(1) | 0x20, b'x' | b'b' | b'o') {
            return (self.find(self.at + 2, |b| !part(b)), false);
        }
        let digits = |from| self.find(from, |b| !(b.is_ascii_digit() || matches!(b, b'_' | b'\'')));
        let mut end = digits(self.at);
        while end > self.at + 1 && s[end - 1] == b'\'' {
            end -= 1;
        }
        let mut float = false;
        if s.get(end) == Some(&b'.') && digit(end + 1) {
            float = true;
            end = digits(end + 1);
        }
        if matches!(s.get(end), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(s.get(end + 1), Some(b'+' | b'-')));
            if digit(end + 1 + sign) {
                float = true;
                end = digits(end + 1 + sign);
            }
        }
        (self.find(end, |b| !part(b)), float)
    }
    /// How long an escape with a backslash is, as in C.
    fn escape(&self) -> usize {
        let hex = |from: usize, most: usize| {
            let rest = self.rest().get(from..).unwrap_or_default();
            from + rest
                .iter()
                .take(most)
                .take_while(|b| b.is_ascii_hexdigit())
                .count()
        };
        match self.peek(1) {
            0 => 1,
            b'x' => hex(2, 2),
            b'u' if self.peek(2) == b'{' => match self.find_text(self.at, b"}") {
                Some(end) => end + 1 - self.at,
                None => 2,
            },
            b'u' => hex(2, 4),
            b'U' => hex(2, 8),
            b'0'..=b'7' => {
                2 + self
                    .rest()
                    .iter()
                    .skip(2)
                    .take(2)
                    .take_while(|b| (b'0'..b'8').contains(b))
                    .count()
            }
            b if b >= 128 => 2,
            _ => 2,
        }
    }
    /// A text up to a quotation mark, which is a part of it, or up to the end of the line.
    /// Returns whether it ended.
    fn quoted(&mut self, quote: u8, kind: u8, escapes: u8) -> bool {
        while !self.done() {
            let next = self.find(self.at, |b| b == quote || b == b'\\' && escapes > 0);
            self.to(next, kind);
            match self.peek(0) {
                0 if self.done() => return false,
                b'\\' if escapes > 0 && quote != b'\\' => self.put(self.escape(), escapes),
                _ => {
                    self.put(1, kind);
                    return true;
                }
            }
        }
        false
    }
}

/// How many lines more can be between a line and those that are known for the text to be read
/// from there, and how many bytes they can have. The reference looks no further back for most
/// languages than some hundred lines.
const FAR: usize = 20_000;
const LONG: usize = 2_000_000;
/// How many lines above such a place the reading starts.
const NEAR: usize = 400;

/// What each line of a text starts in, as far as it is known.
#[derive(Default)]
pub(crate) struct Painted {
    name: String,
    language: usize,
    /// The first row whose start is known, and what is open there and in the rows after it.
    first: usize,
    states: Vec<u128>,
    ends: Ends,
    tables: Tables,
    /// How many lines were read, for the looks for Ctrl-C.
    lines: usize,
    /// How many lines before the first one to look at a far place, or all.
    back: usize,
    /// The row for which Ctrl-C ended the reading of many lines. Around it that starts nearby.
    hurried: Option<usize>,
}
impl std::fmt::Debug for Painted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Painted({}, {} rows)", self.name, self.states.len())
    }
}
/// A copy of a text finds out for itself.
impl Clone for Painted {
    fn clone(&self) -> Self {
        Self::default()
    }
}

/// A row's state that is not known, which no stack of modes has.
const UNKNOWN: u128 = u128::MAX;

impl Painted {
    pub fn forget(&mut self) {
        self.name.clear();
        self.states.clear();
        self.hurried = None;
    }
    /// How many lines above a place far away are looked at.
    pub fn from_start(&mut self, lines: usize) {
        self.back = lines;
        self.hurried = None;
        self.states.clear();
    }

    /// What is open after a line that is read for a row below it, or nothing after Ctrl-C.
    fn after(&mut self, line: &[u8], state: u128, most: usize, row: usize) -> Option<u128> {
        self.lines = self.lines.wrapping_add(1);
        if self.lines % OFTEN == 0 && super::interrupted() {
            self.hurried = Some(row);
            return None;
        }
        Some(self.scan([line, b""], state, most, None))
    }
    /// What is open after a line.
    fn scan(
        &mut self,
        lines: [&[u8]; 2],
        state: u128,
        most: usize,
        out: Option<&mut Vec<Span>>,
    ) -> u128 {
        let [line, next] = lines.map(|line| &line[..line.len().min(WIDEST)]);
        let cut = most > 0 && line.len() > most;
        let language = &LANGUAGES[self.language];
        let mut scan = Scan {
            s: if cut { &line[..most] } else { line },
            next,
            at: 0,
            out,
            state,
            idle: Cell::new((0, 0)),
            indent: 0,
            no_pattern: 0,
            deep: 0,
            ends: &mut self.ends,
            tables: &self.tables,
        };
        scan.indent = scan.find(0, |b| !is_blank(b));
        (language.scan)(&mut scan);
        match cut {
            // As in the reference, nothing is open after a line that synmaxcol cuts.
            true => u128::from(language.start),
            false => scan.state,
        }
    }

    /// Some rows changed since the last time.
    fn change(&mut self, hunks: &[Hunk], text: &Buffer, row: usize, most: usize) {
        for hunk in hunks {
            // The place of a hunk is that in the text after those above it.
            if hunk.at >= self.first + self.states.len() {
                continue;
            }
            if hunk.at < self.first {
                self.states.clear();
                return;
            }
            let at = hunk.at - self.first + 1;
            let end = (at + hunk.old).min(self.states.len());
            if hunk.new == hunk.old {
                self.states[at..end].fill(UNKNOWN);
            } else {
                self.states
                    .splice(at..end, std::iter::repeat_n(UNKNOWN, hunk.new));
            }
        }
        let mut clean = 0;
        for hunk in hunks {
            let Some(mut at) = hunk.at.checked_sub(self.first).filter(|at| *at >= clean) else {
                continue;
            };
            if at >= self.states.len() {
                break;
            }
            let mut state = self.states[at];
            if state == UNKNOWN {
                // It is right after the hunk before.
                continue;
            }
            let last = at + hunk.new;
            loop {
                if self.first + at > row {
                    // Nothing below is shown.
                    self.states.truncate(at + 1);
                    return;
                }
                let line = text.line(self.first + at + 1).unwrap_or_default();
                let Some(after) = self.after(line, state, most, row) else {
                    // What is below is found out when it is asked for again.
                    self.states.truncate(at + 1);
                    return;
                };
                state = after;
                at += 1;
                match self.states.get_mut(at) {
                    None => return,
                    Some(known) if *known == state && at >= last => break,
                    Some(known) => *known = state,
                }
            }
            clean = at;
        }
    }

    /// Find out what is open where a row starts. After Ctrl-C it is known up to a row before.
    fn reach(&mut self, text: &Buffer, row: usize, most: usize) {
        let start = u128::from(LANGUAGES[self.language].start);
        if self.hurried.is_some_and(|at| at.abs_diff(row) > NEAR) {
            // A jump to another place is no longer the one that Ctrl-C ended.
            self.hurried = None;
            self.states.clear();
        }
        let whole = self.back == usize::MAX && self.hurried.is_none();
        let most_lines = if self.hurried.is_some() { NEAR } else { FAR };
        if row < self.first || self.states.is_empty() {
            self.states.clear();
            self.ends.clear();
            (self.first, self.states) = (0, vec![start]);
        }
        let mut read = 0;
        for at in self.first + self.states.len()..=row {
            let far = at == self.first + self.states.len() && row - at > most_lines;
            if (far && read == 0 || read > LONG) && !whole {
                // Near it is a line that looks like the start of something.
                let back = match self.back {
                    0 | usize::MAX => NEAR,
                    lines => lines,
                };
                let mut from = row.saturating_sub(back);
                let calm = |row: usize| {
                    let line = |row| text.line(row).unwrap_or_default();
                    line(row).is_empty() && line(row + 1).first().is_some_and(|b| is_word(*b))
                };
                let earlier = from.saturating_sub(back)..from;
                from = earlier.rev().find(|row| calm(*row)).unwrap_or(from);
                (self.first, self.states) = (from, vec![start]);
                for at in from..row {
                    let line = text.line(at + 1).unwrap_or_default();
                    let Some(state) = self.after(line, self.states[at - from], most, row) else {
                        return;
                    };
                    self.states.push(state);
                }
                return;
            }
            let line = text.line(at).unwrap_or_default();
            read += line.len();
            let before = *self.states.last().unwrap_or(&start);
            let Some(state) = self.after(line, before, most, row) else {
                return;
            };
            self.states.push(state);
        }
    }
}

/// The number of a language, by one of its names.
fn language(name: &str) -> Option<usize> {
    // Of a type with a point in it the first part counts that is known.
    name.split('.').find_map(|name| {
        LANGUAGES
            .iter()
            .position(|own| own.names.split(' ').any(|own| own == name))
    })
}

impl Buffer {
    /// The kinds of the words in a line, for a language, in the first `most` bytes of the line
    /// or in all of them.
    pub fn kinds(&self, name: &str, row: usize, most: usize) -> Vec<Span> {
        let mut spans = Vec::new();
        if row > 0 {
            self.read_kinds(name, row - 1, most, &mut spans);
        }
        spans
    }
    /// The same for a row, from 0, and what is open before and after it, the innermost of it.
    fn read_kinds(
        &self,
        name: &str,
        row: usize,
        most: usize,
        spans: &mut Vec<Span>,
    ) -> Option<[u8; 2]> {
        let mut painted = self.painted.borrow_mut();
        let painted = &mut *painted;
        if painted.name != name {
            painted.forget();
            painted.name = name.to_owned();
            painted.language = language(name).unwrap_or(usize::MAX);
        }
        if painted.language == usize::MAX || row >= self.len() {
            return None;
        }
        let mut changed = self.lines.since_painted.borrow_mut();
        match changed.get() {
            Some([]) => {}
            Some(hunks) => {
                let hunks = hunks.to_vec();
                painted.change(&hunks, self, row, most);
                changed.restart();
            }
            None => {
                painted.states.clear();
                changed.restart();
            }
        }
        painted.reach(self, row, most);
        let &state = painted.states.get(row - painted.first)?;
        let line = self.line(row + 1).unwrap_or_default();
        let next = self.line(row + 2).unwrap_or_default();
        let after = painted.scan([line, next], state, most, Some(spans));
        Some([state as u8, after as u8])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer(text: &str) -> Buffer {
        let mut buffer = Buffer::default();
        buffer.load(text.as_bytes(), false);
        buffer
    }
    fn shown(buffer: &Buffer, name: &str, row: usize) -> String {
        let line = buffer.line(row).unwrap();
        let mut text = vec![b'.'; line.len()];
        let mut end = 0;
        for span in buffer.kinds(name, row, 3000) {
            assert!(span.from >= end && span.to as usize <= line.len(), "{row}");
            end = span.to;
            text[span.from as usize..end as usize].fill(span.kind);
        }
        text.into_iter().map(char::from).collect()
    }

    #[test]
    fn an_edit_colors_the_lines_after_it_again() {
        let mut text = buffer("int a;\nint b;\nint c; /* x */\nint d;\n");
        assert_eq!(shown(&text, "c", 4), "YYY...");
        text.edit(0, 1, vec![b"/* int a;"[..].into()]).unwrap();
        assert_eq!(shown(&text, "c", 2), "CCCCCC");
        assert_eq!(shown(&text, "c", 3), "CCCCCCCCCCCCCC");
        assert_eq!(shown(&text, "c", 4), "YYY...");
        text.edit(1, 1, vec![b"*/"[..].into(), b"int b;"[..].into()])
            .unwrap();
        assert_eq!(shown(&text, "c", 3), "YYY...");
        assert_eq!(shown(&text, "c", 5), "YYY...");
    }

    #[test]
    fn a_line_after_edits_has_the_colors_of_a_fresh_text() {
        let parts = ["/* a", "b */", "int x;", "\"s\"", "// c", "for (;;)"];
        let mut text = buffer(&parts.join("\n").repeat(40).replace(")/", ")\n/"));
        let mut seed = 7_usize;
        for _ in 0..300 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1) % (1 << 40);
            // Several places can change before the text is shown again.
            for more in 0..seed / 41 % 4 {
                let seed = seed / (more * 97 + 1);
                let (at, part) = (seed % text.len(), parts[seed / 977 % parts.len()]);
                let remove = (seed / 13 % 3).min(text.len() - at);
                text.edit(at, remove, vec![part.as_bytes().into()]).unwrap();
            }
            let row = seed / 31 % text.len() + 1;
            let fresh = buffer(&String::from_utf8(text.bytes()).unwrap());
            assert_eq!(shown(&text, "c", row), shown(&fresh, "c", row));
        }
    }

    #[test]
    fn code_that_is_too_deep_still_ends() {
        let opens = [
            "$(", "`", "\"$(", "${a:-", "((", "[", "{", "#{", "\"#{", "${", "`${", "/*",
        ];
        for language in LANGUAGES {
            let name = language.names.split(' ').next().unwrap();
            for open in opens {
                let deep = format!("a {}", open.repeat(40));
                let close = [")", "\"", "`", "}", "]", "))"].map(|close| close.repeat(20));
                let text = buffer(&format!("{deep}\n{deep}\n{}\nb\n", close.join(" ")));
                for row in 1..=text.len() {
                    shown(&text, name, row);
                }
            }
        }
    }

    #[test]
    fn code_in_code_ends_however_deep_it_is() {
        for (name, open) in [
            ("make", "$("),
            ("sh", "$(<("),
            ("javascript", "`${"),
            ("perl", "$a["),
            ("vim", "com a "),
            ("vim", "au a a "),
        ] {
            let text = buffer(&format!("{}\nb\n", open.repeat(100_000 / open.len())));
            text.kinds(name, 1, 0);
            assert!(text.kinds(name, 2, 0).iter().all(|span| span.to == 1));
        }
    }

    #[test]
    fn what_is_far_along_in_a_line_has_no_colors_and_ends_nothing() {
        let far = "x".repeat(WIDEST);
        let text = buffer(&format!("/* {far} */\nint a;\n*/\nint a;\n"));
        for (row, kind, end) in [(1, b'C', WIDEST), (2, b'C', 6), (4, b'Y', 3)] {
            let last = text.kinds("c", row, 0).last().copied();
            let known = last.map(|span| (span.kind, span.to as usize));
            assert_eq!(known, Some((kind, end)), "{row}");
        }
        // A word that ends a text is one only up to some length.
        for (name, before, after) in [
            ("sh", "cat <<", ""),
            ("cpp", "R\"", "("),
            ("ruby", "<<~", ""),
        ] {
            for (length, open) in [(LONGEST - 2, true), (LONGEST + 1, false)] {
                let word = "E".repeat(length);
                let text = buffer(&format!("{before}{word}{after}\nif\n"));
                let kinds = [shown(&text, name, 2), shown(&buffer("if\n"), name, 1)];
                assert_eq!(kinds[0] != kinds[1], open, "{name} {length}");
            }
        }
    }

    #[test]
    fn a_jump_after_one_that_was_ended_reads_from_the_start_again() {
        let text = buffer(&format!("/*\n{}", "int a;\n".repeat(3000)));
        shown(&text, "c", 1);
        text.painted.borrow_mut().from_start(usize::MAX);
        // As after Ctrl-C.
        text.painted.borrow_mut().hurried = Some(2900);
        assert_eq!(shown(&text, "c", 2901), "YYY...");
        assert_eq!(shown(&text, "c", 2000), "CCCCCC");
        assert_eq!(shown(&text, "c", 2901), "CCCCCC");
    }

    #[test]
    fn every_scanner_ends_and_stays_in_the_line() {
        // Each prefix of something odd, in each language.
        let odd = "<?php $a[\"x{$b->c}\"] ${x:-`y`} $(z) $((1+2)) <<EOF 'q\\' \"\\u{12 #{a} %w[ \
            /re[/]/g `t${{a}}` r#\"raw\"# /* c */ // d # e -- f \u{e4} <a b='c'> &amp; **g** @h !i";
        // And a line that ends with each sign.
        let signs = |b: u8| format!("{0}\nDone{0}\na {0}\n", char::from(b));
        let signs = (b'!'..=b'~').map(signs).collect::<String>();
        for language in LANGUAGES {
            let name = language.names.split(' ').next().unwrap();
            let text = buffer(&signs);
            for row in 1..=text.len() {
                shown(&text, name, row);
            }
            for end in (0..odd.len()).filter(|end| odd.is_char_boundary(*end)) {
                let text = buffer(&format!("{}\n{}\nEOF\n", &odd[end..], &odd[..end]));
                for row in 1..4 {
                    shown(&text, name, row);
                }
            }
        }
    }
}
