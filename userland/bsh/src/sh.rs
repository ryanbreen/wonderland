//! What a whole text of sh does with variables: where it names one, what sh makes of a value there,
//! and which ones get a value from the text itself.
//!
//! Nothing here runs. A text that sh would refuse gives places that do not matter, because sh then
//! runs none of it.
use crate::{
    text::Bytes,
    words::{end_of_document, is_name, name_length, read_mark, Mark, SIGNS},
};
use std::ops::Range;

/// What a text of sh names that JavaScript can have.
#[derive(Clone, Debug, PartialEq)]
pub enum Seen {
    /// `$name` or `${name}`.
    Name(Bytes),
    /// `${...}` with an expression of JavaScript.
    Script(Bytes),
    /// The name in something that only sh can compute, such as `${name%.c}` and `$((name + 1))`.
    Operand(Bytes),
}
/// What sh does with a value. The later ones allow less.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Use {
    Text,
    /// It gives it to a variable, and computes it if that is one for whole numbers.
    Given,
    /// It takes it for the name of a variable, and runs a command in an index of that.
    Name,
    /// It computes it, and runs a command in an index.
    Number,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub seen: Seen,
    /// Where the text is that a value can stand for.
    pub at: usize,
    pub end: usize,
    /// Whether sh takes a value there as one text without more quotes.
    pub quoted: bool,
    /// Whether it is a whole word where sh takes any number of words.
    pub alone: bool,
    /// Whether it is the whole name of a file in a redirection.
    pub file: bool,
    /// Whether sh comes there before it runs or decides anything, and only once.
    pub first: bool,
    pub used: Use,
    /// In how many `$(...)` it is.
    depth: u32,
}
#[derive(Debug, Default)]
pub struct Reading {
    pub places: Vec<Place>,
    /// The variables that the text gives a value. They are of sh in all of it.
    pub sets: Vec<Bytes>,
}

/// Finds an expression of JavaScript after `${`, and gives its length.
type Script<'a> = dyn FnMut(&[u8]) -> Option<usize> + 'a;

/// Read a whole text of sh.
pub fn read(text: &[u8], script: &mut Script) -> Reading {
    let mut own = Reader {
        s: text,
        script,
        places: Vec::new(),
        sets: Vec::new(),
        marks: Vec::new(),
        depth: 0,
        first: true,
        escapes: false,
        integers: false,
    };
    own.commands(0, text.len(), Close::End);
    let (mut places, integers) = (own.places, own.integers);
    for place in &mut places {
        if place.used == Use::Given {
            place.used = if integers { Use::Number } else { Use::Text };
        }
    }
    places.sort_by_key(|own| own.at);
    Reading {
        places,
        sets: own.sets,
    }
}

/// What ends a list of commands.
#[derive(Clone, Copy, PartialEq)]
enum Close {
    End,
    /// `)`.
    Paren,
    /// `;;` or `esac`.
    Case,
}
/// What is around a `$`.
#[derive(Clone, Copy, Default)]
struct Around {
    quoted: bool,
    /// Whether it is in an arithmetic expression.
    sum: bool,
}
/// A word, with its text up to the first part that sh has to give.
struct Found {
    at: usize,
    end: usize,
    text: Bytes,
    /// Whether the text is all of it.
    known: bool,
    places: Range<usize>,
    first: bool,
}
impl Found {
    fn is(&self, text: &[u8]) -> bool {
        self.known && self.text == text
    }
}

/// The signs of `[[` that compute what is on both sides.
const COMPARES: [&[u8]; 6] = [b"-eq", b"-ne", b"-lt", b"-le", b"-gt", b"-ge"];
/// The commands of sh that take assignments as arguments.
const DECLARES: [&[u8]; 5] = [b"export", b"readonly", b"declare", b"typeset", b"local"];

struct Reader<'a, 'b> {
    s: &'a [u8],
    script: &'a mut Script<'b>,
    places: Vec<Place>,
    sets: Vec<Bytes>,
    /// The here-documents that begin on the next line.
    marks: Vec<(Mark, bool)>,
    depth: u32,
    first: bool,
    /// Whether `\"` is a quote, as in `` "`echo \"a\"`" ``.
    escapes: bool,
    /// Whether the text makes a variable one for whole numbers.
    integers: bool,
}

impl<'a> Reader<'a, '_> {
    fn rest(&self, i: usize, end: usize) -> &'a [u8] {
        self.s.get(i..end).unwrap_or_default()
    }
    fn at(&self, i: usize, end: usize) -> u8 {
        self.rest(i, end).first().copied().unwrap_or_default()
    }
    /// The place behind blanks, and behind lines that go on.
    fn blanks(&self, mut i: usize, end: usize) -> usize {
        loop {
            match self.rest(i, end) {
                [b' ' | b'\t' | b'\r', ..] => i += 1,
                [b'\\', b'\n', ..] => i += 2,
                _ => return i,
            }
        }
    }
    /// The same with empty lines and comments.
    fn lines(&self, mut i: usize, end: usize) -> usize {
        loop {
            i = self.blanks(i, end);
            match self.at(i, end) {
                b'\n' => i += 1,
                b'#' => i = self.comment(i, end),
                _ => return i,
            }
        }
    }
    fn comment(&self, i: usize, end: usize) -> usize {
        let rest = self.rest(i, end);
        i + rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len())
    }
    /// The word at a place, if it has nothing that is special.
    fn plain(&self, i: usize, end: usize) -> &'a [u8] {
        let rest = self.rest(i, end);
        let ends = |b: &u8| SIGNS.contains(b) || b"'\"`$\\".contains(b);
        let len = rest.iter().position(ends).unwrap_or(rest.len());
        match rest.get(len).is_none_or(|b| SIGNS.contains(b)) {
            true => &rest[..len],
            false => &[],
        }
    }
    fn set(&mut self, name: &[u8]) {
        self.sets.push(name.to_vec());
    }
    fn add(&mut self, seen: Seen, at: usize, end: usize, around: Around) {
        self.places.push(Place {
            seen,
            at,
            end,
            quoted: around.quoted || around.sum,
            alone: false,
            file: false,
            first: self.first,
            used: if around.sum { Use::Number } else { Use::Text },
            depth: self.depth,
        });
    }
    /// Say what sh does with a word. What is in `$(...)` in it is for another command.
    fn mark(&mut self, word: &Found, used: Use) {
        let depth = self.depth;
        for place in &mut self.places[word.places.clone()] {
            if place.depth == depth {
                place.used = place.used.max(used);
            }
        }
    }
    /// Say that a word is one, whatever is in it.
    fn one(&mut self, word: &Found) {
        for place in &mut self.places[word.places.clone()] {
            place.alone &= place.depth != self.depth;
        }
    }

    /// Read commands up to what ends them, and give its place.
    fn commands(&mut self, mut i: usize, end: usize, close: Close) -> usize {
        while i < end {
            let rest = self.rest(i, end);
            i = match rest[0] {
                b' ' | b'\t' | b'\r' => i + 1,
                b'\\' if rest.get(1) == Some(&b'\n') => i + 2,
                b'\n' => {
                    self.first = false;
                    self.documents(i + 1, end)
                }
                b'#' => self.comment(i, end),
                b';' if close == Close::Case && matches!(rest.get(1), Some(b';' | b'&')) => {
                    return i;
                }
                b')' if close == Close::Paren => return i,
                b'&' if rest.get(1) == Some(&b'>') => self.command(i, end).max(i + 1),
                // All programs of a pipeline start, whatever the others do.
                b'|' if rest.get(1) != Some(&b'|') => {
                    i + 1 + usize::from(rest.get(1) == Some(&b'&'))
                }
                b';' | b'&' | b'|' | b')' => {
                    self.first = false;
                    i + 1
                }
                b'(' => {
                    let sum = rest.starts_with(b"((");
                    match sum.then(|| self.sum(i + 2, end, b"))")).flatten() {
                        Some(end) => end,
                        None => self.commands(i + 1, end, Close::Paren) + 1,
                    }
                }
                _ if close == Close::Case && self.plain(i, end) == b"esac" => return i,
                _ => self.command(i, end).max(i + 1),
            };
        }
        end
    }

    /// Read one command without what is in it, such as the lists of `if`.
    fn command(&mut self, mut i: usize, end: usize) -> usize {
        let mut words: Vec<Found> = Vec::new();
        let mut given = Vec::new();
        loop {
            i = self.blanks(i, end);
            if let Some(next) = self.redirect(i, end, &words) {
                i = next;
                continue;
            }
            match self.at(i, end) {
                _ if i >= end => break,
                b'\n' | b';' | b'&' | b'|' | b')' | b'#' => break,
                b'(' => {
                    let after = self.blanks(i + 1, end);
                    if words.len() == 1 && self.at(after, end) == b')' {
                        // A function, which can run at any time.
                        self.first = false;
                        return after + 1;
                    }
                    break;
                }
                _ => {}
            }
            if words.is_empty() {
                if let Some(next) = self.assignment(i, end, &mut given) {
                    i = next;
                    continue;
                }
                if let Some(next) = given.is_empty().then(|| self.reserved(i, end)).flatten() {
                    return next;
                }
            }
            let name = words.iter().find(|own| !is_prefix(own));
            let is = |known: &[&[u8]]| name.is_some_and(|own| known.iter().any(|k| own.is(k)));
            let (sums, declares) = (is(&[b"let"]), is(&DECLARES));
            let from = (self.places.len(), self.sets.len());
            let word = self.word(i, end, false);
            if word.end == i {
                break;
            }
            i = word.end;
            if sums {
                self.places.truncate(from.0);
                self.sets.truncate(from.1);
                self.sum(word.at, word.end, b"");
            } else if declares && word.text.ends_with(b"=") && self.at(i, end) == b'(' {
                i = self.array(i + 1, end);
            }
            words.push(word);
        }
        if words.is_empty() {
            self.sets.extend(given);
        } else {
            // What stands before a command is only for that.
            self.command_of_sh(&words);
        }
        i
    }

    /// Read `name=value` before a command.
    fn assignment(&mut self, i: usize, end: usize, given: &mut Vec<Bytes>) -> Option<usize> {
        let len = name_length(self.rest(i, end));
        let mut at = i + len;
        let index = match self.at(at, end) {
            _ if len == 0 => return None,
            b'[' => Some((at + 1, self.end_of_index(at + 1, end)?)),
            _ => None,
        };
        at = index.map_or(at, |(_, end)| end + 1);
        at += match self.rest(at, end) {
            [b'=', ..] => 1,
            [b'+', b'=', ..] => 2,
            _ => return None,
        };
        given.push(self.s[i..i + len].to_vec());
        if let Some((from, to)) = index {
            self.sum(from, to, b"");
        }
        Some(self.given(at, end))
    }
    /// Read what a variable gets.
    fn given(&mut self, i: usize, end: usize) -> usize {
        match self.at(i, end) {
            b'(' => self.array(i + 1, end),
            _ => {
                let word = self.word(i, end, false);
                self.one(&word);
                self.mark(&word, Use::Given);
                word.end
            }
        }
    }
    /// Where `]` is for a `[` before this place.
    fn end_of_index(&self, i: usize, end: usize) -> Option<usize> {
        let mut deep = 0;
        for (at, b) in self.rest(i, end).iter().enumerate() {
            match b {
                b'[' => deep += 1,
                b']' if deep == 0 => return Some(i + at),
                b']' => deep -= 1,
                b'\n' => return None,
                _ => {}
            }
        }
        None
    }
    /// Read the elements of `name=(...)`.
    fn array(&mut self, mut i: usize, end: usize) -> usize {
        loop {
            i = self.lines(i, end);
            if i >= end || self.at(i, end) == b')' {
                return (i + 1).min(end);
            }
            if self.at(i, end) == b'[' {
                let to = self.end_of_index(i + 1, end);
                let after = to.map_or(0, |to| match self.rest(to + 1, end) {
                    [b'=', ..] => to + 2,
                    [b'+', b'=', ..] => to + 3,
                    _ => 0,
                });
                if let Some(to) = to.filter(|_| after > 0) {
                    self.sum(i + 1, to, b"");
                    i = self.given(after, end);
                    continue;
                }
            }
            let word = self.word(i, end, false);
            self.mark(&word, Use::Given);
            i = word.end.max(i + 1);
        }
    }

    /// Read a word that begins or joins a command.
    fn reserved(&mut self, i: usize, end: usize) -> Option<usize> {
        let word = self.plain(i, end);
        let after = i + word.len();
        match word {
            b"!" | b"{" | b"}" | b"if" | b"fi" | b"done" | b"esac" => {}
            b"time" => {
                let next = self.blanks(after, end);
                if self.plain(next, end) == b"-p" {
                    return Some(next + 2);
                }
            }
            // Whether it comes there is open, and how often.
            b"then" | b"else" | b"elif" | b"do" | b"while" | b"until" => self.first = false,
            b"function" => {
                self.first = false;
                let next = self.blanks(after, end);
                return Some(next + self.plain(next, end).len());
            }
            b"coproc" => {
                let next = self.blanks(after, end);
                let name = self.plain(next, end);
                let body = self.blanks(next + name.len(), end);
                if is_name(name) && matches!(self.at(body, end), b'{' | b'(') {
                    self.set(name);
                    return Some(body);
                }
                self.set(b"COPROC");
            }
            b"for" => return Some(self.repeat(after, end)),
            b"select" => {
                self.set(b"REPLY");
                return Some(self.repeat(after, end));
            }
            b"case" => return Some(self.case(after, end)),
            b"[[" => return Some(self.test(after, end)),
            _ => return None,
        }
        Some(after)
    }
    /// Read `for` and `select` up to `do`.
    fn repeat(&mut self, i: usize, end: usize) -> usize {
        let mut i = self.blanks(i, end);
        if self.rest(i, end).starts_with(b"((") {
            self.first = false;
            return self.sum(i + 2, end, b"))").unwrap_or(i + 2);
        }
        let len = name_length(self.rest(i, end));
        self.set(&self.rest(i, end)[..len]);
        let next = self.lines(i + len, end);
        if self.plain(next, end) != b"in" {
            return i + len;
        }
        i = next + 2;
        loop {
            i = self.blanks(i, end);
            let word = self.word(i, end, false);
            if word.end == i || self.at(i, end) == b'#' {
                return i;
            }
            self.mark(&word, Use::Given);
            i = word.end;
        }
    }
    /// Read `case` up to its end.
    fn case(&mut self, i: usize, end: usize) -> usize {
        let i = self.blanks(i, end);
        let word = self.word(i, end, false);
        self.one(&word);
        let mut i = self.lines(word.end, end);
        if self.plain(i, end) != b"in" {
            return i;
        }
        i += 2;
        self.first = false;
        loop {
            i = self.lines(i, end);
            if i >= end || self.plain(i, end) == b"esac" {
                return (i + 4).min(end);
            }
            i += usize::from(self.at(i, end) == b'(');
            loop {
                i = self.blanks(i, end);
                let word = self.word(i, end, false);
                self.one(&word);
                i = self.blanks(word.end, end);
                if self.at(i, end) != b'|' {
                    break;
                }
                i += 1;
            }
            i = self.commands((i + 1).min(end), end, Close::Case);
            let signs = |b: &&u8| b";&".contains(b);
            i += self.rest(i, end).iter().take_while(signs).count();
        }
    }
    /// Read what is in `[[`.
    fn test(&mut self, mut i: usize, end: usize) -> usize {
        let mut words: Vec<Option<Found>> = Vec::new();
        loop {
            i = self.lines(i, end);
            match self.rest(i, end) {
                [] | [b';', ..] => break,
                [b'&', b'&', ..] | [b'|', b'|', ..] => {
                    self.first = false;
                    words.push(None);
                    i += 2;
                    continue;
                }
                [b'(' | b')' | b'<' | b'>' | b'&' | b'|', ..] => {
                    words.push(None);
                    i += 1;
                    continue;
                }
                _ => {}
            }
            if self.plain(i, end) == b"]]" {
                i += 2;
                break;
            }
            let matches = matches!(words.last(), Some(Some(own)) if own.is(b"=~"));
            let word = self.word(i, end, matches);
            self.one(&word);
            i = word.end.max(i + 1);
            words.push(Some(word));
        }
        let mut sums = Vec::new();
        for (at, word) in words.iter().enumerate() {
            let Some(word) = word else { continue };
            let next = words.get(at + 1).and_then(Option::as_ref);
            if at > 0 && COMPARES.iter().any(|own| word.is(own)) {
                let before = words[at - 1].as_ref();
                sums.extend(
                    before
                        .into_iter()
                        .chain(next)
                        .map(|own| (own.at, own.end, own.first)),
                );
            }
            if let Some(next) = next.filter(|_| word.is(b"-v")) {
                self.mark(next, Use::Name);
            }
        }
        for (from, to, first) in sums {
            self.places.retain(|own| own.at < from || own.at >= to);
            let old = std::mem::replace(&mut self.first, first);
            self.sum(from, to, b"");
            self.first = old;
        }
        i
    }

    /// Read a redirection, if one begins there.
    fn redirect(&mut self, i: usize, end: usize, words: &[Found]) -> Option<usize> {
        let rest = self.rest(i, end);
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        let mut name = None;
        let mut at = i + digits;
        if let [b'{', own @ ..] = rest {
            let len = name_length(own);
            if len > 0 && own.get(len) == Some(&b'}') {
                name = Some(own[..len].to_vec());
                at = i + len + 2;
            }
        }
        at += match self.rest(at, end) {
            [b'&', b'>', b'>', ..] if at == i => 3,
            [b'&', b'>', ..] if at == i => 2,
            // A part of a word.
            [b'<' | b'>', b'(', ..] if at == i => return None,
            [b'<', b'<', b'<', ..] => {
                let from = self.blanks(at + 3, end);
                let word = self.word(from, end, false);
                self.one(&word);
                // `read` gives it to a variable.
                let reads = words.iter().any(|own| own.is(b"read"));
                self.mark(&word, if reads { Use::Given } else { Use::Text });
                self.sets.extend(name);
                return Some(word.end);
            }
            [b'<', b'<', ..] => {
                let (next, mark) = read_mark(&self.s[..end], at + 2);
                self.marks.extend(mark.map(|own| (own, self.first)));
                self.sets.extend(name);
                return Some(next);
            }
            [b'<', b'&' | b'>', ..] | [b'>', b'>' | b'&' | b'|', ..] => 2,
            [b'<' | b'>', ..] => 1,
            _ => return None,
        };
        self.sets.extend(name);
        let from = self.blanks(at, end);
        let word = self.word(from, end, false);
        for place in &mut self.places[word.places.clone()] {
            place.file |= place.alone && place.depth == self.depth;
        }
        Some(word.end)
    }

    /// The length of a double quote.
    fn quote(&self, i: usize, end: usize) -> usize {
        match self.rest(i, end) {
            [b'"', ..] => 1,
            [b'\\', b'"', ..] if self.escapes => 2,
            _ => 0,
        }
    }
    /// Read a word. That after `=~` can have signs.
    fn word(&mut self, at: usize, end: usize, matches: bool) -> Found {
        let mut own = Found {
            at,
            end: at,
            text: Bytes::new(),
            known: true,
            places: self.places.len()..0,
            first: self.first,
        };
        // How many parentheses of a pattern are open.
        let mut deep = 0;
        let mut i = at;
        while i < end {
            let rest = self.rest(i, end);
            let (b, next) = (rest[0], rest.get(1).copied());
            let quote = self.quote(i, end);
            i = match b {
                _ if quote > 0 => self.double(i + quote, end, Around::default(), Some(&mut own)),
                b'\'' => {
                    let text = &rest[1..];
                    let len = text.iter().position(|b| *b == b'\'').unwrap_or(text.len());
                    if own.known {
                        own.text.extend(&text[..len]);
                    }
                    (i + len + 2).min(end)
                }
                b'\\' => {
                    own.text.extend(next.filter(|b| own.known && *b != b'\n'));
                    (i + 2).min(end)
                }
                b'$' => {
                    own.known = false;
                    self.dollar(i, end, Around::default())
                }
                b'`' => {
                    own.known = false;
                    self.back(i, end, false)
                }
                b'<' | b'>' if next == Some(b'(') => {
                    own.known = false;
                    self.nested(i + 2, end)
                }
                b'(' if matches || deep > 0 || i > at && b"?*+@!".contains(&self.s[i - 1]) => {
                    deep += 1;
                    own.known = false;
                    i + 1
                }
                b')' if deep > 0 => {
                    deep -= 1;
                    i + 1
                }
                b' ' | b'\t' | b'|' if deep > 0 => i + 1,
                b'|' | b'<' | b'>' if matches => i + 1,
                _ if SIGNS.contains(&b) => break,
                _ => {
                    if own.known {
                        own.text.push(b);
                    }
                    i + 1
                }
            };
        }
        own.end = i;
        own.places.end = self.places.len();
        if let [place] = &mut self.places[own.places.clone()] {
            place.alone |= place.at == at && place.end == i;
        }
        own
    }
    /// Read on behind a double quote up to the next one.
    fn double(
        &mut self,
        mut i: usize,
        end: usize,
        around: Around,
        mut word: Option<&mut Found>,
    ) -> usize {
        let around = Around {
            quoted: true,
            ..around
        };
        while i < end {
            let quote = self.quote(i, end);
            if quote > 0 {
                return i + quote;
            }
            let b = self.s[i];
            let mut text = &self.s[i..=i];
            let next = match b {
                b'\\' => {
                    text = &self.s[i + 1..(i + 2).min(end)];
                    (i + 2).min(end)
                }
                b'$' => self.dollar(i, end, around),
                b'`' => self.back(i, end, true),
                _ => i + 1,
            };
            if let Some(word) = word.as_deref_mut() {
                word.known &= !b"$`".contains(&b);
                if word.known {
                    word.text.extend(text);
                }
            }
            i = next;
        }
        end
    }
    /// Read `` `...` ``.
    fn back(&mut self, i: usize, end: usize, quoted: bool) -> usize {
        let mut to = i + 1;
        while to < end && self.s[to] != b'`' {
            to += 1 + usize::from(self.s[to] == b'\\');
        }
        let to = to.min(end);
        let old = std::mem::replace(&mut self.escapes, quoted);
        self.inside(i + 1, to, Close::End);
        self.escapes = old;
        (to + 1).min(end)
    }
    /// Read on behind `$(` up to its end.
    fn nested(&mut self, i: usize, end: usize) -> usize {
        (self.inside(i, end, Close::Paren) + 1).min(end)
    }
    /// Read commands of another sh, which begin anew.
    fn inside(&mut self, i: usize, end: usize, close: Close) -> usize {
        let marks = std::mem::take(&mut self.marks);
        let first = self.first;
        self.depth += 1;
        let i = self.commands(i, end, close);
        self.depth -= 1;
        self.first = first;
        self.marks = marks;
        i
    }

    /// Read what a `$` starts.
    fn dollar(&mut self, i: usize, end: usize, around: Around) -> usize {
        let rest = self.rest(i + 1, end);
        match rest {
            [b'(', b'(', ..] => match self.sum(i + 3, end, b"))") {
                Some(end) => end,
                // A list in parentheses.
                None => self.nested(i + 2, end),
            },
            [b'(', ..] => self.nested(i + 2, end),
            [b'[', ..] => self.sum(i + 2, end, b"]").unwrap_or(i + 2),
            [b'{', own @ ..] => match (self.script)(own) {
                Some(len) => {
                    let seen = Seen::Script(own[..len].to_vec());
                    self.add(seen, i, i + len + 3, around);
                    i + len + 3
                }
                None => self.variable(i, end, around),
            },
            [b'\'', own @ ..] if !around.quoted && !around.sum => {
                let mut at = 0;
                while at < own.len() && own[at] != b'\'' {
                    at += 1 + usize::from(own[at] == b'\\');
                }
                (i + at + 3).min(end)
            }
            [b, ..] if b.is_ascii_digit() || b"?$!#*@-".contains(b) => i + 2,
            _ => {
                let len = name_length(rest);
                if len > 0 {
                    let seen = Seen::Name(rest[..len].to_vec());
                    self.add(seen, i, i + len + 1, around);
                }
                i + len + 1
            }
        }
    }
    /// Read `${...}`.
    fn variable(&mut self, i: usize, end: usize, around: Around) -> usize {
        let mut at = i + 2;
        let sign = match self.rest(at, end) {
            [b @ (b'#' | b'!'), next, ..] if *next != b'}' => *b,
            _ => 0,
        };
        at += usize::from(sign > 0);
        let len = name_length(self.rest(at, end));
        let name = self.s[at..at + len].to_vec();
        let mut own = None;
        if len == 0 {
            // `${10}` and `${@}`.
            let rest = self.rest(at, end);
            let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
            let special = rest.first().is_some_and(|b| b"@*?$!#-".contains(b));
            at += digits.max(usize::from(special));
        } else {
            at += len;
            if sign == 0 && self.at(at, end) == b'}' {
                self.add(Seen::Name(name), i, at + 1, around);
                return at + 1;
            }
            own = Some(self.places.len());
            self.add(Seen::Operand(name.clone()), i, i + 2, around);
            let lists = [&b"*}"[..], b"@}", b"[@]}", b"[*]}"];
            let lists = lists.iter().any(|own| self.rest(at, end).starts_with(own));
            match sign {
                // The length, and the names or the numbers of others.
                b'#' => self.places[at_of(own)].used = Use::Text,
                b'!' if lists => self.places[at_of(own)].used = Use::Text,
                b'!' => self.places[at_of(own)].used = Use::Name,
                _ => {}
            }
        }
        if self.at(at, end) == b'[' {
            at = self.sum(at + 1, end, b"]").unwrap_or(at + 1);
        }
        let pattern = Around {
            quoted: false,
            ..around
        };
        let rest = self.rest(at, end);
        match rest {
            [b':', b'-' | b'?' | b'+', ..] => self.brace(at + 2, end, around, false),
            [b':', b'=', ..] | [b'=', ..] => {
                self.sets.extend((len > 0).then_some(name));
                let from = self.places.len();
                let next = self.brace(at + 1, end, around, false);
                for place in &mut self.places[from..] {
                    place.used = place.used.max(Use::Given);
                }
                next
            }
            // Where a part begins, and how long it is.
            [b':', ..] => self.sum(at + 1, end, b"}").unwrap_or(at + 1),
            // sh reads the value as a prompt, and runs what is in it.
            [b'@', b'P', ..] => {
                if let Some(own) = own {
                    self.places[own].used = Use::Name;
                }
                self.brace(at + 2, end, around, false)
            }
            [b'/', ..] => {
                let all = usize::from(self.at(at + 1, end) == b'/');
                let to = self.brace(at + 1 + all, end, pattern, true);
                match self.s[to - 1] {
                    b'/' => self.brace(to, end, around, false),
                    _ => to,
                }
            }
            [b'%' | b'#' | b'^' | b',', ..] => self.brace(at + 1, end, pattern, false),
            _ => self.brace(at, end, around, false),
        }
    }
    /// Read on up to the end of `${...}`, or up to a `/` if one ends it too.
    fn brace(&mut self, mut i: usize, end: usize, around: Around, slash: bool) -> usize {
        while i < end {
            let quote = self.quote(i, end);
            i = match self.s[i] {
                _ if quote > 0 => self.double(i + quote, end, around, None),
                b'}' => return i + 1,
                b'/' if slash => return i + 1,
                b'\\' => i + 2,
                b'$' => self.dollar(i, end, around),
                b'`' => self.back(i, end, around.quoted),
                b'\'' if !around.quoted => {
                    let rest = self.rest(i + 1, end);
                    i + 2 + rest.iter().position(|b| *b == b'\'').unwrap_or(rest.len())
                }
                _ => i + 1,
            };
        }
        end
    }

    /// Read an arithmetic expression up to what closes it. Nothing comes if that is not there. An
    /// empty `close` is for one that goes on to the end.
    fn sum(&mut self, mut i: usize, end: usize, close: &[u8]) -> Option<usize> {
        let from = (self.places.len(), self.sets.len());
        let around = Around {
            quoted: true,
            sum: true,
        };
        let mut deep = 0;
        // Whether `++` or `--` is right before.
        let mut steps = false;
        while i < end {
            let rest = self.rest(i, end);
            if deep == 0 && !close.is_empty() && rest.starts_with(close) {
                return Some(i + close.len());
            }
            let len = name_length(rest);
            let old = std::mem::take(&mut steps);
            i = match rest[0] {
                b'\\' => i + 2,
                b'$' => self.dollar(i, end, around),
                b'`' => self.back(i, end, false),
                b'(' | b'[' => {
                    deep += 1;
                    i + 1
                }
                b')' | b']' if deep == 0 => break,
                b')' | b']' => {
                    deep -= 1;
                    i + 1
                }
                b' ' | b'\t' | b'\n' | b'"' | b'\'' => {
                    steps = old;
                    i + 1
                }
                b'0'..=b'9' => {
                    let known = |b: &&u8| b.is_ascii_alphanumeric() || b"_#@".contains(b);
                    i + rest.iter().take_while(known).count()
                }
                _ if rest.starts_with(b"++") || rest.starts_with(b"--") => {
                    steps = true;
                    i + 2
                }
                _ if len > 0 => {
                    let mut after = i + len;
                    if self.at(after, end) == b'[' {
                        after = self.end_of_index(after + 1, end).map_or(after, |at| at + 1);
                    }
                    let name = rest[..len].to_vec();
                    if old || changes(self.rest(self.blanks(after, end), end)) {
                        self.set(&name);
                    }
                    self.add(Seen::Operand(name), i, i + len, around);
                    i + len
                }
                _ => i + 1,
            };
        }
        if close.is_empty() {
            return Some(end);
        }
        self.places.truncate(from.0);
        self.sets.truncate(from.1);
        None
    }

    /// Read the here-documents that begin at a place.
    fn documents(&mut self, mut i: usize, end: usize) -> usize {
        for (mark, first) in std::mem::take(&mut self.marks) {
            let to = end_of_document(&self.s[..end], i, &mark).unwrap_or(end);
            let to = to.min(end);
            if !mark.quoted {
                let old = std::mem::replace(&mut self.first, first);
                self.document(i, to);
                self.first = old;
            }
            i = to;
        }
        i
    }
    fn document(&mut self, mut i: usize, end: usize) {
        let around = Around {
            quoted: true,
            sum: false,
        };
        while i < end {
            i = match self.s[i] {
                b'\\' => i + 2,
                b'$' => self.dollar(i, end, around),
                b'`' => self.back(i, end, false),
                _ => i + 1,
            };
        }
    }

    /// See what a command of sh does with the variables that its words name.
    fn command_of_sh(&mut self, words: &[Found]) {
        let skipped = words.iter().take_while(|own| is_prefix(own)).count();
        let Some((name, args)) = words[skipped..].split_first() else {
            return;
        };
        if !name.known {
            return;
        }
        match &name.text[..] {
            b"read" => {
                let (_, names, rest) = options(args, b"dinNptu", b"a");
                if names.is_empty() && rest.is_empty() {
                    self.set(b"REPLY");
                }
                names.into_iter().chain(rest).for_each(|own| self.name(own));
            }
            b"mapfile" | b"readarray" => {
                let (_, _, rest) = options(args, b"dnOsuCc", b"");
                if rest.is_empty() {
                    self.set(b"MAPFILE");
                }
                rest.iter().for_each(|own| self.name(own));
            }
            b"unset" => {
                let (_, _, rest) = options(args, b"", b"");
                rest.iter().for_each(|own| self.name(own));
            }
            b"printf" => {
                let names = options(args, b"", b"v").1;
                names.into_iter().for_each(|own| self.name(own));
            }
            b"wait" => {
                let names = options(args, b"", b"p").1;
                names.into_iter().for_each(|own| self.name(own));
            }
            b"getopts" => {
                args.get(1).into_iter().for_each(|own| self.name(own));
                self.set(b"OPTARG");
                self.set(b"OPTIND");
            }
            b"test" | b"[" => {
                for two in args.windows(2).filter(|two| two[0].is(b"-v")) {
                    self.mark(&two[1], Use::Name);
                }
            }
            own if DECLARES.contains(&own) => {
                let (letters, _, rest) = options(args, b"", b"");
                let has = |known: &[u8]| letters.iter().any(|b| known.contains(b));
                self.integers |= has(b"i");
                if has(b"pfF") {
                    return;
                }
                let exports = matches!(own, b"export" | b"readonly") || has(b"x");
                for word in rest {
                    if exports && word.known && is_name(&word.text) {
                        // It keeps its value, which can be one of JavaScript.
                        let seen = Seen::Operand(word.text.clone());
                        self.add(seen, word.at, word.at, Around::default());
                        continue;
                    }
                    self.name(word);
                    // sh reads the text of an array, and the name of another variable.
                    if has(b"aAn") {
                        self.mark(word, Use::Name);
                    }
                }
            }
            _ => {}
        }
    }
    /// Take an argument for the name of a variable that gets a value, with that value if it is there.
    fn name(&mut self, word: &Found) {
        let len = name_length(&word.text);
        let next = word.text.get(len);
        if len > 0 && (next.is_none() && word.known || next.is_some_and(|b| b"=+[".contains(b))) {
            self.set(&word.text[..len]);
        }
        let given = word.text.contains(&b'=');
        self.mark(word, if given { Use::Given } else { Use::Name });
    }
}

fn at_of(own: Option<usize>) -> usize {
    own.unwrap_or_default()
}
/// Whether the command is the next word.
fn is_prefix(word: &Found) -> bool {
    word.is(b"command") || word.is(b"builtin")
}
/// Whether a name before this text gets a value in an arithmetic expression.
fn changes(after: &[u8]) -> bool {
    let signs = [
        &b"+="[..],
        b"-=",
        b"*=",
        b"/=",
        b"%=",
        b"&=",
        b"|=",
        b"^=",
        b"<<=",
        b">>=",
        b"++",
        b"--",
    ];
    after.starts_with(b"=") && !after.starts_with(b"==")
        || signs.iter().any(|own| after.starts_with(own))
}
/// The letters of the options of a command, the names that some of them take, and the other words.
/// `takes` has the letters that take a text, and `names` those that take a name.
fn options<'a>(
    args: &'a [Found],
    takes: &[u8],
    names: &[u8],
) -> (Bytes, Vec<&'a Found>, &'a [Found]) {
    let (mut letters, mut found) = (Bytes::new(), Vec::new());
    let mut rest = args;
    while let Some((word, after)) = rest.split_first() {
        let Some(group @ [_, ..]) = word.text.strip_prefix(b"-") else {
            // `declare +x` takes something away.
            if word.text.starts_with(b"+") {
                rest = after;
                continue;
            }
            break;
        };
        rest = after;
        if group == b"-" {
            break;
        }
        let ends = |b: &u8| takes.contains(b) || names.contains(b);
        let at = group.iter().position(ends);
        letters.extend(&group[..at.map_or(group.len(), |at| at + 1)]);
        // The next word is for the last letter if nothing is behind it.
        let whole = word.known && at.is_some_and(|at| at + 1 == group.len());
        if let (true, Some((next, after))) = (whole, rest.split_first()) {
            found.extend(at.filter(|at| names.contains(&group[*at])).map(|_| next));
            rest = after;
        }
    }
    (letters, found, rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn see(text: &str) -> Reading {
        // An expression of JavaScript is `${j.` and what follows, here up to the first brace.
        let mut script = |own: &[u8]| {
            let len = own.iter().position(|b| *b == b'}');
            len.filter(|_| own.starts_with(b"j."))
        };
        read(text.as_bytes(), &mut script)
    }

    #[test]
    fn a_line_of_sh_sets_its_own_names() {
        for line in [
            "n=1",
            "a; n+=1",
            "for n in a",
            "x | while read -r a n",
            "((n++))",
            "(( -- n ))",
            "n[0]=1",
            "n[a + 1]=(1 2)",
            "printf -v n a",
            "read -p 'Delete (y/n)? ' n",
            "read -p \"Sure; $(a b) delete?\" -r n; b",
            "read \"n\"",
            "command read -ra n",
            ": ${n:=/tmp/none}",
            "echo \"a ${n=b}\"",
            "echo $((a + (n += 2)))",
            "echo $[n = 2]",
            "exec {n}> f",
            "a && declare -a n=(1 2)",
            "export n=1",
            "a; let 'b = 1' \"n = 2\"",
            "a; let n++",
            "$(n=1)",
            "\"`n=1`\"",
            "case a in b) n=1;; esac",
            "if a; then n=1; fi",
            "f() { local n; }",
            "x > f n=1; n=2 > f",
            "a &> f; n=1",
            "coproc n { a; }",
            "cat <<E\n${n:=1}\nE",
            "cat <<E\na\nE\nn=1",
            "[[ a -eq n=1 ]]",
            "getopts ab n",
        ] {
            assert!(see(line).sets.contains(&b"n".to_vec()), "{line}");
        }
        for line in [
            "a $n",
            "a ${n}=",
            "a --n=1",
            "a.n=1",
            "an=1",
            "((n == 1))",
            "((n <= 1 && n != 2))",
            "for a in $n",
            "echo n=1 \"$(date)\" file=$n",
            "echo read n; echo for n in a",
            "echo '; n=1'",
            "echo \"; n=1\"",
            "echo a # n=1",
            "n=1 a",
            "read -p n a",
            "cat <<'E'\nn=1\nE",
            "cat <<E\nn=1\nE",
            "export n; a",
            "declare -p n",
            "echo ${n:-1} ${#n}",
        ] {
            assert!(!see(line).sets.contains(&b"n".to_vec()), "{line}");
        }
    }
    #[test]
    fn sh_computes_some_places() {
        let used = |line: &str| {
            let places = see(line).places;
            let own = places.iter().filter(|own| match &own.seen {
                Seen::Name(name) | Seen::Operand(name) => name == b"n",
                Seen::Script(_) => true,
            });
            own.map(|own| own.used).max()
        };
        for line in [
            "echo $((n))",
            "echo $(($n + 1))",
            "echo \"$((\"$n\"))\"",
            "echo $[n] $[$n]",
            "[[ 3 -eq  $n ]]",
            "[[ $n  -eq 3 ]]",
            "[[ \"$n\"\t-lt 3 ]]",
            "[[ ${n%K} -gt 100 && a ]]",
            "[[ a && n -gt 100 ]]",
            "echo ${f:$n}",
            "echo ${f: $n}",
            "echo ${f: -$n:2}",
            "echo ${f:1:n}",
            "echo \"${@:$n}\"",
            "echo ${a[$n]} b",
            "a[$n]=1",
            "a=([$n]=1)",
            "a; let \"b = $n\"",
            "a; let b=n",
            "declare -i b; b=$n",
            "declare -i b=$n",
            "declare -i b; for b in $n; do a; done",
            "declare -i b; read b <<< $n",
            "for ((i = n; i < 3; i++)); do a; done",
            "cat <<E\n$((n))\nE",
            "echo $(( ${j.a} ))",
        ] {
            assert_eq!(used(line), Some(Use::Number), "{line}");
        }
        for line in [
            "unset $n",
            "read \"$n\"",
            "[[ -v $n ]]",
            "[ -v \"$n\" ]",
            "printf -v $n a",
            "echo ${!n}",
            "declare $n=1",
            "declare -a b=$n",
            "echo ${n@P}",
        ] {
            assert_eq!(used(line), Some(Use::Name), "{line}");
        }
        for line in [
            "echo \"$(date)\" \"user[$n]\"",
            "echo user[$n]",
            "echo $((${#n} + 1))",
            "[[ $n == $n ]]",
            "[[ $(a $n) -eq 3 ]]",
            "[ $n -eq 3 ]",
            "echo a -eq $n",
            "echo $n [[ 1 -eq 2",
            "read -p \"$n\" a",
            "b=$n; declare c=$n",
            "echo ${n:-1} ${n%.c} ${b:-$n}",
            "for b in $n; do a; done",
            "case $n in $n) a;; esac",
            "echo ${!n@}",
        ] {
            assert_eq!(used(line), Some(Use::Text), "{line}");
        }
    }
    #[test]
    fn a_value_keeps_its_place() {
        let show = |line: &str| {
            let list = see(line).places.into_iter().map(|own| {
                let signs = [
                    (own.quoted, "q"),
                    (own.alone, "a"),
                    (own.file, "f"),
                    (own.first, "1"),
                ];
                let signs = signs.iter().filter(|(has, _)| *has);
                let signs: String = signs.map(|(_, sign)| *sign).collect();
                format!("{}:{signs}", &line[own.at..own.end])
            });
            list.collect::<Vec<_>>().join(" ")
        };
        for (line, expected) in [
            ("a $n \"$n\" x$n; b $n", "$n:a1 $n:q1 $n:1 $n:a"),
            ("sort >| $n b", "$n:af1"),
            (
                "a >\\\n $n 2>& $n &> $n <> ${n}",
                "$n:af1 $n:af1 $n:af1 ${n}:af1",
            ),
            ("a <<< $n > $n/x", "$n:1 $n:1"),
            ("a <($n b) `$n` | b $n && c $n", "$n:a1 $n:a1 $n:a1 $n:a"),
            ("x=$n; a=($n)", "$n:1 $n:a"),
            ("[[ $n == a && $n ]]", "$n:1 $n:"),
            ("for f in $n; do a $n; done", "$n:a1 $n:a"),
            ("case $n in $n) a $n; esac; a $n", "$n:1 $n: $n:a $n:a"),
            ("while a $n; do b; done", "$n:a"),
            ("if a $n; then b $n; fi", "$n:a1 $n:a"),
            ("f() { a $n; }", "$n:a"),
            ("a <<E && b <<F\n$n '$n'\nE\n$n\nF", "$n:q1 $n:q1 $n:q"),
            ("a ${b%$n} \"${b%$n}\" \"${b:-$n}\"", "$n:1 $n:1 $n:q1"),
            ("a \"${b/$n/$n}\"", "$n:1 $n:q1"),
            ("\"`a \\\"$n\\\" $n`\" $n", "$n:q1 $n:a1 $n:a1"),
            ("a '$n' \\$n $'\\'$n' $n # $n", "$n:a1"),
            ("a ${j.b} $((echo a $n); b)", "${j.b}:a1 $n:a1"),
            ("a @($n|b) $n", "$n:1 $n:a1"),
            ("[[ a =~ ^($n|b)$ && $n ]]", "$n:1 $n:"),
        ] {
            let found = show(line);
            // The names behind `${` are for sh.
            let found: Vec<_> = found
                .split(' ')
                .filter(|own| !own.starts_with("${:"))
                .collect();
            assert_eq!(found.join(" "), expected, "{line}");
        }
    }
    #[test]
    fn any_text_ends() {
        let text = "a=(b \"$n\" `c` ${d:-e}) <<E && [[ $((f[1])) -eq 2 ]] | case x in (y) z;; esac\n$g\nE\n";
        for from in 0..text.len() {
            for to in from..text.len() {
                see(&text[from..to]);
            }
        }
    }
}
