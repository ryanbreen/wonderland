//! Finds the words of a line that no list has. What counts as a word, and what a list says of
//! one, was measured with word lists that were made for it; Vim's reference manual, spell.txt,
//! has the rest.
use super::list::{
    case_of, is_letter, upper, with_capital, Case, Found, List, BANNED, KEEP, LONGEST,
    ONLY_IN_COMPOUND, RARE,
};
use super::word::Word;
use crate::{colors::Part, pattern::Pattern};
use bu_bytes::ByteSlice;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Bad,
    Rare,
    /// A good word of another region.
    Local,
    /// A sentence starts with a small letter.
    Caps,
}
impl Kind {
    /// The group of colors that shows it.
    pub fn part(self) -> Part {
        match self {
            Self::Bad => Part::SpellBad,
            Self::Rare => Part::SpellRare,
            Self::Local => Part::SpellLocal,
            Self::Caps => Part::SpellCap,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Bad => "bad",
            Self::Rare => "rare",
            Self::Local => "local",
            Self::Caps => "caps",
        }
    }
}
/// A part of a line, in bytes, and what is wrong with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mistake {
    pub from: usize,
    pub to: usize,
    pub kind: Kind,
}

/// What comes before a line.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Before<'a> {
    /// It is no line of a text.
    Nothing,
    /// A sentence starts with it, as after an empty line.
    Start,
    Line(&'a [u8]),
}

/// What a list says of a word, from what counts most.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Verdict {
    Good,
    Banned,
    Rare,
    Local,
}

const TRIES: usize = 2000;

pub(super) type Char = (usize, char);

pub(crate) struct Checker {
    /// The lists, and the bits of the regions that count in each.
    pub(super) lists: Vec<(Rc<List>, u8)>,
    pub(super) camel: bool,
    pub(super) cjk: bool,
    pub(super) capital: Option<Pattern>,
    pub(super) gaps: usize,
    /// What can be between the letters of a word of a list, and whether a blank can.
    gap_chars: String,
    has_blanks: bool,
    pub(super) odd_starts: bool,
    pub(super) no_break: bool,
    inside: Vec<char>,
    /// How many long runs of a line are still looked at as compounds.
    tries: Cell<usize>,
    /// Whether words are runs of letters and nothing else.
    pub(super) simple: bool,
    /// Whether a sentence starts after this character and a blank: not known yet, no, or yes.
    after: [Cell<Option<bool>>; 128],
    ends: RefCell<HashMap<String, bool>>,
    /// Room for a word, and the places where it can end: in the line, and in the word.
    scratch: RefCell<(Word, Vec<(usize, usize)>)>,
    /// What was found in lines before, by the numbers of their texts.
    known: RefCell<HashMap<u64, Rc<[Mistake]>>>,
}

/// The characters of a line, by where they are. Measured: a byte that is no part of one is a
/// letter of a word that nobody knows.
pub(super) fn chars(line: &[u8]) -> Vec<Char> {
    if line.is_ascii() {
        return line.iter().map(|b| char::from(*b)).enumerate().collect();
    }
    let units = line.unit_indices();
    units
        .map(|(at, unit)| (at, unit.scalar().unwrap_or(char::REPLACEMENT_CHARACTER)))
        .collect()
}

/// Whether a word of a text is one of a list, with its case.
pub(super) fn fits(typed: &str, found: &Found) -> bool {
    if typed == found.text {
        return true;
    }
    if found.marks & KEEP != 0 {
        return false;
    }
    match case_of(typed) {
        Case::First => case_of(found.text) == Case::Lower,
        Case::All => true,
        Case::Lower | Case::Mixed => false,
    }
}

impl Checker {
    pub(super) fn new(
        lists: Vec<(Rc<List>, u8)>,
        camel: bool,
        cjk: bool,
        capital: Option<Pattern>,
    ) -> Self {
        let of =
            |ask: fn(&List) -> usize| lists.iter().map(|(list, _)| ask(list)).max().unwrap_or(0);
        let has = |ask: fn(&List) -> bool| lists.iter().any(|(list, _)| ask(list));
        let inside = lists
            .iter()
            .flat_map(|(list, _)| list.traits.inside.iter().copied());
        let inside: Vec<char> = inside.collect();
        let gaps = of(|list| list.gaps);
        let gap_chars: String = lists.iter().map(|(list, _)| &*list.gap_chars).collect();
        let has_blanks = gap_chars.contains([' ', '\t']);
        let odd_starts = has(|list| list.odd_starts);
        let no_break = has(|list| list.parts.iter().any(|part| part.compounds.no_break));
        Self {
            simple: !camel && inside.is_empty() && !has_blanks && !no_break,
            gap_chars,
            has_blanks,
            after: [const { Cell::new(None) }; 128],
            camel,
            cjk,
            capital,
            gaps,
            odd_starts,
            no_break,
            inside,
            tries: Cell::new(TRIES),
            lists,
            ends: RefCell::default(),
            known: RefCell::default(),
            scratch: RefCell::default(),
        }
    }
    /// What the lists say of a word, or None if none has it.
    pub(super) fn verdict_of(&self, typed: &str) -> Option<Verdict> {
        let word = Word::of(typed);
        self.verdict(&word, word.len())
    }
    /// The same for the first characters of a word.
    pub(super) fn verdict(&self, word: &Word, len: usize) -> Option<Verdict> {
        let (typed, low) = (word.typed(0..len), word.low(0..len));
        let mut all: Option<Verdict> = None;
        for (list, regions) in &self.lists {
            let mut best: Option<Verdict> = None;
            for part in &list.parts {
                part.look_up(low, &mut |found| {
                    if found.marks & ONLY_IN_COMPOUND != 0 || !fits(typed, found) {
                        return;
                    }
                    let one = match () {
                        () if found.marks & BANNED != 0 => Verdict::Banned,
                        () if found.regions != 0 && found.regions & regions == 0 => Verdict::Local,
                        () if found.marks & RARE != 0 => Verdict::Rare,
                        () => Verdict::Good,
                    };
                    best = Some(best.map_or(one, |best| best.min(one)));
                });
            }
            // A line of nothing but long runs takes no longer than this.
            let long = low.len() > 40;
            if long {
                self.tries.set(self.tries.get().saturating_sub(1));
            }
            if best.is_none() && !(long && self.tries.get() == 0) {
                for part in &list.parts {
                    if let Some(rare) = part.is_compound(word, len, &compound_fits) {
                        best = Some(if rare { Verdict::Rare } else { Verdict::Good });
                        break;
                    }
                }
            }
            all = match (all, best) {
                (Some(Verdict::Banned), _) | (_, Some(Verdict::Banned)) => Some(Verdict::Banned),
                (Some(one), Some(other)) => Some(one.min(other)),
                (one, other) => one.or(other),
            };
        }
        all
    }
    fn is_letter(&self, text: &[Char], at: usize) -> bool {
        let letter = |at: usize| text.get(at).is_some_and(|(_, c)| is_letter(*c));
        letter(at) || self.joins(text, at)
    }
    /// Whether what is no letter is one here, between two of them.
    fn joins(&self, text: &[Char], at: usize) -> bool {
        let letter = |at: usize| text.get(at).is_some_and(|(_, c)| is_letter(*c));
        !self.inside.is_empty()
            && text.get(at).is_some_and(|(_, c)| self.inside.contains(c))
            && at > 0
            && letter(at - 1)
            && letter(at + 1)
    }
    fn run(&self, text: &[Char], from: usize) -> usize {
        let mut at = from;
        loop {
            let rest = text[at..].iter().position(|(_, c)| !is_letter(*c));
            let Some(rest) = rest else {
                return text.len();
            };
            at += rest;
            if !self.joins(text, at) {
                return at;
            }
            at += 1;
        }
    }
    /// The longest word of a list that starts at a place, by where it ends.
    fn longest(&self, text: &[Char], from: usize) -> Option<(usize, Verdict)> {
        let starts = self.is_letter(text, from);
        if !starts && !(self.odd_starts && text[from].1 > ' ') {
            return None;
        }
        // Where the word can end: in the text, and in both of these.
        let mut own = self.scratch.take();
        let (word, ends) = (&mut own.0, &mut own.1);
        word.clear();
        ends.clear();
        let (mut at, mut gaps) = (from, 0);
        while at < text.len() && word.low(0..word.len()).len() < LONGEST {
            let end = self.run(&text[..text.len().min(at + LONGEST)], at);
            if end > at {
                for (at, c) in &text[at..end] {
                    word.push(*c, *at);
                }
                at = end;
            } else {
                let c = text[at].1;
                let blank = matches!(c, ' ' | '\t');
                let known = if blank {
                    self.has_blanks
                } else {
                    self.gap_chars.contains(c)
                };
                if gaps == self.gaps || !known {
                    break;
                }
                gaps += 1;
                at += 1;
                while blank && matches!(text.get(at), Some((_, ' ' | '\t'))) {
                    at += 1;
                }
                let c = if blank { ' ' } else { c };
                word.push(c, at);
                if blank || self.is_letter(text, at) {
                    continue;
                }
            }
            ends.push((at, word.len()));
        }
        let mut all = ends.iter().rev();
        let found = all.find_map(|(end, len)| Some((*end, self.verdict(word, *len)?)));
        self.scratch.replace(own);
        found
    }
    /// The next word from a place on that is wrong or not, and where it ends.
    fn word(&self, text: &[Char], from: usize) -> (usize, Option<Kind>) {
        // In a word of several parts, each is one for itself.
        let digit = text[from].1.is_ascii_digit();
        // A run is read this far for them, so that a long line is not read again for each.
        let near = || &text[from..self.run(&text[..text.len().min(from + LONGEST)], from)];
        let inner = self.camel
            && !digit
            && from > 0
            && self.is_letter(text, from)
            && self.is_letter(text, from - 1);
        let inner = inner && piece(near()) < near().len();
        let whole = if inner {
            None
        } else {
            self.longest(text, from)
        };
        if let Some((end, verdict)) = whole {
            let kind = match verdict {
                Verdict::Good => None,
                Verdict::Banned => Some(Kind::Bad),
                Verdict::Rare => Some(Kind::Rare),
                Verdict::Local => Some(Kind::Local),
            };
            return (end, kind);
        }
        if !self.is_letter(text, from) {
            return (from + 1, None);
        }
        if self.camel {
            let first = piece(near());
            if first < near().len() {
                let typed: String = text[from..from + first].iter().map(|(_, c)| *c).collect();
                let kind = match self.verdict_of(&typed) {
                    Some(Verdict::Good) => None,
                    Some(Verdict::Rare) => Some(Kind::Rare),
                    Some(Verdict::Local) => Some(Kind::Local),
                    _ if typed.starts_with(|c: char| c.is_ascii_digit()) => None,
                    _ => Some(Kind::Bad),
                };
                return (from + first, kind);
            }
        }
        // A number, and the word after it.
        let end = self.run(text, from);
        let digit = |at: usize, hex: bool| {
            let c = text.get(at).filter(|_| at < end);
            c.is_some_and(|(_, c)| {
                if hex {
                    c.is_ascii_hexdigit()
                } else {
                    c.is_ascii_digit()
                }
            })
        };
        if digit(from, false) {
            let hex = text[from].1 == '0' && matches!(text.get(from + 1), Some((_, 'x' | 'X')));
            let start = if hex { from + 2 } else { from };
            let after = (start..end).find(|at| !digit(*at, hex)).unwrap_or(end);
            return (after.max(from + 1), None);
        }
        let foreign =
            |c: char| (0x2e80..0x2_ffff).contains(&u32::from(c)) && crate::classes::class(c) > 3;
        if self.cjk && foreign(text[from].1) {
            let after = (from..end).find(|at| !foreign(text[*at].1));
            return (after.unwrap_or(end), None);
        }
        (end, Some(Kind::Bad))
    }
    /// The words of a text without blanks between them: which places start a run of good ones.
    fn unbroken(&self, text: &[Char], from: usize, to: usize, out: &mut dyn FnMut(usize, usize)) {
        let to = to.min(from + LONGEST / 2);
        let chars: Vec<char> = text[from..to].iter().map(|(_, c)| *c).collect();
        let len = chars.len();
        // From each place, the ends of the words that start there, the longest first.
        let mut words: Vec<Vec<usize>> = vec![Vec::new(); len];
        for (start, ends) in words.iter_mut().enumerate() {
            let mut word = Word::default();
            for (at, c) in chars[start..].iter().enumerate().take(40) {
                word.push(*c, at);
                let verdict = self.verdict(&word, word.len());
                if verdict.is_some_and(|one| one != Verdict::Banned) {
                    ends.insert(0, start + at + 1);
                }
            }
        }
        let mut whole = vec![false; len + 1];
        whole[len] = true;
        for start in (0..len).rev() {
            whole[start] = words[start].iter().any(|end| whole[*end]);
        }
        let (mut at, mut bad) = (0, None);
        while at < len {
            let next = words[at]
                .iter()
                .find(|end| whole[**end])
                .or(words[at].first());
            match next {
                Some(next) => {
                    if let Some(start) = bad.take() {
                        out(from + start, from + at);
                    }
                    at = *next;
                }
                None => {
                    bad.get_or_insert(at);
                    at += 1;
                }
            }
        }
        if let Some(start) = bad {
            out(from + start, to);
        }
    }
    /// Whether the word at a place starts a sentence.
    fn starts_sentence(&self, line: &[Char], at: usize, before: Before) -> bool {
        let Some(pattern) = &self.capital else {
            return false;
        };
        let blank = |c: &Char| matches!(c.1, ' ' | '\t');
        let mut last = line[..at].iter().rposition(|c| !blank(c));
        let text: String = match (last.take(), before) {
            (Some(last), _) => line[last..at].iter().map(|c| c.1).collect(),
            (None, Before::Nothing) => return false,
            (None, Before::Start) => return true,
            (None, Before::Line(text)) => {
                let end = text.iter().rposition(|b| !matches!(b, b' ' | b'\t'));
                let Some(end) = end else { return true };
                let rest = text[..=end]
                    .units()
                    .next_back()
                    .map_or(1, |unit| unit.width());
                let mut text = String::from_utf8_lossy(&text[end + 1 - rest..]).into_owned();
                text.push(' ');
                text.extend(line[..at].iter().map(|c| c.1));
                text
            }
        };
        if let Some(known) = self.ends.borrow().get(&text) {
            return *known;
        }
        let found = pattern.find_text(text.as_bytes(), 0).ok().flatten();
        let ends = found.is_some_and(|found| found.from().col == 0 && found.to().col == text.len());
        let mut known = self.ends.borrow_mut();
        if known.len() > 1000 {
            known.clear();
        }
        known.insert(text, ends);
        ends
    }
    pub(super) fn starts_at(&self, line: &[u8], col: usize, before: Before) -> bool {
        let text = chars(line);
        let at = text.iter().position(|(at, _)| *at >= col);
        self.starts_sentence(&text, at.unwrap_or(text.len()), before)
    }
    /// What is wrong in a line, which the next one can go on with.
    pub(super) fn line(&self, line: &[u8], next: Option<&[u8]>, before: Before) -> Rc<[Mistake]> {
        let mut number = DefaultHasher::new();
        let next = next.filter(|_| self.has_blanks);
        (line, next).hash(&mut number);
        match before {
            Before::Nothing => 0.hash(&mut number),
            Before::Start => 1.hash(&mut number),
            Before::Line(text) => {
                let most = if self.has_blanks { LONGEST * 4 } else { 4 };
                let end = text.iter().rposition(|b| !matches!(b, b' ' | b'\t'));
                text[end.map_or(text.len(), |end| end.saturating_sub(most))..].hash(&mut number);
            }
        }
        let number = number.finish();
        if let Some(known) = self.known.borrow().get(&number) {
            return known.clone();
        }
        let found: Rc<[Mistake]> = self.read(line, next, before).into();
        let mut known = self.known.borrow_mut();
        if known.len() > 2000 {
            known.clear();
        }
        known.insert(number, found.clone());
        found
    }
    /// Where a good word ends in a line that started in the one before, or 0.
    fn goes_over(&self, last: &[u8], line: &[u8]) -> usize {
        let from = last.len().saturating_sub(LONGEST * 4);
        let from = (from..last.len())
            .find(|at| last[*at] & 0xc0 != 0x80)
            .unwrap_or(from);
        let starts = |b: &u8| !matches!(b, b' ' | b'\t' | b'*' | b'/' | b'#' | b'"');
        let Some(start) = line.iter().position(starts) else {
            return 0;
        };
        let mut text = chars(&last[from..]);
        let end = text.len();
        text.push((0, ' '));
        let more = line.len().min(start + LONGEST);
        text.extend(
            chars(&line[start..more])
                .into_iter()
                .map(|(at, c)| (start + at, c)),
        );
        let mut at = 0;
        while at < end {
            let (next, kind) = self.word(&text, at);
            if next > end + 1 {
                let place = text.get(next).map_or(more, |(at, _)| *at);
                return if kind.is_none() { place } else { 0 };
            }
            at = next;
        }
        0
    }
    /// Whether a line of plain letters is all good. If this says no, the line is read with care.
    fn all_good(&self, line: &[u8], before: Before) -> bool {
        if !self.simple || !line.is_ascii() {
            return false;
        }
        let mut own = self.scratch.take();
        let typed = &mut own.0;
        let mut at = 0;
        let mut good = true;
        while good {
            let Some(next) = line[at..].iter().position(|b| is_letter(char::from(*b))) else {
                break;
            };
            let from = at + next;
            let gap = |b: u8| self.gap_chars.contains(char::from(b));
            if self.odd_starts && line[at..from].iter().any(|b| gap(*b)) {
                good = false;
                break;
            }
            let rest = &line[from..];
            let len = rest
                .iter()
                .position(|b| !is_letter(char::from(*b)))
                .unwrap_or(rest.len());
            at = from + len;
            let word = || {
                let near = chars(&rest[..rest.len().min(LONGEST * 2)]);
                self.longest(&near, 0)
                    .filter(|(_, verdict)| *verdict == Verdict::Good)
            };
            // "Don't" is one word, if a list has it.
            let long = rest.get(len).filter(|b| gap(**b)).and_then(|_| word());
            if let Some((len, _)) = long {
                at = from + len;
            }
            good = long.is_some()
                || len < LONGEST && {
                    typed.clear();
                    let letters = rest[..len].iter().enumerate();
                    letters.for_each(|(at, b)| typed.push(char::from(*b), at + 1));
                    self.verdict(typed, len) == Some(Verdict::Good)
                };
            good = good && !(rest[0].is_ascii_lowercase() && self.may_start(line, from, before));
        }
        self.scratch.replace(own);
        good
    }
    /// Whether a sentence starts here, in a plain line.
    fn may_start(&self, line: &[u8], at: usize, before: Before) -> bool {
        if self.capital.is_none() {
            return false;
        }
        let ask = |from: usize| {
            let text: Vec<Char> = line[from..at]
                .iter()
                .map(|b| char::from(*b))
                .enumerate()
                .collect();
            self.starts_sentence(&text, at - from, before)
        };
        match at
            .checked_sub(2)
            .map(|last| (last, line[last], line[last + 1]))
        {
            Some((last, c, b' ')) if !matches!(c, b' ' | b'\t') => {
                let known = &self.after[usize::from(c)];
                known.get().unwrap_or_else(|| {
                    let starts = ask(last);
                    known.set(Some(starts));
                    starts
                })
            }
            _ => ask(line[..at]
                .iter()
                .rposition(|b| !matches!(b, b' ' | b'\t'))
                .unwrap_or(0)),
        }
    }
    pub(super) fn read(&self, line: &[u8], next: Option<&[u8]>, before: Before) -> Vec<Mistake> {
        self.tries.set(TRIES);
        if self.all_good(line, before) {
            return Vec::new();
        }
        let next = next.filter(|_| self.has_blanks);
        let mut text = chars(line);
        let len = text.len();
        // A word of two parts can go on in the next line, after what starts a comment.
        if let Some(next) = next {
            let starts = |b: &u8| !matches!(b, b' ' | b'\t' | b'*' | b'/' | b'#' | b'"');
            if let Some(from) = next.iter().position(starts) {
                let most = next.len().min(from + LONGEST);
                text.push((line.len(), ' '));
                text.extend(
                    chars(&next[from..most])
                        .into_iter()
                        .map(|(_, c)| (line.len(), c)),
                );
            }
        }
        let mut found = Vec::new();
        let place = |at: usize| text.get(at).map_or(line.len(), |(at, _)| *at);
        // A good word of the line before can end in this one.
        let mut at = match before {
            Before::Line(last) if self.has_blanks => {
                let over = self.goes_over(last, line);
                text[..len]
                    .iter()
                    .position(|(at, _)| *at >= over)
                    .unwrap_or(len)
            }
            _ => 0,
        };
        while at < len {
            let c = text[at].1;
            if self.no_break && self.is_letter(&text, at) {
                let end = self.run(&text, at);
                self.unbroken(&text, at, end, &mut |from, to| {
                    let (from, to) = (place(from), place(to));
                    found.push(Mistake {
                        from,
                        to,
                        kind: Kind::Bad,
                    });
                });
                at = end.min(at + LONGEST / 2);
                continue;
            }
            let (mut end, mut kind) = self.word(&text, at);
            let small = is_letter(c) && upper(c) != c;
            if small && kind != Some(Kind::Bad) && self.starts_sentence(&text[..len], at, before) {
                (end, kind) = (self.run(&text, at), Some(Kind::Caps));
            }
            if let Some(kind) = kind {
                let (from, to) = (place(at), place(end));
                found.push(Mistake { from, to, kind });
            }
            at = end;
        }
        found
    }
}

/// The first part of a compound has the case of its list, and a capital can start it.
fn compound_fits(typed: &str, found: &Found) -> bool {
    fits(typed, found) || typed == with_capital(found.text) && case_of(found.text) == Case::Lower
}

/// How long the first word of several is that start with capitals.
fn piece(text: &[Char]) -> usize {
    #[derive(Clone, Copy, PartialEq)]
    enum Shape {
        Small,
        Capital,
        Digit,
    }
    let shape = |at: usize| {
        text.get(at).map(|(_, c)| match () {
            () if c.is_uppercase() => Shape::Capital,
            () if c.is_numeric() => Shape::Digit,
            () => Shape::Small,
        })
    };
    for at in 1..text.len() {
        let ends = match (shape(at - 1), shape(at)) {
            (Some(Shape::Small), Some(Shape::Capital)) => true,
            (Some(Shape::Capital), Some(Shape::Capital)) => shape(at + 1) == Some(Shape::Small),
            (Some(Shape::Capital), Some(Shape::Digit)) => true,
            (Some(Shape::Small), Some(Shape::Digit)) => {
                let after = (at..text.len()).find(|at| shape(*at) != Some(Shape::Digit));
                after.is_none_or(|after| shape(after) == Some(Shape::Capital))
            }
            (Some(Shape::Digit), Some(Shape::Capital)) => true,
            (Some(Shape::Digit), Some(Shape::Small)) => {
                (0..at).all(|at| shape(at) == Some(Shape::Digit))
            }
            _ => false,
        };
        // "The" is one piece, and so is what starts with one capital.
        if ends {
            return at;
        }
    }
    text.len()
}
