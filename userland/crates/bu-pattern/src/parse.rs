//! From the text of a pattern to a tree.
use super::{bytes, options, sets, Error, Flags, Parsed};
use bu_pcre::class::others;
use bu_regex::tree::{Assert, Tree};
use sets::Runs;
use std::ops::Range;

type Result<T> = std::result::Result<T, Error>;

const NEST: usize = 250;

/// How the letters without regard to case come out.
#[derive(Clone, Copy, PartialEq)]
enum Letters {
    /// As themselves: the search knows that it has no regard to case.
    Plain,
    /// As sets of all their cases.
    Sets,
}

struct Parser {
    chars: Vec<char>,
    at: usize,
    flags: Flags,
    depth: usize,
    names: Vec<(u32, String, Range<usize>)>,
    groups: u32,
    literal: bool,
    capital: bool,
    crlf: bool,
    /// Letters with a regard to case, letters without, and those that are ASCII's alone.
    minded: bool,
    folded: bool,
    /// There are sets with a regard to case.
    strict: bool,
    ascii: bool,
    /// Something stands for bytes that are no characters.
    raw: bool,
    unicode_words: bool,
    ascii_words: bool,
    letters: Letters,
    bytes: bool,
    /// The first mistake that shows only in a pattern whose syntax is right.
    late: Option<Error>,
}

/// A member of a set in brackets.
enum Member {
    Char(char),
    Set(Runs),
}

/// What an escape stands for.
enum Escape {
    Char(char),
    /// A byte, by its number.
    Byte(char),
    Set(Runs),
    Assert(Assert, bool),
}

fn error(message: &'static str, span: Range<usize>) -> Error {
    Error {
        message,
        spans: vec![span],
        perl: false,
    }
}

const UNKNOWN: &str = "Unicode property not found";
const DECIMAL: &str = "repetition quantifier expects a valid decimal";
const MISSING: &str = "repetition operator missing expression";
const BOUNDARY: &str =
    "special word boundary assertion is either unclosed or contains an invalid character";
const CHOICES: &str = "unrecognized special word boundary assertion, \
                       valid choices are: start, end, start-half or end-half";

pub(super) fn read(pattern: &str, flags: Flags) -> Result<Parsed> {
    let chars: Vec<char> = pattern.chars().collect();
    let run = |letters, bytes| {
        let mut parser = Parser {
            chars: chars.clone(),
            at: 0,
            flags,
            depth: 0,
            names: Vec::new(),
            groups: 0,
            literal: false,
            capital: false,
            crlf: flags.crlf,
            minded: false,
            folded: false,
            strict: false,
            ascii: false,
            raw: false,
            unicode_words: false,
            ascii_words: false,
            letters,
            bytes,
            late: None,
        };
        let tree = parser.alternatives(None)?;
        if parser.peek().is_some() {
            return Err(error("unopened group", parser.at..parser.at + 1));
        }
        match parser.late.take() {
            Some(late) => Err(late),
            None => Ok((parser, tree)),
        }
    };
    let (mut parser, mut tree) = run(Letters::Plain, false)?;
    // Without Unicode a match may start inside a character.
    let raw = parser.raw || !flags.unicode;
    let mut icase = parser.folded && !parser.minded && !parser.ascii && !raw;
    icase &= !parser.strict || is_closed(&tree);
    if raw || !icase && (parser.folded || parser.ascii) {
        (parser, tree) = run(Letters::Sets, raw)?;
    }
    if parser.unicode_words && (raw || parser.ascii_words) {
        let message = "word boundaries of Unicode cannot be together with (?-u)";
        return Err(error(message, 0..0));
    }
    let names = parser.names.into_iter().map(|(number, name, _)| (number, name));
    Ok(Parsed {
        tree,
        names: names.collect(),
        groups: parser.groups,
        literal: parser.literal,
        capital: parser.capital,
        crlf: parser.crlf,
        options: options(raw, icase, !raw && !parser.ascii_words),
    })
}

/// Whether all sets of TREE have all cases of their letters.
fn is_closed(tree: &Tree) -> bool {
    match tree {
        Tree::Set(runs) => sets::close(runs.clone(), false) == *runs,
        Tree::Group(_, tree) | Tree::Repeat { tree, .. } => is_closed(tree),
        Tree::Concat(all) | Tree::Alternate(all) => all.iter().all(is_closed),
        Tree::Empty | Tree::Char(_) | Tree::Assert(_) => true,
    }
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }
    fn next_is(&self, text: &str) -> bool {
        let mut rest = self.chars[self.at..].iter();
        text.chars().all(|c| rest.next() == Some(&c))
    }
    fn eat(&mut self, text: &str) -> bool {
        let found = self.next_is(text);
        if found {
            self.at += text.chars().count();
        }
        found
    }
    /// Pass what a verbose pattern has for its readers alone.
    fn spaces(&mut self) {
        while let Some(c) = self.peek().filter(|_| self.flags.verbose) {
            if c == '#' {
                while self.peek().is_some_and(|c| c != '\n') {
                    self.at += 1;
                }
            } else if c.is_whitespace() {
                self.at += 1;
            } else {
                break;
            }
        }
    }
    fn deeper(&mut self) -> Result<()> {
        self.depth += 1;
        if self.depth > NEST {
            let message = "exceed the maximum number of nested parentheses/brackets (250)";
            return Err(error(message, self.at..self.close()));
        }
        Ok(())
    }
    /// The end of the group or set that starts here.
    fn close(&self) -> usize {
        let mut depth = 0;
        let mut at = self.at;
        while let Some(c) = self.chars.get(at) {
            at += 1;
            match c {
                '\\' => at += 1,
                '(' | '[' => depth += 1,
                ')' | ']' if depth == 1 => return at,
                ')' | ']' => depth -= 1,
                _ => {}
            }
        }
        self.at + 1
    }

    fn char(&mut self, c: char) -> Tree {
        self.literal = true;
        self.capital |= c.is_uppercase();
        let has_cases = match self.flags.unicode {
            true => others(c).next().is_some(),
            false => c.is_ascii_alphabetic(),
        };
        if has_cases {
            match (self.flags.icase, self.flags.unicode) {
                (false, _) => self.minded = true,
                (true, true) => self.folded = true,
                (true, false) => self.ascii = true,
            }
        }
        if has_cases && self.flags.icase && self.letters == Letters::Sets {
            let all = sets::close(vec![(c, c)], !self.flags.unicode);
            return self.set(all, false);
        }
        match self.bytes {
            true => bytes::char(c),
            false => Tree::Char(c),
        }
    }

    /// RUNS as a tree, where those of BYTES are numbers of bytes.
    fn set(&mut self, runs: Runs, bytes: bool) -> Tree {
        if bytes && runs.last().is_some_and(|run| !run.1.is_ascii()) {
            self.raw = true;
        }
        match self.bytes && !bytes {
            true => bytes::runs(&runs),
            false => Tree::Set(runs),
        }
    }

    /// What is up to the end of a group or of the pattern. OPEN is where the group starts.
    fn alternatives(&mut self, open: Option<usize>) -> Result<Tree> {
        let flags = self.flags;
        let mut arms = Vec::new();
        loop {
            arms.push(self.sequence()?);
            match self.peek() {
                Some('|') => self.at += 1,
                Some(_) => break,
                None => match open {
                    Some(open) => return Err(error("unclosed group", open..open + 1)),
                    None => break,
                },
            }
        }
        self.flags = flags;
        // Characters that stand alone are a set. Where letters without a regard to case are
        // still characters, all of them are such.
        let folds = self.folded && self.letters == Letters::Plain;
        let single = |tree: &Tree| match tree {
            Tree::Char(c) if folds => Some(sets::close(vec![(*c, *c)], false)),
            Tree::Char(c) => Some(vec![(*c, *c)]),
            Tree::Set(runs) => Some(runs.clone()),
            _ => None,
        };
        if arms.len() > 1 {
            if let Some(all) = arms.iter().map(single).collect::<Option<Vec<_>>>() {
                return Ok(Tree::Set(sets::tidy(all.concat())));
            }
        }
        Ok(match arms.len() {
            1 => arms.remove(0),
            _ => Tree::Alternate(arms),
        })
    }

    fn sequence(&mut self) -> Result<Tree> {
        let mut all: Vec<Tree> = Vec::new();
        // Whether a repeat can follow.
        let mut atom = false;
        loop {
            self.spaces();
            let start = self.at;
            let Some(c) = self.peek() else {
                break;
            };
            match c {
                '|' | ')' => break,
                '*' | '+' | '?' | '{' => {
                    if !atom {
                        return Err(error(MISSING, start..start + 1));
                    }
                    let (min, max) = self.bounds()?;
                    let lazy = self.eat("?");
                    let Some(tree) = all.pop() else {
                        return Err(error(MISSING, start..start + 1));
                    };
                    all.push(Tree::Repeat {
                        tree: Box::new(tree),
                        min,
                        max,
                        greedy: lazy == self.flags.swap,
                    });
                    continue;
                }
                '(' => {
                    let tree = self.group()?;
                    atom = tree.is_some();
                    all.extend(tree);
                    continue;
                }
                '[' => {
                    let runs = self.class()?;
                    self.strict |= !self.flags.icase;
                    let tree = self.set(runs, !self.flags.unicode);
                    all.push(tree);
                }
                '\\' => {
                    let tree = match self.escape()? {
                        Escape::Char(c) => self.char(c),
                        Escape::Byte(c) => self.set(vec![(c, c)], true),
                        Escape::Set(mut runs) => {
                            match self.flags.icase {
                                true => runs = sets::close(runs, !self.flags.unicode),
                                false => self.strict = true,
                            }
                            self.set(runs, !self.flags.unicode)
                        }
                        Escape::Assert(assert, word) => {
                            self.unicode_words |= word && self.flags.unicode;
                            self.ascii_words |= word && !self.flags.unicode;
                            Tree::Assert(assert)
                        }
                    };
                    all.push(tree);
                }
                _ => {
                    self.at += 1;
                    let tree = match c {
                        '.' => self.dot(),
                        '^' if self.flags.lines => Tree::Assert(Assert::LineStart),
                        '^' => Tree::Assert(Assert::TextStart),
                        '$' if self.flags.lines => Tree::Assert(Assert::LineEnd),
                        '$' => Tree::Assert(Assert::TextEnd),
                        _ => self.char(c),
                    };
                    all.push(tree);
                }
            }
            atom = true;
        }
        Ok(match all.len() {
            0 => Tree::Empty,
            1 => all.remove(0),
            _ => Tree::Concat(all),
        })
    }

    fn dot(&mut self) -> Tree {
        let mut stop = Vec::new();
        if !self.flags.dot_all {
            stop.push(('\n', '\n'));
            if self.flags.crlf {
                stop.push(('\r', '\r'));
            }
        }
        let bytes = !self.flags.unicode;
        self.set(sets::not(&stop, bytes), bytes)
    }

    /// The bounds of the repeat here.
    fn bounds(&mut self) -> Result<(u32, Option<u32>)> {
        let open = self.at;
        self.at += 1;
        match self.chars[open] {
            '*' => return Ok((0, None)),
            '+' => return Ok((1, None)),
            '?' => return Ok((0, Some(1))),
            _ => {}
        }
        let unclosed = |at: usize| error("unclosed counted repetition", open..at);
        let min = self.decimal()?.ok_or_else(|| unclosed(self.at))?;
        let mut max = Some(min);
        if self.eat(",") {
            self.blanks();
            max = match self.peek() {
                Some('}') => None,
                _ => Some(self.decimal()?.ok_or_else(|| unclosed(self.at))?),
            };
        }
        if !self.eat("}") {
            return Err(unclosed(self.at));
        }
        if max.is_some_and(|max| max < min) {
            let message = "invalid repetition count range, the start must be <= the end";
            return Err(error(message, open..self.at));
        }
        Ok((min, max))
    }
    fn blanks(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.at += 1;
        }
    }
    /// None at the end of the pattern.
    fn decimal(&mut self) -> Result<Option<u32>> {
        self.blanks();
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.at += 1;
        }
        let digits: String = self.chars[start..self.at].iter().collect();
        if digits.is_empty() {
            return match self.peek() {
                None => Ok(None),
                Some(_) => Err(error(DECIMAL, start..start + 1)),
            };
        }
        let number = digits.parse();
        let number = number.map_err(|_| error("decimal literal invalid", start..self.at))?;
        self.blanks();
        Ok(Some(number))
    }

    /// The group here, or none if it changes flags.
    fn group(&mut self) -> Result<Option<Tree>> {
        let open = self.at;
        for text in ["(?<=", "(?<!", "(?=", "(?!"] {
            if self.next_is(text) {
                let message = "look-around, including look-ahead and look-behind, is not supported";
                return Err(Error {
                    perl: true,
                    ..error(message, open..open + text.len())
                });
            }
        }
        self.deeper()?;
        self.at += 1;
        self.spaces();
        let mut number = None;
        let mut flags = self.flags;
        if self.eat("?P<") || self.eat("?<") {
            self.groups += 1;
            number = Some(self.groups);
            self.name()?;
        } else if self.next_is("?") {
            let sign = self.at;
            self.at += 1;
            flags = match self.changes()? {
                Some((flags, false)) => {
                    if self.at == sign + 2 {
                        return Err(error(MISSING, sign..sign + 1));
                    }
                    self.depth -= 1;
                    self.flags = flags;
                    self.crlf |= flags.crlf;
                    return Ok(None);
                }
                Some((flags, true)) => flags,
                None => return Err(error("unclosed group", open..open + 1)),
            };
        } else {
            self.groups += 1;
            number = Some(self.groups);
        }
        let outer = std::mem::replace(&mut self.flags, flags);
        self.crlf |= flags.crlf;
        let tree = self.alternatives(Some(open))?;
        self.at += 1;
        self.flags = outer;
        self.depth -= 1;
        Ok(Some(match number {
            Some(number) => Tree::Group(number, Box::new(tree)),
            // It is an atom even if it is empty.
            None => tree,
        }))
    }

    fn name(&mut self) -> Result<()> {
        let start = self.at;
        let mut name = String::new();
        loop {
            let Some(c) = self.peek() else {
                return Err(error("unclosed capture group name", self.at..self.at));
            };
            if c == '>' {
                break;
            }
            let first = c == '_' || c.is_alphabetic();
            let later = c.is_alphanumeric() || matches!(c, '.' | '[' | ']');
            if !first && (name.is_empty() || !later) {
                return Err(error("invalid capture group character", self.at..self.at + 1));
            }
            name.push(c);
            self.at += 1;
        }
        let span = start..self.at;
        if name.is_empty() {
            return Err(error("empty capture group name", span.start..span.end + 1));
        }
        self.at += 1;
        if let Some(known) = self.names.iter().find(|known| known.1 == name) {
            return Err(Error {
                message: "duplicate capture group name",
                spans: vec![known.2.clone(), span],
                perl: false,
            });
        }
        self.names.push((self.groups, name, span));
        Ok(())
    }

    /// The flags after a `(?`, and whether a group with them follows. None at the end.
    fn changes(&mut self) -> Result<Option<(Flags, bool)>> {
        let mut flags = self.flags;
        let mut seen: Vec<(char, usize)> = Vec::new();
        loop {
            let Some(c) = self.peek() else {
                return Ok(None);
            };
            let here = self.at..self.at + 1;
            if c == ')' || c == ':' {
                if let Some(&('-', at)) = seen.last() {
                    return Err(error("dangling flag negation operator", at..at + 1));
                }
                self.at += 1;
                return Ok(Some((flags, c == ':')));
            }
            let on = !seen.iter().any(|flag| flag.0 == '-');
            match c {
                'i' => flags.icase = on,
                'm' => flags.lines = on,
                's' => flags.dot_all = on,
                'U' => flags.swap = on,
                'u' => flags.unicode = on,
                'x' => flags.verbose = on,
                'R' => flags.crlf = on,
                '-' => {}
                _ => return Err(error("unrecognized flag", here)),
            }
            if let Some(&(_, at)) = seen.iter().find(|flag| flag.0 == c) {
                return Err(Error {
                    message: match c {
                        '-' => "flag negation operator repeated",
                        _ => "duplicate flag",
                    },
                    spans: vec![at..at + 1, here],
                    perl: false,
                });
            }
            seen.push((c, self.at));
            self.at += 1;
        }
    }

    fn escape(&mut self) -> Result<Escape> {
        let open = self.at;
        self.at += 1;
        let Some(c) = self.peek() else {
            let message = "incomplete escape sequence, reached end of pattern prematurely";
            return Err(error(message, open..self.at));
        };
        self.at += 1;
        let plain = |c| Ok(Escape::Char(c));
        let bytes = !self.flags.unicode;
        match c {
            '0'..='9' => Err(Error {
                perl: true,
                ..error("backreferences are not supported", open..self.at)
            }),
            'x' | 'u' | 'U' => {
                // Only two digits after an x are the number of a byte.
                let byte = bytes && c == 'x' && !self.next_is("{");
                let c = self.hex(c)?;
                match c {
                    '\u{80}'..=sets::LAST if byte => Ok(Escape::Byte(c)),
                    _ => plain(c),
                }
            }
            'p' | 'P' => self.property(open, c == 'P').map(Escape::Set),
            'd' | 's' | 'w' => Ok(Escape::Set(sets::kind(c, bytes))),
            'D' | 'S' | 'W' => {
                let kind = sets::kind(c.to_ascii_lowercase(), bytes);
                Ok(Escape::Set(sets::not(&kind, bytes)))
            }
            'a' => plain('\u{7}'),
            'f' => plain('\u{c}'),
            't' => plain('\t'),
            'n' => plain('\n'),
            'r' => plain('\r'),
            'v' => plain('\u{b}'),
            'A' => Ok(Escape::Assert(Assert::TextStart, false)),
            'z' => Ok(Escape::Assert(Assert::TextEnd, false)),
            '<' => Ok(Escape::Assert(Assert::WordStart, true)),
            '>' => Ok(Escape::Assert(Assert::WordEnd, true)),
            'B' => Ok(Escape::Assert(Assert::NotWordBoundary, true)),
            'b' => self.boundary().map(|assert| Escape::Assert(assert, true)),
            ' ' if self.flags.verbose => plain(c),
            _ if c.is_ascii() && !c.is_ascii_alphanumeric() => plain(c),
            _ => Err(error("unrecognized escape sequence", open..self.at)),
        }
    }

    fn boundary(&mut self) -> Result<Assert> {
        let open = self.at;
        let letter = |c: &char| c.is_ascii_alphabetic() || *c == '-';
        if !self.next_is("{") || !self.chars.get(open + 1).is_some_and(letter) {
            return Ok(Assert::WordBoundary);
        }
        self.at += 1;
        while self.peek().as_ref().is_some_and(letter) {
            self.at += 1;
        }
        let name: String = self.chars[open + 1..self.at].iter().collect();
        if self.peek() != Some('}') {
            return Err(error(BOUNDARY, open..self.at));
        }
        self.at += 1;
        match name.as_str() {
            "start" => Ok(Assert::WordStart),
            "end" => Ok(Assert::WordEnd),
            "start-half" => Ok(Assert::AfterNonWord),
            "end-half" => Ok(Assert::BeforeNonWord),
            _ => Err(error(CHOICES, open + 1..self.at - 1)),
        }
    }

    fn hex(&mut self, letter: char) -> Result<char> {
        let digit = |c: Option<char>, at: usize| match c {
            Some(c) if c.is_ascii_hexdigit() => Ok(c),
            Some(_) => Err(error("invalid hexadecimal digit", at..at + 1)),
            None => {
                let message = "incomplete escape sequence, reached end of pattern prematurely";
                Err(error(message, at..at))
            }
        };
        let open = self.at;
        let mut digits = String::new();
        let mut span = open..open;
        if self.eat("{") {
            while self.peek() != Some('}') {
                digits.push(digit(self.peek(), self.at)?);
                self.at += 1;
            }
            span = open + 1..self.at;
            self.at += 1;
            if digits.is_empty() {
                return Err(error("hexadecimal literal empty", open..self.at));
            }
        } else {
            let count = match letter {
                'x' => 2,
                'u' => 4,
                _ => 8,
            };
            for _ in 0..count {
                digits.push(digit(self.peek(), self.at)?);
                self.at += 1;
            }
            span.end = self.at;
        }
        let number = u32::from_str_radix(&digits, 16).ok();
        let message = "hexadecimal literal is not a Unicode scalar value";
        number
            .and_then(char::from_u32)
            .ok_or_else(|| error(message, span))
    }

    fn property(&mut self, open: usize, negate: bool) -> Result<Runs> {
        let ended = |at: usize| {
            let message = "incomplete escape sequence, reached end of pattern prematurely";
            Err(error(message, at..at))
        };
        let name: String = if self.eat("{") {
            let start = self.at;
            while self.peek().is_some_and(|c| c != '}') {
                self.at += 1;
            }
            if self.peek().is_none() {
                return ended(self.at);
            }
            self.at += 1;
            self.chars[start..self.at - 1].iter().collect()
        } else {
            let Some(c) = self.peek() else {
                return ended(self.at);
            };
            self.at += 1;
            c.into()
        };
        let found = if self.flags.unicode {
            sets::property(&name).map_err(|unknown| match unknown {
                sets::Unknown::Name => UNKNOWN,
                sets::Unknown::Value => "Unicode property value not found",
            })
        } else {
            Err("Unicode not allowed here")
        };
        Ok(match found {
            Ok(runs) if negate => sets::not(&runs, false),
            Ok(runs) => runs,
            Err(message) => {
                self.late(message, open..self.at);
                Runs::new()
            }
        })
    }
    fn late(&mut self, message: &'static str, span: Range<usize>) {
        self.late.get_or_insert_with(|| error(message, span));
    }

    /// The set in brackets here.
    fn class(&mut self) -> Result<Runs> {
        let bytes = !self.flags.unicode;
        let open = self.at;
        self.deeper()?;
        self.at += 1;
        self.spaces();
        let negate = self.eat("^");
        self.spaces();
        let mut union = Runs::new();
        let mut dashes = false;
        while self.eat("-") {
            dashes = true;
            union.push(('-', '-'));
            self.spaces();
        }
        if !dashes && self.eat("]") {
            union.push((']', ']'));
            self.spaces();
        }
        let start = open..self.at;
        let mut so_far: Option<(Runs, char)> = None;
        loop {
            self.spaces();
            let Some(c) = self.peek() else {
                return Err(error("unclosed character class", start));
            };
            let operator = ["&&", "--", "~~"].into_iter().find(|op| self.next_is(op));
            if c == ']' || operator.is_some() {
                let mut set = sets::tidy(std::mem::take(&mut union));
                if self.flags.icase {
                    set = sets::close(set, bytes);
                }
                let set = match so_far.take() {
                    Some((left, '&')) => sets::both(&left, &set),
                    Some((left, '-')) => sets::both(&left, &sets::not(&set, bytes)),
                    Some((left, _)) => {
                        let shared = sets::not(&sets::both(&left, &set), bytes);
                        sets::both(&sets::tidy([left, set].concat()), &shared)
                    }
                    None => set,
                };
                if operator.is_none() {
                    self.at += 1;
                    self.depth -= 1;
                    return Ok(match negate {
                        true => sets::not(&set, bytes),
                        false => set,
                    });
                }
                self.at += 2;
                so_far = Some((set, c));
                continue;
            }
            if c == '[' {
                match self.posix() {
                    Some(runs) => union.extend(runs),
                    None => union.extend(self.class()?),
                }
                continue;
            }
            let from = self.at;
            let member = self.member()?;
            let first = from..self.at;
            self.spaces();
            let dash = self.at;
            let ranged = self.eat("-") && {
                self.spaces();
                !matches!(self.peek(), Some(']' | '-') | None)
            };
            if !ranged {
                self.at = dash;
                match member {
                    Member::Char(c) => union.push((c, c)),
                    Member::Set(runs) => union.extend(runs),
                }
                continue;
            }
            let second = self.at;
            let last = self.member()?;
            let literal = "invalid range boundary, must be a literal";
            let (Member::Char(lo), Member::Char(hi)) = (&member, &last) else {
                let first_is = matches!(member, Member::Char(_));
                let span = if first_is { second..self.at } else { first };
                return Err(error(literal, span));
            };
            if lo > hi {
                let message = "invalid character class range, the start must be <= the end";
                return Err(error(message, from..self.at));
            }
            union.push((*lo, *hi));
        }
    }

    /// A class such as `[:alpha:]`, if one is here.
    fn posix(&mut self) -> Option<Runs> {
        let bytes = !self.flags.unicode;
        let rest = &self.chars[self.at..];
        let rest = rest.strip_prefix(&['[', ':'])?;
        let (rest, negate) = match rest.strip_prefix(&['^']) {
            Some(rest) => (rest, true),
            None => (rest, false),
        };
        let end = rest.iter().position(|&c| c == ':')?;
        if rest.get(end + 1) != Some(&']') {
            return None;
        }
        let runs = sets::ascii_class(&rest[..end].iter().collect::<String>())?;
        self.at += 2 + usize::from(negate) + end + 2;
        Some(match negate {
            true => sets::not(&runs, bytes),
            false => runs,
        })
    }

    fn member(&mut self) -> Result<Member> {
        let open = self.at;
        let Some(c) = self.peek() else {
            return Err(error("unclosed character class", open..open));
        };
        let c = if c == '\\' {
            match self.escape()? {
                Escape::Char(c) => c,
                Escape::Byte(c) => return Ok(Member::Char(c)),
                Escape::Set(runs) => return Ok(Member::Set(runs)),
                Escape::Assert(..) => {
                    let message = "invalid escape sequence found in character class";
                    return Err(error(message, open..self.at));
                }
            }
        } else {
            self.at += 1;
            c
        };
        self.literal = true;
        self.capital |= c.is_uppercase();
        if !self.flags.unicode && !c.is_ascii() {
            self.late("Unicode not allowed here", open..self.at);
        }
        Ok(Member::Char(c))
    }
}
