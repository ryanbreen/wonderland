//! Texts within code whose blanks are data: strings that go on in the next line, texts up to a
//! line with a word, and comments in brackets. A line that starts within one keeps its bytes,
//! whatever the language is. Each language only says how its texts start and end, by its own
//! standard, and here is the one rule for all: a text that begins has to end. If no end is found
//! up to the end of the file, what looked like its beginning was none, and the reading goes on
//! right behind it.
use crate::styles::Flow;
use crate::Visual;
use bu_lines::interrupted;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::HashMap;

/// As for colors: a longer line stays as it is. What it opens and closes still counts.
pub(crate) const LONGEST: usize = 10_000;
/// How many parts of a line are read between two looks for a Ctrl-C.
pub(crate) const PARTS: usize = 1024;
/// A text that is being typed has no end yet, so one that began in so many lines above the
/// cursor can lack it.
const TYPED: usize = 50;
/// How many bytes are read in all for ends that are not there, and how many for each one after
/// that.
const PATIENCE: usize = 20_000_000;
const LITTLE: usize = 1000;

pub(crate) fn letter(b: &u8) -> bool {
    b.is_ascii_alphanumeric() || *b == b'_' || !b.is_ascii()
}
pub(crate) fn find(text: &[u8], wanted: &[u8]) -> Option<usize> {
    let mut parts = text.windows(wanted.len());
    parts.position(|part| part.eq_ignore_ascii_case(wanted))
}
/// Where a string ends whose rest this is, after its mark. A backslash takes what comes next.
pub(crate) fn string_end(rest: &[u8], mark: &[u8]) -> Option<usize> {
    let mut at = 0;
    while at < rest.len() {
        if rest[at..].starts_with(mark) {
            return Some(at + mark.len());
        }
        at += 1 + usize::from(rest[at] == b'\\');
    }
    None
}
/// Where a pattern between slashes ends, after the second one. In a set of most languages a
/// slash is a character.
pub(crate) fn pattern_end(rest: &[u8], sets: bool) -> Option<usize> {
    let (mut at, mut set) = (0, false);
    while at < rest.len() {
        match rest[at] {
            b'\\' => at += 1,
            b'[' => set = sets,
            b']' => set = false,
            b'/' if !set => return Some(at + 1),
            _ => {}
        }
        at += 1;
    }
    None
}
/// Whether a backslash takes the end of a line.
fn continues(line: &[u8]) -> bool {
    line.iter().rev().take_while(|b| **b == b'\\').count() % 2 == 1
}
/// A name of letters, and how long it is.
fn name(text: &[u8]) -> usize {
    text.iter().take_while(|b| letter(b)).count()
}
/// The letters right before a place, of which more than a few are no prefix of a string.
fn prefix(line: &[u8], at: usize) -> &[u8] {
    let letters = line[..at].iter().rev().take(9).take_while(|b| letter(b));
    &line[at - letters.count()..at]
}
fn is_blank(text: &[u8]) -> bool {
    text.trim_ascii().is_empty()
}

/// The languages whose texts are known.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Tongue {
    Awk,
    C,
    Cmake,
    Cpp,
    Css,
    Dart,
    Go,
    Groovy,
    Java,
    Json,
    Kotlin,
    Lisp,
    Lua,
    Nginx,
    Perl,
    Php,
    Python,
    Rust,
    Sass,
    Scala,
    /// JavaScript and TypeScript.
    Script,
    Sharp,
    Shell,
    Sql,
    Swift,
    Terraform,
    Toml,
    Zig,
}

/// How the mark that ends a text can be in it.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Within {
    Never,
    /// After a backslash, or after a dollar.
    Slash,
    Dollar,
    /// As two of them, and in some dialects of SQL after a backslash too.
    Twice,
    Both,
}

/// What starts code in a text, such as ${ of a template. That code can have texts of its own.
#[derive(Clone, Copy, PartialEq)]
enum Holds {
    Nothing,
    /// ${ after as many $ as there are.
    Dollars(usize),
    /// ${, where $$ is a dollar.
    Scala,
    /// $(...), ${...}, and `...`.
    Shell,
    /// {$...} and ${...}.
    Php,
    /// ${...} and %{...}, where $${ and %%{ are characters.
    Terraform,
    /// {...} with as many braces, where two are one brace if one starts code.
    Braces(usize),
    /// \(...) with as many # after the backslash.
    Slash(usize),
    /// #{...}
    Sass,
}

enum Starts {
    Nothing,
    /// So many characters of the text.
    Skip(usize),
    /// Code after so many characters, and what ends it.
    Code(usize, u8),
}

impl Holds {
    fn starts(self, rest: &[u8]) -> Starts {
        let run = |b: u8| rest.iter().take_while(|other| **other == b).count();
        match (self, rest[0]) {
            (Self::Dollars(least), b'$') => match run(b'$') {
                many if many >= least && rest.get(many) == Some(&b'{') => {
                    Starts::Code(many + 1, b'}')
                }
                many => Starts::Skip(many),
            },
            (Self::Scala, b'$') => match rest.get(1) {
                Some(b'$') => Starts::Skip(2),
                Some(b'{') => Starts::Code(2, b'}'),
                _ => Starts::Nothing,
            },
            (Self::Shell, b'$') if rest.get(1) == Some(&b'(') => Starts::Code(2, b')'),
            (Self::Shell, b'`') => Starts::Code(1, b'`'),
            (Self::Php, b'{') if rest.get(1) == Some(&b'$') => Starts::Code(1, b'}'),
            (Self::Php, b'$') if rest.get(1) == Some(&b'{') => Starts::Code(2, b'}'),
            (Self::Terraform, b @ (b'$' | b'%')) => match rest {
                [_, b'{', ..] => Starts::Code(2, b'}'),
                [_, other, b'{', ..] if *other == b => Starts::Skip(3),
                _ => Starts::Nothing,
            },
            (Self::Braces(least), b'{') => match run(b'{') {
                many if least == 1 && many > 1 => Starts::Skip(2),
                many if many >= least => Starts::Code(many, b'}'),
                many => Starts::Skip(many),
            },
            (Self::Slash(signs), b'\\') => {
                let marks = rest[1..].iter().take(signs).take_while(|b| **b == b'#');
                match rest.get(1 + signs) {
                    _ if marks.count() < signs => Starts::Nothing,
                    Some(b'(') => Starts::Code(signs + 2, b')'),
                    _ => Starts::Skip(signs + 2),
                }
            }
            (Self::Sass, b'#') if rest.get(1) == Some(&b'{') => Starts::Code(2, b'}'),
            _ => Starts::Nothing,
        }
    }
}

/// A text that is open.
#[derive(Clone)]
struct Kept {
    end: Cow<'static, [u8]>,
    within: Within,
    holds: Holds,
    /// What starts another one in it, if that can be, and how many are open.
    start: Cow<'static, [u8]>,
    depth: usize,
    /// How many of its marks come: two for s/a/b/.
    times: usize,
    /// So many more of its last marks belong to it.
    more: usize,
    /// Letters after it belong to it.
    flags: bool,
    /// The quotation marks that count in ${a:-"b"} of the shell.
    quotes: &'static [u8],
    comment: bool,
    /// It ends with its line, unless a backslash can be last in that.
    short: bool,
}

impl Kept {
    fn new(end: impl Into<Cow<'static, [u8]>>, within: Within) -> Self {
        Self {
            end: end.into(),
            within,
            holds: Holds::Nothing,
            start: Cow::Borrowed(b""),
            depth: 1,
            times: 1,
            more: 0,
            flags: false,
            quotes: b"",
            comment: false,
            short: false,
        }
    }
    /// A string between slashes of Groovy.
    fn slashes() -> Self {
        Self::new(&b"/"[..], Within::Slash).holds(Holds::Dollars(1))
    }
    fn holds(self, holds: Holds) -> Self {
        Self { holds, ..self }
    }
    fn short(self) -> Self {
        Self {
            short: true,
            ..self
        }
    }
    fn comment(start: &'static str, end: &'static str, nests: bool) -> Self {
        Self {
            comment: true,
            start: if nests { start.as_bytes() } else { b"" }.into(),
            ..Self::new(end.as_bytes(), Within::Never)
        }
    }
    /// ${...} of the shell, whose quotation marks count as its parameter says. POSIX.1-2024,
    /// Shell Command Language, 2.6.2.
    fn parameter(rest: &[u8], quoted: bool) -> Self {
        let after = &rest[2..];
        let after = after.strip_prefix(b"!").unwrap_or(after);
        let after = &after[name(after)..];
        let pattern = !quoted || matches!(after.first(), Some(b'#' | b'%' | b'/' | b'['));
        Self {
            quotes: if pattern { b"\"'" } else { b"\"" },
            ..Self::new(&b"}"[..], Within::Slash).holds(Holds::Shell)
        }
    }
}

/// Code in a text.
#[derive(Clone)]
struct Code {
    close: u8,
    /// How many brackets of that kind are open in it, and how many others.
    depth: usize,
    others: usize,
    /// How many cases of the shell are open, whose patterns have a parenthesis without another,
    /// and whether a command can start here.
    cases: usize,
    first: bool,
    /// The last thing was a value, which a slash divides.
    value: bool,
    /// A calculation of the shell, where << moves bits.
    sum: bool,
    /// A format can follow after a colon.
    formats: bool,
}

#[derive(Clone)]
enum Level {
    Text(Kept),
    Code(Code),
    /// The format of a value, as in f"{a:>{b}}".
    Format,
}

/// What a line does to what is open.
pub(crate) enum Look {
    /// It ends there.
    Ends(usize),
    GoesOn,
    /// It should have ended.
    Broken,
}

/// A text that is open, with the code in it that is open, and so on.
#[derive(Clone)]
pub(crate) struct Open {
    tongue: Tongue,
    levels: Vec<Level>,
    /// The texts of a command in it, which come next.
    here: Vec<Here>,
}

impl Open {
    fn new(tongue: Tongue, kept: Kept) -> Self {
        Self {
            tongue,
            levels: vec![Level::Text(kept)],
            here: Vec::new(),
        }
    }
    /// What an operator such as q of Perl has, from its mark on, and whether another part with
    /// marks of its own comes after it. Perl's manual, perlop, Quote-Like Operators.
    pub(crate) fn quoted(mark: u8, parts: usize, flags: bool) -> (Self, bool) {
        let (start, end): (&'static [u8], &'static [u8]) = match mark {
            b'(' => (b"(", b")"),
            b'[' => (b"[", b"]"),
            b'{' => (b"{", b"}"),
            b'<' => (b"<", b">"),
            _ => (b"", b""),
        };
        let twice = parts == 2 && !end.is_empty();
        let end = match end {
            b"" => Cow::Owned(vec![mark]),
            _ => Cow::Borrowed(end),
        };
        let kept = Kept {
            start: start.into(),
            times: if twice { 1 } else { parts },
            flags: flags && !twice,
            ..Kept::new(end, Within::Slash)
        };
        (Self::new(Tongue::Perl, kept), twice)
    }
    pub(crate) fn slashes() -> Self {
        Self::new(Tongue::Groovy, Kept::slashes())
    }
    pub(crate) fn is_comment(&self) -> bool {
        matches!(self.levels.first(), Some(Level::Text(text)) if text.comment)
    }
    /// The same text where only its last mark counts: a comment in a dialect where no other can be
    /// in it, or a string with code that is not whole.
    fn flat(mut self) -> Option<Self> {
        match &mut self.levels[..] {
            [Level::Text(text)]
                if text.comment && !text.start.is_empty() || text.holds != Holds::Nothing =>
            {
                text.start = Cow::Borrowed(b"");
                (text.holds, text.quotes) = (Holds::Nothing, b"");
                Some(self)
            }
            _ => None,
        }
    }
    /// For strings of SQL, whose dialect says what a backslash is.
    pub(crate) fn set_within(&mut self, within: Within) {
        if let Some(Level::Text(text)) = self.levels.first_mut() {
            if text.within == Within::Twice && *text.end != *b"`" {
                text.within = within;
            }
        }
    }
    /// What ends it, if only that counts, so that the places where none comes are known.
    fn simple(&self) -> Option<Vec<u8>> {
        match &self.levels[..] {
            [Level::Text(text)]
                if text.start.is_empty()
                    && text.holds == Holds::Nothing
                    && text.times == 1
                    && !text.short =>
            {
                Some([&[text.within as u8], &text.end[..]].concat())
            }
            _ => None,
        }
    }

    /// Read a whole line.
    pub(crate) fn line(&mut self, line: &[u8]) -> Look {
        if let Some(here) = self.here.first() {
            if here.end(line).is_some() {
                self.here.remove(0);
            }
            return Look::GoesOn;
        }
        if let Some(Level::Code(code)) = self.levels.last_mut() {
            code.first = true;
        }
        self.read(line, 0)
    }
    /// Read a line from some place on.
    fn read(&mut self, line: &[u8], from: usize) -> Look {
        let (mut at, mut parts) = (from, 0);
        while at < line.len() {
            parts += 1;
            if parts % PARTS == 0 && interrupted() {
                return Look::Broken;
            }
            at = match self.levels.last_mut() {
                None => return Look::Ends(at),
                Some(Level::Text(_)) => self.read_text(line, at),
                Some(Level::Code(_)) => self.read_code(line, at),
                Some(Level::Format) => match line[at] {
                    b'{' => {
                        self.opens(b'}', false);
                        at + 1
                    }
                    b'}' => {
                        self.levels.pop();
                        at
                    }
                    _ => at + 1,
                },
            };
        }
        match self.levels.last() {
            None => Look::Ends(line.len()),
            Some(Level::Text(text)) if text.short => match self.tongue.goes_on(line) {
                true => Look::GoesOn,
                false => Look::Broken,
            },
            _ => Look::GoesOn,
        }
    }

    fn opens(&mut self, close: u8, sum: bool) {
        let formats = matches!(self.tongue, Tongue::Python | Tongue::Sharp);
        self.levels.push(Level::Code(Code {
            close,
            depth: 0,
            others: 0,
            cases: 0,
            first: true,
            value: false,
            sum,
            formats,
        }));
    }

    fn read_text(&mut self, line: &[u8], at: usize) -> usize {
        let Some(Level::Text(text)) = self.levels.last_mut() else {
            return at;
        };
        let rest = &line[at..];
        if rest.starts_with(&text.end) {
            let long = text.end.len();
            if matches!(text.within, Within::Twice | Within::Both)
                && rest[long..].starts_with(&text.end)
            {
                return at + 2 * long;
            }
            let last = text.end[long - 1];
            let more = rest[long..].iter().take(text.more);
            let mut end = at + long + more.take_while(|b| **b == last).count();
            if text.depth > 1 {
                text.depth -= 1;
                return end;
            }
            if text.times > 1 {
                text.times -= 1;
                return end;
            }
            if text.flags {
                end += name(&line[end..]);
            }
            let comment = text.comment;
            self.levels.pop();
            if let Some(Level::Code(code)) = self.levels.last_mut() {
                code.value |= !comment;
            }
            return end;
        }
        if !text.start.is_empty() && rest.starts_with(&text.start) {
            text.depth += 1;
            return at + text.start.len();
        }
        if text.quotes.contains(&rest[0]) {
            let kept = match rest[0] {
                b'"' => Kept::new(&b"\""[..], Within::Slash).holds(Holds::Shell),
                _ => Kept::new(&b"'"[..], Within::Never),
            };
            self.levels.push(Level::Text(kept));
            return at + 1;
        }
        if text.holds == Holds::Shell && rest.starts_with(b"${") {
            let kept = Kept::parameter(rest, text.quotes != b"\"'");
            self.levels.push(Level::Text(kept));
            return at + 2;
        }
        if text.within == Within::Dollar && matches!(rest, [b'$', b'$' | b'/', ..]) {
            return at + 2;
        }
        match text.holds.starts(rest) {
            Starts::Nothing => {}
            Starts::Skip(many) => return (at + many).min(line.len()),
            Starts::Code(many, close) => {
                let sum = rest.starts_with(b"$((");
                self.opens(close, sum);
                return at + many;
            }
        }
        let skips = match text.within {
            Within::Slash | Within::Both => rest[0] == b'\\',
            _ => false,
        };
        (at + 1 + usize::from(skips)).min(line.len())
    }

    fn read_code(&mut self, line: &[u8], at: usize) -> usize {
        let tongue = self.tongue;
        let Some(Level::Code(code)) = self.levels.last_mut() else {
            return at;
        };
        let rest = &line[at..];
        let b = rest[0];
        if b == code.close && code.depth == 0 && code.cases == 0 {
            self.levels.pop();
            return at + 1;
        }
        if b" \t".contains(&b) {
            return at + 1;
        }
        let apart = at == 0 || b" \t;()|&<>`".contains(&line[at - 1]);
        if tongue.remark(line, at, apart) {
            return line.len();
        }
        if let Some((length, kept)) = tongue.start(line, at) {
            self.levels.push(Level::Text(kept));
            return at + length;
        }
        if let Some(length) = tongue.character(rest) {
            code.value = true;
            return at + length;
        }
        if b == b'\\' {
            return (at + 2).min(line.len());
        }
        if b == b'/' && !code.value && tongue == Tongue::Groovy {
            self.levels.push(Level::Text(Kept::slashes()));
            return at + 1;
        }
        if b == b'/' && !code.value && tongue.has_patterns() {
            let near = &rest[1..rest.len().min(LITTLE)];
            if let Some(end) = pattern_end(near, true) {
                code.value = true;
                return at + 1 + end;
            }
        }
        if tongue == Tongue::Shell && (rest.starts_with(b"$(") || rest.starts_with(b"((")) {
            let long = if b == b'$' { 2 } else { 1 };
            let sum = rest[long - 1..].starts_with(b"((");
            self.opens(b')', sum);
            return at + long;
        }
        if tongue == Tongue::Shell && !code.sum && rest.starts_with(b"<<") {
            if rest.starts_with(b"<<<") {
                return at + 3;
            }
            if let Some((here, length)) = Here::of_shell(&rest[2..]) {
                self.here.push(here);
                return at + 2 + length;
            }
        }
        let length = name(rest);
        let first = std::mem::replace(&mut code.first, b";|&({!".contains(&b));
        if length > 0 {
            match &rest[..length] {
                b"case" if first => code.cases += 1,
                b"esac" if first => code.cases = code.cases.saturating_sub(1),
                b"then" | b"do" | b"else" | b"if" | b"while" | b"until" | b"elif" => {
                    code.first = first;
                }
                _ => {}
            }
            code.value = !tongue.calls(&rest[..length]) || at > 0 && line[at - 1] == b'.';
            return at + length;
        }
        let same = matches!((b, code.close), (b'(', b')') | (b'{', b'}'));
        match b {
            b'(' | b')' if code.cases > 0 => code.first = true,
            _ if same => code.depth += 1,
            _ if b == code.close => code.depth = code.depth.saturating_sub(1),
            b'(' | b'[' | b'{' => code.others += 1,
            b')' | b']' | b'}' => code.others = code.others.saturating_sub(1),
            b':' if code.formats && code.depth + code.others == 0 => {
                self.levels.push(Level::Format);
                return at + 1;
            }
            _ => {}
        }
        code.value = b")]}".contains(&b);
        at + 1
    }
}

impl Tongue {
    /// Whether a slash that divides nothing starts a pattern.
    pub(crate) fn has_patterns(self) -> bool {
        matches!(
            self,
            Self::Script | Self::Awk | Self::Groovy | Self::Swift | Self::Perl
        )
    }
    /// Whether a word is no value, so that a slash after it starts a pattern. ECMA-262,
    /// InputElementRegExp; Perl's manual, perlfunc.
    pub(crate) fn calls(self, name: &[u8]) -> bool {
        let words = match self {
            Self::Perl => {
                "case return print split grep map join if unless and or xor not push unshift when while until \
                 x lt gt le ge eq ne cmp"
            }
            Self::Script => {
                "case return typeof instanceof in of new delete void throw else do await yield"
            }
            Self::Awk => "case return print",
            _ => "case return in else throw assert try await",
        };
        let mut words = words.split_ascii_whitespace();
        words.any(|word| word.as_bytes() == name)
    }
    /// Whether a string that ends with its line goes on after one that ends with a backslash,
    /// or in Lua with \z.
    fn goes_on(self, line: &[u8]) -> bool {
        let can = matches!(
            self,
            Self::Awk
                | Self::C
                | Self::Cpp
                | Self::Css
                | Self::Groovy
                | Self::Lua
                | Self::Python
                | Self::Sass
                | Self::Script
        );
        can && continues(line) || self == Self::Lua && line.ends_with(b"\\z")
    }
    /// Whether a comment is here that takes the rest of the line. `apart` says that a word could
    /// start here.
    pub(crate) fn remark(self, line: &[u8], at: usize, apart: bool) -> bool {
        let rest = &line[at..];
        match self {
            Self::Css => false,
            Self::Shell | Self::Nginx => rest[0] == b'#' && apart,
            Self::Perl => rest[0] == b'#' && (at == 0 || line[at - 1] != b'$'),
            Self::Php => rest.starts_with(b"//") || rest[0] == b'#' && !rest.starts_with(b"#["),
            Self::Awk | Self::Python | Self::Toml => rest[0] == b'#',
            Self::Terraform => rest[0] == b'#' || rest.starts_with(b"//"),
            // A comment in brackets is one of the texts.
            Self::Cmake => rest[0] == b'#' && brackets(rest, 1).is_none(),
            Self::Lua => rest.starts_with(b"--") && brackets(rest, 2).is_none(),
            Self::Sql => rest.starts_with(b"--"),
            Self::Lisp => rest[0] == b';',
            _ => rest.starts_with(b"//"),
        }
    }
    /// How long a character in quotation marks is, where a mark alone can be something else.
    pub(crate) fn character(self, rest: &[u8]) -> Option<usize> {
        let has = matches!(
            self,
            Self::C
                | Self::Cpp
                | Self::Go
                | Self::Java
                | Self::Kotlin
                | Self::Rust
                | Self::Scala
                | Self::Sharp
                | Self::Zig
        );
        match rest {
            // A line of a string of Zig.
            [b'\\', b'\\', ..] if self == Self::Zig => Some(rest.len()),
            _ if !has => None,
            [b'\'', b'\\', ..] => string_end(&rest[1..rest.len().min(16)], b"'").map(|end| end + 1),
            [b'\'', b, ..] if *b != b'\'' => {
                let long = match b {
                    0xf0.. => 4,
                    0xe0.. => 3,
                    0xc0.. => 2,
                    _ => 1,
                };
                (rest.get(1 + long) == Some(&b'\'')).then_some(long + 2)
            }
            _ => None,
        }
    }

    /// The text that starts at a place in a line, and how long its mark is there.
    fn start(self, line: &[u8], at: usize) -> Option<(usize, Kept)> {
        use Within::{Never, Slash, Twice};
        let rest = &line[at..];
        // Most places have none.
        if rest[0].is_ascii_alphanumeric() && !b"rbcuqQRUL".contains(&rest[0])
            || b" \t,;".contains(&rest[0])
        {
            return None;
        }
        let quote: Option<&'static [u8]> = match rest[0] {
            b'"' => Some(b"\""),
            b'\'' => Some(b"'"),
            b'`' => Some(b"`"),
            _ => None,
        };
        let long: Option<&'static [u8]> = match rest {
            [b'"', b'"', b'"', ..] => Some(b"\"\"\""),
            [b'\'', b'\'', b'\'', ..] => Some(b"'''"),
            _ => None,
        };
        let signs = |from: usize, sign: u8| {
            let rest = rest.get(from..).unwrap_or_default();
            from + rest.iter().take_while(|b| **b == sign).count()
        };
        // One of some marks, each with how the text goes on.
        let one = |marks: &[u8], within| {
            let mark = quote.filter(|mark| marks.contains(&mark[0]))?;
            Some((1, Kept::new(mark, within)))
        };
        let short = |marks: &[u8]| one(marks, Slash).map(|(long, kept)| (long, kept.short()));
        let triple = |within| long.map(|mark| (3, Kept::new(mark, within)));
        let slashes = |nests| {
            let starts = rest.starts_with(b"/*");
            starts.then(|| (2, Kept::comment("/*", "*/", nests)))
        };
        let holding = |found: Option<(usize, Kept)>, holds| {
            found.map(|(length, kept)| (length, kept.holds(holds)))
        };
        match self {
            Self::Script => slashes(false)
                .or_else(|| holding(one(b"`", Slash), Holds::Dollars(1)))
                .or_else(|| short(b"\"'")),
            Self::Go => slashes(false)
                .or_else(|| one(b"`", Never))
                .or_else(|| short(b"\"")),
            Self::Json | Self::C => slashes(false).or_else(|| {
                short(match self {
                    Self::C => b"\"",
                    _ => b"\"'",
                })
            }),
            Self::Css | Self::Sass => {
                let holds = match self {
                    Self::Sass => Holds::Sass,
                    _ => Holds::Nothing,
                };
                let found = slashes(false).or_else(|| holding(short(b"\"'"), holds));
                // CSS Syntax Module Level 3, url-token.
                found.or_else(|| {
                    let named = rest.len() > 3 && rest[..4].eq_ignore_ascii_case(b"url(");
                    if !named || !prefix(line, at).is_empty() {
                        return None;
                    }
                    let first = rest[4..].trim_ascii_start().first();
                    let bare = !matches!(first, Some(b'"' | b'\'') | None);
                    bare.then(|| (4, Kept::new(&b")"[..], Slash).holds(holds).short()))
                })
            }
            Self::Kotlin | Self::Scala => {
                let dollars = line[..at].iter().rev().take_while(|b| **b == b'$').count();
                let holds = match self {
                    Self::Kotlin => Holds::Dollars(dollars.max(1)),
                    _ if prefix(line, at).is_empty() => Holds::Nothing,
                    _ => Holds::Scala,
                };
                // More marks at the end of a raw string are its own.
                let raw = triple(Never).filter(|_| rest[0] == b'"');
                let raw = raw.map(|(length, kept)| {
                    let more = usize::MAX;
                    (length, Kept { more, ..kept })
                });
                let names = || one(b"`", Never).map(|(length, kept)| (length, kept.short()));
                slashes(true)
                    .or_else(|| holding(raw.or_else(|| short(b"\"")), holds))
                    .or_else(names)
            }
            Self::Swift => {
                let signs = match rest[0] {
                    b'#' if at == 0 || line[at - 1] != b'#' => signs(0, b'#'),
                    b'"' | b'/' => 0,
                    _ => return None,
                };
                let after = &rest[signs..];
                let (mark, long): (&[u8], _) = match after {
                    [b'"', b'"', b'"', after @ ..] if is_blank(after) => (b"\"\"\"", true),
                    [b'"', ..] => (b"\"", false),
                    [b'/', ..] if signs > 0 => (b"/", true),
                    _ => return slashes(true),
                };
                let end = match signs {
                    0 if long => Cow::Borrowed(&b"\"\"\""[..]),
                    0 => Cow::Borrowed(&b"\""[..]),
                    _ => [mark, &rest[..signs]].concat().into(),
                };
                let within = if signs == 0 || mark == b"/" {
                    Slash
                } else {
                    Never
                };
                let kept = Kept::new(end, within);
                let kept = match mark {
                    b"/" => kept,
                    _ => kept.holds(Holds::Slash(signs)),
                };
                Some((signs + mark.len(), if long { kept } else { kept.short() }))
            }
            Self::Dart => {
                let raw = matches!(prefix(line, at), b"r");
                let within = if raw { Never } else { Slash };
                let holds = if raw {
                    Holds::Nothing
                } else {
                    Holds::Dollars(1)
                };
                let quotes = triple(within)
                    .or_else(|| one(b"\"'", within).map(|(long, kept)| (long, kept.short())));
                slashes(true).or_else(|| holding(quotes, holds))
            }
            Self::Groovy => {
                let holds = match rest[0] {
                    b'\'' => Holds::Nothing,
                    _ => Holds::Dollars(1),
                };
                let dollar = || {
                    let starts = rest.starts_with(b"$/") && prefix(line, at).is_empty();
                    starts.then(|| (2, Kept::new(&b"/$"[..], Within::Dollar)))
                };
                let quotes = triple(Slash).or_else(|| short(b"\"'")).or_else(dollar);
                slashes(false).or_else(|| holding(quotes, holds))
            }
            Self::Rust => {
                let from = match rest {
                    [b'r', ..] => 1,
                    [b'b' | b'c', b'r', ..] => 2,
                    _ => return slashes(true).or_else(|| one(b"\"", Slash)),
                };
                let to = signs(from, b'#');
                if rest.get(to) != Some(&b'"') || !prefix(line, at).is_empty() {
                    return None;
                }
                let end = [b"\"", &rest[from..to]].concat();
                Some((to + 1, Kept::new(end, Never)))
            }
            Self::Zig => short(b"\""),
            Self::Php => slashes(false).or_else(|| {
                let holds = match rest[0] {
                    b'\'' => Holds::Nothing,
                    _ => Holds::Php,
                };
                holding(one(b"\"'`", Slash), holds)
            }),
            Self::Perl => {
                let before = at.checked_sub(1).map(|at| line[at]);
                // A variable can have such a name, and an old name of a package has a mark in it.
                let named = rest[0] == b'\''
                    && before.is_some_and(|b| letter(&b))
                    && rest
                        .get(1)
                        .is_some_and(|b| letter(b) && !b.is_ascii_digit());
                one(b"\"'`", Slash).filter(|_| before != Some(b'$') && !named)
            }
            Self::Shell => {
                let dollars = line[..at].iter().rev().take_while(|b| **b == b'$').count();
                match rest {
                    [b'$', b'{', ..] => Some((2, Kept::parameter(rest, false))),
                    [b'"', ..] => holding(one(b"\"", Slash), Holds::Shell),
                    _ => one(b"'", if dollars % 2 == 1 { Slash } else { Never }),
                }
            }
            Self::Lua => {
                let from = if rest.starts_with(b"--") { 2 } else { 0 };
                let Some(length) = brackets(rest, from) else {
                    return short(b"\"'").filter(|_| from == 0);
                };
                let end = [b"]", &rest[from + 1..length - 1], b"]"].concat();
                let comment = from > 0;
                let kept = Kept::new(end, Never);
                Some((length, Kept { comment, ..kept }))
            }
            Self::Python => {
                let before = prefix(line, at);
                let known = before.len() < 3 && before.iter().all(|b| b"rbfutRBFUT".contains(b));
                let formats = known && before.iter().any(|b| b"ftFT".contains(b));
                let holds = match formats {
                    true => Holds::Braces(1),
                    false => Holds::Nothing,
                };
                holding(triple(Slash).or_else(|| short(b"\"'")), holds)
            }
            Self::Awk => short(b"\""),
            Self::Nginx => {
                // A parameter can start with a mark. In one it is a character.
                let before = at.checked_sub(1).map(|at| line[at]);
                let starts = before.is_none_or(|b| b" \t;{}(".contains(&b));
                one(b"\"'", Slash).filter(|_| starts)
            }
            Self::Terraform => slashes(false).or_else(|| holding(short(b"\""), Holds::Terraform)),
            Self::Cmake => {
                // An argument can start with a bracket. In one it is a character.
                let from = usize::from(rest[0] == b'#');
                let before = at.checked_sub(1).map(|at| line[at]);
                let starts = from > 0 || before.is_none_or(|b| b" \t(".contains(&b));
                let Some(length) = brackets(rest, from).filter(|_| starts) else {
                    return one(b"\"", Slash);
                };
                let end = [b"]", &rest[from + 1..length - 1], b"]"].concat();
                let comment = from > 0;
                let kept = Kept::new(end, Never);
                Some((length, Kept { comment, ..kept }))
            }
            Self::Sql => {
                let before = prefix(line, at);
                if let (b'q' | b'Q', Some(b'\''), Some(&mark)) = (rest[0], rest.get(1), rest.get(2))
                {
                    // Oracle's q'[...]'.
                    let end = match mark {
                        b'[' => b']',
                        b'(' => b')',
                        b'{' => b'}',
                        b'<' => b'>',
                        _ => mark,
                    };
                    let alone = matches!(before, b"" | b"n" | b"N");
                    let plain = mark != b'\'' && !b" \t".contains(&mark);
                    return (alone && plain).then(|| (3, Kept::new(vec![end, b'\''], Never)));
                }
                if rest[0] == b'$' {
                    // PostgreSQL's $$ and $NAME$, which cannot be a part of a name.
                    let to = 1 + name(&rest[1..]);
                    let digit = rest.get(1).is_some_and(u8::is_ascii_digit);
                    let mark = rest.get(..=to).filter(|mark| mark[to] == b'$')?;
                    let alone = before.is_empty() && !digit;
                    return alone.then(|| (mark.len(), Kept::new(mark.to_vec(), Never)));
                }
                let escaped = rest[0] == b'\'' && matches!(before, b"e" | b"E");
                let within = if escaped { Within::Both } else { Twice };
                slashes(true).or_else(|| one(b"\"'`", within))
            }
            Self::Toml => {
                let within = if rest[0] == b'"' { Slash } else { Never };
                // Up to two more marks at the end are its own.
                let long = triple(within).map(|(long, kept)| (long, Kept { more: 2, ..kept }));
                long.or_else(|| one(b"\"'", within).map(|(long, kept)| (long, kept.short())))
            }
            Self::Cpp => {
                let Some(name) = rest.strip_prefix(b"R\"") else {
                    return slashes(false).or_else(|| short(b"\""));
                };
                if !matches!(prefix(line, at), b"" | b"u8" | b"u" | b"U" | b"L") {
                    return None;
                }
                // C++ has names of up to 16 characters.
                let length = name.iter().take(17).position(|b| *b == b'(')?;
                let end = [b")", &name[..length], b"\""].concat();
                Some((length + 3, Kept::new(end, Never)))
            }
            Self::Java => {
                // Nothing else can be in the line that starts one.
                let long = triple(Slash).filter(|_| rest[0] == b'"' && is_blank(&rest[3..]));
                slashes(false).or(long).or_else(|| short(b"\""))
            }
            Self::Sharp => {
                let run = signs(0, b'"');
                if run == 0 {
                    return slashes(false);
                }
                let marks = line[..at].iter().rev().take_while(|b| b"$@".contains(b));
                let marks = &line[at - marks.count()..at];
                let dollars = marks.iter().filter(|b| **b == b'$').count();
                let holds = match dollars {
                    0 => Holds::Nothing,
                    _ => Holds::Braces(dollars),
                };
                if marks.contains(&b'@') {
                    return holding(one(b"\"", Twice), holds);
                }
                if run < 3 {
                    return holding(short(b"\""), holds);
                }
                // As many marks as start it end it.
                let kept = Kept::new(rest[..run].to_vec(), Never).holds(holds);
                let long = is_blank(&rest[run..]);
                Some((run, if long { kept } else { kept.short() }))
            }
            Self::Lisp => match rest {
                [b'#', b'|', ..] => Some((2, Kept::comment("#|", "|#", true))),
                _ => one(b"\"", Slash),
            },
        }
    }
    /// The same, for code that is in no other text.
    pub(crate) fn open(self, line: &[u8], at: usize) -> Option<(usize, Open)> {
        let (length, kept) = self.start(line, at)?;
        Some((length, Open::new(self, kept)))
    }
}

/// How long the brackets with = between them are that start a text of Lua or CMake, after a mark.
fn brackets(rest: &[u8], from: usize) -> Option<usize> {
    let signs = rest.strip_prefix(&rest[..from])?.strip_prefix(b"[")?;
    let count = signs.iter().take_while(|b| **b == b'=').count();
    (signs.get(count) == Some(&b'[')).then_some(from + count + 2)
}

/// A text up to a line with a word.
#[derive(Clone)]
pub(crate) struct Here {
    pub end: Vec<u8>,
    /// The blanks that can be in front of that word.
    pub blanks: &'static [u8],
    /// Code can come after it.
    pub goes_on: bool,
    /// The end of the file ends it too.
    pub last: bool,
}

impl Here {
    pub(crate) fn new(end: &[u8], blanks: &'static [u8]) -> Self {
        Self {
            end: end.to_vec(),
            blanks,
            goes_on: false,
            last: false,
        }
    }
    /// Where the text ends in a line.
    pub(crate) fn end(&self, line: &[u8]) -> Option<usize> {
        let blanks = line.iter().take_while(|b| self.blanks.contains(b)).count();
        let rest = line[blanks..].strip_prefix(&self.end[..])?;
        let ends = rest.is_empty() || self.goes_on && !letter(&rest[0]);
        ends.then_some(line.len() - rest.len())
    }
    /// The word that ends a text of the shell, whose quotation marks do not count, and the length
    /// of what names it. POSIX.1-2024, Shell Command Language, 2.7.4.
    pub(crate) fn of_shell(rest: &[u8]) -> Option<(Self, usize)> {
        let blanks: &[u8] = if rest.starts_with(b"-") { b"\t" } else { b"" };
        let mut at = blanks.len();
        at += rest[at..].iter().take_while(|b| b" \t".contains(b)).count();
        let (start, mut end) = (at, Vec::new());
        while let Some(&b) = rest.get(at).filter(|b| !b" \t;&|<>()`".contains(b)) {
            at += 1;
            match b {
                b'\'' | b'"' => {
                    let length = rest[at..].iter().position(|&other| other == b)?;
                    end.extend_from_slice(&rest[at..at + length]);
                    at += length + 1;
                }
                b'\\' => {
                    end.extend(rest.get(at));
                    at += 1;
                }
                _ => end.push(b),
            }
        }
        let at = at.min(rest.len());
        (at > start).then(|| {
            (
                Self::new(&end, if blanks.is_empty() { b"" } else { b"\t" }),
                at,
            )
        })
    }
}

/// The lines of a file, for a look at those that come.
pub(crate) struct Ahead<'a> {
    vi: &'a Visual,
    /// The line that is being typed.
    typed: Option<usize>,
    /// The places from which on something has no end, up to a line.
    none: RefCell<HashMap<(Vec<u8>, usize), (usize, usize)>>,
    /// How many bytes can still be read for nothing.
    patience: Cell<usize>,
    /// How the two kinds of strings of SQL fit the file, if that is known.
    dialect: Cell<Option<Ordering>>,
}

impl<'a> Ahead<'a> {
    pub(crate) fn new(vi: &'a Visual, typed: Option<usize>) -> Self {
        Self {
            vi,
            typed,
            none: RefCell::default(),
            patience: Cell::new(PATIENCE),
            dialect: Cell::new(None),
        }
    }
    /// Less if the file as a whole is rather one of SQL where a backslash takes a mark.
    fn dialect(&self) -> Ordering {
        self.dialect.get().unwrap_or_else(|| {
            let faults = |within| self.below(1).faults(self.vi.line(1), 0, within, true).0;
            let fits = faults(Within::Both).cmp(&faults(Within::Twice));
            self.dialect.set(Some(fits));
            fits
        })
    }
    /// What comes after a line.
    pub(crate) fn below(&self, row: usize) -> Below<'_> {
        Below {
            ahead: self,
            row,
            until: None,
        }
    }
}

/// The lines below the one that is read.
#[derive(Clone, Copy)]
pub(crate) struct Below<'a> {
    ahead: &'a Ahead<'a>,
    row: usize,
    /// Where the code ends that is read, in which line and before which byte.
    until: Option<(usize, usize)>,
}

impl<'a> Below<'a> {
    /// The same for code that ends at a place.
    pub(crate) fn until(self, until: Option<(usize, usize)>) -> Self {
        Self { until, ..self }
    }
    fn line(&self, far: usize) -> Option<&'a [u8]> {
        let row = self.row + far;
        let line = (row <= self.ahead.vi.end()).then(|| self.ahead.vi.line(row))?;
        match self.until {
            Some((last, _)) if row > last => None,
            Some((last, at)) if row == last => line.get(..at),
            _ => Some(line),
        }
    }
    /// Read so many bytes for nothing. Returns how many can be read for the next thing.
    fn spend(&self, bytes: usize) {
        let patience = &self.ahead.patience;
        patience.set(patience.get().saturating_sub(bytes));
    }
    /// The most bytes that a look should read.
    fn most(&self) -> usize {
        match self.ahead.patience.get() {
            0 => LITTLE,
            _ => usize::MAX,
        }
    }
    /// How many lines below something ends that is open after `place` in this line or below it,
    /// or 0 for a text that is being typed. `simple` names what ends it, if only that counts.
    fn find(
        &self,
        place: (usize, usize),
        simple: Option<Vec<u8>>,
        mut read: impl FnMut(&[u8]) -> Look,
    ) -> Option<usize> {
        let (from, at) = place;
        let place = (self.row + from, at);
        let typed = self
            .ahead
            .typed
            .filter(|row| row.saturating_sub(self.row) <= TYPED);
        let typed = typed.map(|_| 0);
        let key = simple.map(|end| (end, self.until.map_or(usize::MAX, |(row, _)| row)));
        let none = |key| self.ahead.none.borrow().get(key).copied();
        if key
            .as_ref()
            .and_then(none)
            .is_some_and(|none| none <= place)
        {
            return typed;
        }
        let (most, mut cost) = (self.most(), 0);
        for far in from + 1.. {
            if far % PARTS == 0 && interrupted() {
                return None;
            }
            let Some(line) = self.line(far) else { break };
            match read(line) {
                Look::Ends(_) => return Some(far),
                Look::GoesOn => cost += line.len() + 1,
                Look::Broken => {
                    self.spend(cost + line.len());
                    return None;
                }
            }
            if cost > most {
                return None;
            }
        }
        self.spend(cost);
        if let Some(key) = key {
            self.ahead.none.borrow_mut().insert(key, place);
        }
        typed
    }

    /// Go over a text that is open after some place in a line: where it ends there, or what is
    /// open after the line. Returns None if it has no end, so that it is none.
    pub(crate) fn follow(
        &self,
        line: &[u8],
        from: usize,
        open: Open,
    ) -> Option<(usize, Option<Open>)> {
        let flat = open.clone().flat();
        let found = self.follow_one(line, from, open);
        found.or_else(|| self.follow_one(line, from, flat?))
    }
    fn follow_one(
        &self,
        line: &[u8],
        from: usize,
        mut open: Open,
    ) -> Option<(usize, Option<Open>)> {
        let simple = open.simple();
        if self.ahead.typed.is_none() {
            let key = simple.clone();
            let key = key.map(|end| (end, self.until.map_or(usize::MAX, |(row, _)| row)));
            let none = key.and_then(|key| self.ahead.none.borrow().get(&key).copied());
            if none.is_some_and(|none| none <= (self.row, from)) {
                return None;
            }
        }
        let near = line.len().min(from.saturating_add(self.most()));
        match open.read(&line[..near], from) {
            Look::Ends(at) => return Some((at, None)),
            Look::GoesOn if near == line.len() => {}
            _ => {
                self.spend(near - from);
                return None;
            }
        }
        let mut after = open.clone();
        let found = self.find((0, from), simple, |line| after.line(line));
        if found.is_none() {
            self.spend(near - from);
        }
        found.map(|_| (line.len(), Some(open)))
    }
    /// How many lines below a text ends that starts after so many lines.
    pub(crate) fn here(&self, here: &Here, after: usize) -> Option<usize> {
        let marks = [b'<', here.blanks.len() as u8, u8::from(here.goes_on)];
        let key = [&marks, &here.end[..]].concat();
        let ends = |line: &[u8]| here.end(line).map_or(Look::GoesOn, Look::Ends);
        // A column after all others, as the line itself has no end of it.
        let found = self.find((after, usize::MAX), Some(key), ends);
        found.or(here.last.then_some(0))
    }
    /// Whether a word is alone on a line below.
    pub(crate) fn has(&self, word: &[u8]) -> bool {
        self.here(&Here::new(word, b""), 0).is_some()
    }
    /// The line and the place in it where some text is below, in any letters.
    pub(crate) fn place_of(&self, wanted: &[u8]) -> Option<(usize, usize)> {
        let mut at = 0;
        let found = self.find((0, 0), Some([b"=", wanted].concat()), |line| {
            match find(line, wanted) {
                Some(found) => {
                    at = found;
                    Look::Ends(found)
                }
                None => Look::GoesOn,
            }
        });
        found.map(|far| match far {
            // It is being typed.
            0 => (usize::MAX, 0),
            _ => (self.row + far, at),
        })
    }
    /// Whether a value of YAML ends that goes on in the next line.
    pub(crate) fn ends_flow(&self, mut flow: Flow) -> bool {
        let ends = |line: &[u8]| {
            flow.read(line.trim_ascii());
            match flow.is_open() {
                true => Look::GoesOn,
                false => Look::Ends(0),
            }
        };
        self.find((0, 0), None, ends).is_some()
    }
    /// Where a pattern ends whose rest this is.
    pub(crate) fn pattern(&self, rest: &[u8], sets: bool) -> Option<usize> {
        let near = &rest[..rest.len().min(self.most())];
        let found = pattern_end(near, sets);
        if found.is_none() {
            self.spend(near.len());
        }
        found
    }
    /// Which strings a statement of SQL has: with a backslash as a character, or before a mark
    /// that it takes. In the wrong dialect, a string ends right before a letter, or not at all.
    /// Returns also after how many lines and bytes the statement ends. `from` is where a string
    /// starts.
    pub(crate) fn dialect(&self, line: &[u8], from: usize) -> (Within, (usize, usize)) {
        let plain = self.faults(line, from, Within::Twice, false);
        let escaped = self.faults(line, from, Within::Both, false);
        // If both can be, the whole file says it, and then the sooner end.
        let fits = escaped
            .0
            .cmp(&plain.0)
            .then_with(|| match escaped.1 == plain.1 {
                true => Ordering::Equal,
                false => self.ahead.dialect().then(escaped.1.cmp(&plain.1)),
            });
        match fits {
            Ordering::Less => (Within::Both, escaped.1),
            _ => (Within::Twice, plain.1),
        }
    }
    /// What cannot be up to the end of a statement, or of the file, and where that is.
    fn faults(
        &self,
        line: &[u8],
        from: usize,
        within: Within,
        whole: bool,
    ) -> (usize, (usize, usize)) {
        let mut line = line;
        let (mut at, mut far, mut faults, mut parts) = (from, 0, 0, 0);
        let mut open: Option<Open> = None;
        // The brackets that a statement opens, it closes. Before `from` some can be open.
        let mut brackets = 0_usize;
        loop {
            while at < line.len() {
                parts += 1;
                if parts % PARTS == 0 && interrupted() || parts > 20 * LONGEST {
                    return (faults, (far, at));
                }
                if let Some(mut text) = open.take() {
                    let Look::Ends(end) = text.read(line, at) else {
                        open = Some(text);
                        break;
                    };
                    at = end;
                    let next = line.get(at);
                    let wrong = next.is_some_and(|b| letter(b) || *b == b'\\');
                    faults += usize::from(!text.is_comment() && wrong);
                    continue;
                }
                let rest = &line[at..];
                match rest[0] {
                    b';' if !whole => return (faults + brackets.min(1), (far, at)),
                    b'(' | b'[' | b'{' => brackets += 1,
                    b')' | b']' | b'}' => brackets = brackets.saturating_sub(1),
                    b'\\' => faults += 1,
                    b'*' if rest.get(1) == Some(&b'/') => faults += 1,
                    _ => {}
                }
                if Tongue::Sql.remark(line, at, true) {
                    break;
                }
                at += match Tongue::Sql.open(line, at) {
                    Some((length, mut text)) => {
                        text.set_within(within);
                        open = Some(text);
                        length
                    }
                    None => name(rest).max(1),
                };
            }
            far += 1;
            let Some(next) = self.line(far).filter(|_| parts < 20 * LONGEST) else {
                return (faults + usize::from(open.is_some()), (far, 0));
            };
            (line, at, parts) = (next, 0, parts + 1);
        }
    }
}

/// What the lines in front of a line leave open in a language whose indents come from the rules of
/// C or of Lisp.
pub(crate) struct Texts {
    tongue: Tongue,
    open: Option<Open>,
    /// The blanks in front of the line where that starts.
    blanks: Vec<u8>,
}

impl Texts {
    pub(crate) fn new(kind: &[u8]) -> Self {
        let tongue = match kind {
            b"cpp" | b"cuda" | b"arduino" => Tongue::Cpp,
            b"java" => Tongue::Java,
            b"cs" => Tongue::Sharp,
            b"toml" => Tongue::Toml,
            b"lisp" => Tongue::Lisp,
            _ => Tongue::C,
        };
        Self {
            tongue,
            open: None,
            blanks: Vec::new(),
        }
    }
    /// Whether the next line is a part of a text. The rules of C have their own for comments, and
    /// a line after a backslash moves there, as in Vim.
    pub(crate) fn in_text(&self) -> bool {
        let moves = |open: &Open| matches!(&open.levels[..], [Level::Text(text)] if text.short);
        let comments = self.tongue == Tongue::Lisp;
        let text = |open: &Open| (comments || !open.is_comment()) && !moves(open);
        self.open.as_ref().is_some_and(text)
    }
    /// Read the next line. Returns it as code that the rules of C and Lisp can read: a string as
    /// wide as each text, which has no mark in it, blanks for a comment of Lisp, and no comment
    /// that does not end.
    pub(crate) fn read<'a>(&mut self, line: &'a [u8], below: Below) -> Cow<'a, [u8]> {
        let mut at = 0;
        let mut code = Cow::Borrowed(line);
        let text = self.in_text();
        let hide = |code: &mut [u8], from: usize, to: usize, comment| match comment {
            true => code[from..to].fill(b' '),
            false => mask(code, from, to),
        };
        if let Some(mut open) = self.open.take() {
            let comment = open.is_comment();
            let end = match open.line(line) {
                Look::Ends(end) => end,
                Look::GoesOn => {
                    self.open = Some(open);
                    return if text { Cow::Borrowed(b"") } else { code };
                }
                Look::Broken => return code,
            };
            at = end;
            if text {
                // The statement is as deep as its first line.
                let blanks = self.blanks.len().min(end.saturating_sub(1));
                let code = code.to_mut();
                code[..blanks].copy_from_slice(&self.blanks[..blanks]);
                hide(code, blanks, end, comment);
            }
        }
        let mut parts = 0;
        while at < line.len() {
            parts += 1;
            if parts % PARTS == 0 && interrupted() {
                break;
            }
            let rest = &line[at..];
            if self.tongue.remark(line, at, true) {
                break;
            }
            if let Some(length) = self.tongue.character(rest) {
                at += length;
                continue;
            }
            let Some((length, open)) = self.tongue.open(line, at) else {
                at += if rest[0] == b'\\' { 2 } else { 1 };
                continue;
            };
            let comment = open.is_comment();
            let plain = matches!(&open.levels[..], [Level::Text(text)]
                if text.short && text.holds == Holds::Nothing && text.end[..] == *b"\"");
            let Some((end, open)) = below.follow(line, at + length, open) else {
                if comment && self.tongue != Tongue::Lisp {
                    code.to_mut()[at] = b'+';
                }
                at += length;
                continue;
            };
            if self.tongue == Tongue::Lisp || !comment && !plain {
                hide(code.to_mut(), at, end, comment);
            }
            (at, self.open) = (end, open);
            if self.open.is_some() && !text {
                let blanks = line.iter().take_while(|b| b" \t".contains(b)).count();
                self.blanks = line[..blanks].to_vec();
            }
        }
        code
    }
}

/// Make a string of a part of a line that the rules of C can read, and that is as wide. One
/// character alone is a number.
fn mask(code: &mut [u8], from: usize, to: usize) {
    let part = &mut code[from..to];
    for b in part.iter_mut().filter(|b| b"\"\\".contains(b)) {
        *b = b'_';
    }
    match part {
        [one] => *one = b'0',
        [first, .., last] if first.is_ascii() && last.is_ascii() => {
            (*first, *last) = (b'"', b'"');
        }
        _ => part.fill(b'_'),
    }
}
