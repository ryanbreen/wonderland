use crate::{Config, Mode, Source};
use bu_bytes::{ByteSlice, ByteString, Charset, Unit};
use bu_regex::{Options, Regex};
use std::collections::HashMap;

type Result<T> = std::result::Result<T, String>;
const UNTERMINATED: &str = "unterminated expression";
const BARE_CLASS: &str = "character class syntax is [[:space:]], not [:space:]";
const PRECEDING: &str = "Invalid preceding regular expression";

/// Name the command whose field has no closing delimiter.
fn unterminated(e: String, name: &str) -> String {
    if e == UNTERMINATED {
        name.into()
    } else {
        e
    }
}
fn regex_error(e: bu_regex::Error, source: &[u8]) -> String {
    use bu_regex::Error::*;
    let open = source.iter().rposition(|&b| b == b'{').unwrap_or(0);
    let body = source.get(open + 1..).unwrap_or_default();
    match e {
        Close => "Unmatched ) or \\)",
        Parenthesis => "Unmatched ( or \\(",
        Escape => "Trailing backslash",
        Reference => "Invalid back reference",
        Repetition => PRECEDING,
        Brace => "Unmatched \\{",
        // Without a closing brace the interval is unfinished, whatever it holds.
        Bounds if !body.contains(&b'}') => "Unmatched \\{",
        Bounds
            if body
                .split(|b| !b.is_ascii_digit())
                .any(|n| n.len() > 5 || (n.len() == 5 && n > b"32767".as_slice())) =>
        {
            "Regular expression too big"
        }
        Bounds => "Invalid content of \\{\\}",
        Bracket => "Unmatched [, [^, [:, [., or [=",
        Class => "Invalid character class name",
        Collation => "Invalid collation character",
        Range => "Invalid range end",
        Limit => "Regular expression too big",
        Pattern | Offset => return e.to_string(),
    }
    .into()
}

pub enum Address {
    Line(usize, usize),
    Last,
    Pattern(Option<usize>),
    Relative(usize),
    Multiple(usize),
}
#[derive(Default)]
pub struct Substitute {
    pub pattern: Option<usize>,
    pub replacement: ByteString,
    pub global: bool,
    pub nth: usize,
    pub print: bool,
    pub evaluate: bool,
    pub after: bool,
    pub write: Option<ByteString>,
}
pub enum Action {
    Simple(char),
    Jump(char, usize),
    Text(char, ByteString),
    Before(ByteString),
    Number(char, Option<usize>),
    Replace(Substitute),
    Map(HashMap<Unit, Unit>),
    /// The same by byte, when every character is one.
    MapBytes(Box<[u8; 256]>),
}
pub struct Instruction {
    pub start: Option<Address>,
    pub end: Option<Address>,
    pub invert: bool,
    pub action: Action,
    /// Where the command ends in the script.
    at: usize,
    pub display: String,
}
#[derive(Default)]
pub struct Program {
    pub code: Vec<Instruction>,
    pub patterns: Vec<Regex>,
    /// How an error found while running names the script.
    pub end: Vec<u8>,
}

struct Parser<'a> {
    src: &'a [u8],
    pos: usize,
    config: &'a Config,
    sources: &'a [Source],
    /// How the source that is read now is taken.
    mode: Mode,
    /// The number of that source, and where it starts.
    source: usize,
    source_start: usize,
    program: Program,
    blocks: Vec<usize>,
    labels: HashMap<ByteString, usize>,
    branches: Vec<(usize, ByteString)>,
    raw_error: Option<Vec<u8>>,
    /// The error names an expression but no character in it.
    unplaced: bool,
}
impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }
    fn take(&mut self) -> Result<u8> {
        let ch = self.peek().ok_or("missing command")?;
        self.pos += 1;
        Ok(ch)
    }
    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn space(&mut self) {
        while self.eat(b' ') || self.eat(b'\t') {}
    }
    fn number(&mut self) -> Result<Option<usize>> {
        let start = self.pos;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if self.pos == start {
            return Ok(None);
        }
        std::str::from_utf8(&self.src[start..self.pos])
            .unwrap()
            .parse()
            .map(Some)
            .map_err(|_| "number too large".into())
    }
    fn word(&mut self) -> ByteString {
        self.space();
        let start = self.pos;
        while !matches!(
            self.peek(),
            None | Some(b' ' | b'\t' | b'\n' | b';' | b'}' | b'#')
        ) {
            self.pos += 1;
        }
        ByteString(self.src[start..self.pos].to_vec())
    }
    fn line(&mut self, text: bool) -> Result<ByteString> {
        self.space();
        if text && self.eat(b'\\') {
            self.eat(b'\n');
        }
        let mut value = ByteString::default();
        while self.peek().is_some() && !self.eat(b'\n') {
            let ch = self.take()?;
            if text && ch == b'\\' {
                if self.peek().is_some() {
                    value.push(self.escape(false, false)?)
                }
            } else {
                value.push(ch)
            }
        }
        Ok(value)
    }
    fn escape(&mut self, regex: bool, replacement: bool) -> Result<u8> {
        let c = self.take()?;
        Ok(match c {
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'a' => b'\x07',
            b'f' => b'\x0c',
            b'v' => b'\x0b',
            b'\n' => b'\n',
            b'c' => self.take()?.to_ascii_uppercase() ^ 64,
            b'x' | b'o' | b'd' => {
                let base = match c {
                    b'x' => 16,
                    b'o' => 8,
                    _ => 10,
                };
                let start = self.pos;
                let mut n = 0;
                for _ in 0..if base == 16 { 2 } else { 3 } {
                    let Some(d) = self.peek().and_then(|x| char::from(x).to_digit(base)) else {
                        break;
                    };
                    self.pos += 1;
                    n = n * base + d;
                }
                // Without a digit it is the letter.
                if self.pos == start {
                    c
                } else {
                    n as u8
                }
            }
            _ if regex || replacement => {
                self.pos -= 1;
                b'\\'
            }
            _ => c,
        })
    }
    // A leading ] is a member. The ] in [:class:], [.x.] or [=x=]
    // closes only the inner item. Delimiters here are ordinary members.
    fn bracket(&mut self, value: &mut ByteString) -> Result<()> {
        value.push(b'[');
        if self.eat(b'^') {
            value.push(b'^');
        }
        if self.eat(b']') {
            value.push(b']');
        }
        while let Some(c) = self.peek() {
            self.pos += 1;
            // POSIX makes a backslash in a bracket expression an ordinary member.
            if c == b'\\'
                && !self.mode.posix
                && matches!(
                    self.peek(),
                    Some(b'n' | b'r' | b't' | b'a' | b'f' | b'v' | b'x' | b'o' | b'd')
                )
            {
                value.push(self.escape(true, false)?);
                continue;
            }
            value.push(c);
            if c == b']' {
                return Ok(());
            }
            if c == b'[' {
                if let Some(kind @ (b':' | b'.' | b'=')) = self.peek() {
                    let start = self.pos + 1;
                    let Some(len) = self.src[start..]
                        .windows(2)
                        .position(|pair| pair == [kind, b']'])
                    else {
                        self.pos = self.src.len();
                        break;
                    };
                    value.extend(&self.src[self.pos..start + len + 2]);
                    self.pos = start + len + 2;
                }
            }
        }
        Err(UNTERMINATED.into())
    }
    fn field(&mut self, delimiter: u8, regex: bool, replacement: bool) -> Result<ByteString> {
        // A UTF-8 lead byte starts a multibyte delimiter even if the
        // following script bytes do not complete it. FF cannot start one.
        if self.config.charset == Charset::Utf8 && matches!(delimiter, 0xc2..=0xf4) {
            return Err("delimiter character is not a single-byte character".into());
        }
        let mut value = ByteString::default();
        while let Some(c) = self.peek() {
            self.pos += 1;
            if c == delimiter {
                return Ok(value);
            }
            if c == b'\n' {
                self.pos -= 1;
                break;
            }
            if c == b'\\' {
                if self.peek().is_none() {
                    break;
                }
                if self.eat(delimiter) {
                    if replacement && delimiter == b'&' {
                        value.push(b'\\')
                    }
                    value.push(delimiter);
                } else {
                    let before = self.pos;
                    let escaped = self.escape(regex, replacement)?;
                    if replacement && self.pos != before && matches!(escaped, b'&' | b'\\') {
                        value.push(b'\\');
                    }
                    value.push(escaped);
                    if self.pos == before {
                        value.push(self.take()?)
                    }
                }
            } else if regex && c == b'[' {
                self.bracket(&mut value)?;
            } else {
                value.push(c);
            }
        }
        Err(UNTERMINATED.into())
    }
    /// Refuse the extended expressions that the shared parser accepts for grep, and in
    /// --posix mode turn each operator that POSIX does not define into its character.
    fn dialect(&self, source: ByteString) -> Result<ByteString> {
        let (ere, posix) = (self.mode.extended, self.mode.posix);
        let mut out = ByteString::default();
        let mut at = 0;
        // An operand is missing at the start, after ( and |, and in GNU mode after ^.
        let mut bare = true;
        let mut depth = 0;
        while let Some(&c) = source.get(at) {
            let next = source.get(at + 1).copied();
            let start = at;
            at += 1;
            let mut opens = false;
            match c {
                b'\\' => {
                    at += usize::from(next.is_some());
                    if posix
                        && next.is_some_and(|n| {
                            b"wWsSbB<>`'".contains(&n) || (!ere && b"+?|".contains(&n))
                        })
                    {
                        out.push(next.unwrap());
                        bare = false;
                        continue;
                    }
                    opens = !ere && (next == Some(b'(') || next == Some(b'|'));
                    if let (true, false, Some(sign @ (b'+' | b'?'))) = (bare, ere, next) {
                        out.push(sign);
                        bare = false;
                        continue;
                    }
                    if bare && !ere && next == Some(b'{') {
                        return Err(PRECEDING.into());
                    }
                }
                b'[' => {
                    at += usize::from(source.get(at) == Some(&b'^'));
                    at += usize::from(source.get(at) == Some(&b']'));
                    while let Some(&m) = source.get(at) {
                        at += 1;
                        if m == b']' {
                            break;
                        }
                        if let (b'[', Some(&kind @ (b':' | b'.' | b'='))) = (m, source.get(at)) {
                            if let Some(n) = source[at + 1..]
                                .windows(2)
                                .position(|pair| pair == [kind, b']'])
                            {
                                at += n + 3;
                            }
                        }
                    }
                }
                b'(' if ere => {
                    depth += 1;
                    opens = true;
                }
                b'|' if ere => opens = true,
                b'^' => opens = bare,
                b')' if ere && depth == 0 => return Err("Unmatched ) or \\)".into()),
                b')' if ere => depth -= 1,
                b'*' | b'+' | b'?' | b'{' if ere && bare => return Err(PRECEDING.into()),
                _ => {}
            }
            bare = opens;
            out.extend_from_slice(&source[start..at]);
        }
        Ok(out)
    }
    fn pattern(&mut self, source: ByteString, icase: bool, newline: bool) -> Result<Option<usize>> {
        if source.is_empty() {
            if icase || newline {
                return Err("cannot specify modifiers on empty regexp".into());
            }
            return Ok(None);
        }
        if bu_regex::bare_class(&source) {
            return Err(BARE_CLASS.into());
        }
        let source = self.dialect(source)?;
        let regex = Regex::new_bytes(
            &source,
            Options {
                extended: self.mode.extended,
                icase,
                newline,
                newline_in_sets: false,
                sed: true,
                lone: bu_regex::Lone::Never,
                word_edges: bu_regex::WordEdges::Sed,
                latin1_icase: false,
                charset: self.config.charset,
                places: bu_nls::own_places,
                plain_digits: true,
                empty_ranges: false,
            },
        )
        .map_err(|e| regex_error(e, &source))?;
        let index = self.program.patterns.len();
        self.program.patterns.push(regex);
        Ok(Some(index))
    }
    fn address(&mut self, second: bool) -> Result<Option<Address>> {
        self.space();
        if let Some(line) = self.number()? {
            let step = if !self.mode.posix && self.eat(b'~') {
                self.number()?.unwrap_or(0)
            } else {
                0
            };
            return Ok(Some(Address::Line(line, step)));
        }
        if self.eat(b'$') {
            return Ok(Some(Address::Last));
        }
        if second && !self.mode.posix && matches!(self.peek(), Some(b'+' | b'~')) {
            let kind = self.take()?;
            let n = self.number()?.unwrap_or(0);
            return Ok(Some(if kind == b'+' {
                Address::Relative(n)
            } else {
                Address::Multiple(n)
            }));
        }
        if !self.mode.posix
            && matches!(self.peek(), Some(b'+' | b'~'))
            && self
                .src
                .get(self.pos + 1)
                .is_some_and(|c| c.is_ascii_digit())
        {
            self.pos += 1;
            self.number()?;
            return Err("invalid usage of +N or ~N as first address".into());
        }
        let unfinished = |e| unterminated(e, "unterminated address regex");
        let delim = if self.eat(b'/') {
            b'/'
        } else if self.eat(b'\\') {
            self.delimiter().map_err(unfinished)?
        } else {
            return Ok(None);
        };
        let source = self.field(delim, true, false).map_err(unfinished)?;
        let (mut i, mut m) = (false, false);
        while !self.mode.posix {
            self.space();
            if self.eat(b'I') {
                i = true
            } else if self.eat(b'M') {
                m = true
            } else {
                break;
            }
        }
        Ok(Some(Address::Pattern(self.pattern(source, i, m)?)))
    }
    fn external(&self) -> Result<()> {
        if self.config.sandbox {
            Err("e/r/w commands disabled in sandbox mode".into())
        } else {
            Ok(())
        }
    }
    fn filename(&mut self) -> Result<ByteString> {
        self.external()?;
        let name = self.line(false)?;
        if name.is_empty() {
            return Err("missing filename in r/R/w/W commands".into());
        }
        Ok(name)
    }
    /// The character that separates the parts of a command. A newline ends
    /// the command instead.
    fn delimiter(&mut self) -> Result<u8> {
        match self.take() {
            Ok(b'\n') => {
                self.pos += usize::from(self.peek().is_some());
                Err(UNTERMINATED.into())
            }
            other => other.map_err(|_| UNTERMINATED.into()),
        }
    }
    fn substitute(&mut self) -> Result<Action> {
        let unfinished = |e| unterminated(e, "unterminated `s' command");
        let delim = self.delimiter().map_err(unfinished)?;
        let source = self.field(delim, true, false).map_err(unfinished)?;
        let replacement = self.field(delim, false, true).map_err(unfinished)?;
        let mut sub = Substitute {
            replacement,
            ..Default::default()
        };
        let (mut i, mut m) = (false, false);
        loop {
            self.space();
            if matches!(self.peek(), None | Some(b';' | b'}' | b'\n' | b'#')) {
                break;
            }
            if let Some(n) = self.number()? {
                if sub.nth != 0 {
                    return Err("multiple number options to `s' command".into());
                }
                if n == 0 {
                    return Err("number option to `s' command may not be zero".into());
                }
                sub.nth = n;
                continue;
            }
            match self.take()? {
                b'g' if !sub.global => sub.global = true,
                b'p' if sub.evaluate => sub.after = true,
                b'p' if !sub.print => sub.print = true,
                b'g' => return Err("multiple `g' options to `s' command".into()),
                b'p' => return Err("multiple `p' options to `s' command".into()),
                b'i' | b'I' if !self.mode.posix => i = true,
                b'm' | b'M' if !self.mode.posix => m = true,
                b'w' => {
                    sub.write = Some(self.filename()?);
                    break;
                }
                b'e' if !self.mode.posix => {
                    self.external()?;
                    sub.evaluate = true
                }
                _ => return Err("unknown option to `s'".into()),
            }
        }
        // The separator is read before the expression is compiled, so an error counts it.
        let end = self.pos;
        self.pos += usize::from(sub.write.is_none() && matches!(self.peek(), Some(b';' | b'\n')));
        sub.pattern = self.pattern(source, i, m)?;
        // With --posix a group that is not there is empty.
        if let Some(id) = sub.pattern.filter(|_| !self.mode.posix) {
            let mut bytes = sub.replacement.iter().copied();
            let mut highest = 0;
            while let Some(c) = bytes.next() {
                let Some(n) = (c == b'\\')
                    .then(|| bytes.next())
                    .flatten()
                    .and_then(|d| char::from(d).to_digit(10))
                else {
                    continue;
                };
                highest = highest.max(n as usize);
            }
            if highest > self.program.patterns[id].group_count() {
                return Err(format!(
                    "invalid reference \\{highest} on `s' command's RHS"
                ));
            }
        }
        self.pos = end;
        Ok(Action::Replace(sub))
    }
    fn instruction(&mut self) -> Result<()> {
        let begin = self.pos;
        let mut start = self.address(false)?;
        self.space();
        let end = if start.is_some() && self.eat(b',') {
            let end = self.address(true)?;
            if end.is_none() {
                self.pos += usize::from(self.peek().is_some());
                return Err("unexpected `,'".into());
            }
            end
        } else {
            None
        };
        let before_first = !self.mode.posix
            && end.is_none()
            && self.peek() == Some(b'r')
            && matches!(start, Some(Address::Line(0, 0)));
        if before_first {
            start = Some(Address::Line(1, 0));
        }
        if matches!(start, Some(Address::Line(0, 0)))
            && (self.mode.posix || !matches!(end, Some(Address::Pattern(_))))
        {
            self.space();
            self.pos += usize::from(self.peek().is_some());
            return Err("invalid usage of line address 0".into());
        }
        self.space();
        let invert = self.eat(b'!');
        self.space();
        if invert && self.eat(b'!') {
            return Err("multiple `!'s".into());
        }
        let command_start = self.pos;
        let byte = self.take()?;
        if !byte.is_ascii() {
            self.raw_error = Some([b"unknown command: \x60".as_slice(), &[byte], b"'"].concat());
            return Err("unknown command".into());
        }
        let c = byte as char;
        let depth = self.blocks.len().saturating_sub(usize::from(c == '}'));
        let index = self.program.code.len();
        let unknown = format!("unknown command: `{c}'");
        if self.mode.posix && "eFQRTWvz".contains(c) {
            return Err(unknown);
        }
        let single = if self.mode.posix { "q=ailr" } else { "qQ" };
        if end.is_some() && single.contains(c) {
            return Err("command only uses one address".into());
        }
        if c == ':' && start.is_some() {
            return Err(": doesn't want any addresses".into());
        }
        if c == '}' && start.is_some() {
            return Err("`}' doesn't want any addresses".into());
        }
        let action = match c {
            'r' if before_first => Action::Before(self.filename()?),
            '{' => {
                self.blocks.push(index);
                Action::Jump(c, 0)
            }
            '}' => {
                let open = self.blocks.pop().ok_or("unexpected `}'")?;
                self.program.code[open].action = Action::Jump('{', index + 1);
                Action::Simple(c)
            }
            ':' => {
                let name = self.word();
                if name.is_empty() {
                    return Err("\":\" lacks a label".into());
                }
                self.labels.entry(name).or_insert(index);
                Action::Simple(c)
            }
            't' | 'T' | 'b' => {
                let name = self.word();
                self.branches.push((index, name));
                Action::Jump(c, 0)
            }
            'v' => {
                let version = self.word();
                if !version.is_empty()
                    && std::str::from_utf8(&version)
                        .map_err(|_| "invalid version")?
                        .split('.')
                        .map(|s| s.parse::<u32>().unwrap_or(u32::MAX))
                        .cmp([4, 9, 0])
                        .is_gt()
                {
                    return Err("expected newer version of sed".into());
                }
                Action::Simple(c)
            }
            's' => self.substitute()?,
            'y' => {
                let unfinished = |e| unterminated(e, "unterminated `y' command");
                let delim = self.delimiter().map_err(unfinished)?;
                let from = self.field(delim, false, false).map_err(unfinished)?;
                let to = self.field(delim, false, false).map_err(unfinished)?;
                let charset = self.config.charset;
                if charset.units(&from).count() != charset.units(&to).count() {
                    return Err("strings for `y' command are different lengths".into());
                }
                if charset == Charset::Bytes || (from.is_ascii() && to.is_ascii()) {
                    let mut map = std::array::from_fn(|b| b as u8);
                    for (&b, &c) in from.iter().zip(to.iter()) {
                        map[usize::from(b)] = c;
                    }
                    Action::MapBytes(Box::new(map))
                } else {
                    Action::Map(charset.units(&from).zip(charset.units(&to)).collect())
                }
            }
            'a' | 'i' | 'c' | 'e' => {
                if c == 'e' {
                    self.external()?
                }
                self.space();
                let next = self.peek();
                if c != 'e' && (next.is_none() || self.mode.posix && next != Some(b'\\')) {
                    self.pos += usize::from(next.is_some_and(|n| n != b'\n'));
                    return Err("expected \\ after \x60a', \x60c' or \x60i'".into());
                }
                if c != 'e' && self.src[self.pos..] == [b'\\'] {
                    // The script ends before the text, so there is no line to write.
                    self.pos += 1;
                    if self.mode.posix {
                        return Err("incomplete command".into());
                    }
                    Action::Simple(c)
                } else {
                    Action::Text(c, self.line(true)?)
                }
            }
            'r' | 'R' | 'w' | 'W' => Action::Text(c, self.filename()?),
            'l' | 'q' | 'Q' => {
                self.space();
                Action::Number(
                    c,
                    if self.mode.posix {
                        None
                    } else {
                        self.number()?
                    },
                )
            }
            _ if "dDnNpPhHgGx=Fz".contains(c) => Action::Simple(c),
            _ => return Err(unknown),
        };
        let mut display = String::new();
        if self.config.debug {
            display.push_str(&"  ".repeat(depth));
            if command_start > begin {
                let prefix = self.src[begin..command_start].diagnostic().to_string();
                display.push_str(prefix.trim_end());
                display.push(' ');
            }
            let body = self.src[command_start..self.pos].diagnostic().to_string();
            display.push_str(body.trim_end());
        }
        let ended = self.src[self.pos - 1] == b'\n';
        self.space();
        // A label ends at a space, and another command may follow it.
        if !ended
            && !"{:btT".contains(c)
            && !matches!(self.peek(), None | Some(b'\n' | b';' | b'}' | b'#'))
        {
            self.pos += 1;
            return Err("extra characters after command".into());
        }
        self.program.code.push(Instruction {
            start,
            end,
            invert,
            action,
            at: self.pos,
            display,
        });
        Ok(())
    }
    fn parse(&mut self) -> Result<()> {
        while let Some(c) = self.peek() {
            match c {
                b'#' => {
                    self.line(false)?;
                }
                b' ' | b'\t' | b'\n' | b';' => self.pos += 1,
                _ => {
                    // The sources come one after another, and so does the script's text.
                    while self.source + 1 < self.sources.len()
                        && self.pos > self.source_start + self.sources[self.source].len
                    {
                        self.source_start += self.sources[self.source].len + 1;
                        self.source += 1;
                    }
                    self.mode = self.sources[self.source].mode;
                    self.instruction()?
                }
            }
        }
        if let Some(&open) = self.blocks.last() {
            self.pos = self.program.code[open].at;
            self.unplaced = true;
            return Err("unmatched `{'".into());
        }
        for (index, name) in &self.branches {
            let target = if name.is_empty() {
                self.program.code.len()
            } else {
                *self.labels.get(name).ok_or_else(|| {
                    self.raw_error = Some(
                        [
                            b"can't find label for jump to \x60".as_slice(),
                            name.as_slice(),
                            b"'",
                        ]
                        .concat(),
                    );
                    "missing jump target".to_owned()
                })?
            };
            if let Action::Jump(_, dest) = &mut self.program.code[*index].action {
                *dest = target
            }
        }
        Ok(())
    }
}
pub fn compile(
    script: &[u8],
    config: &Config,
    sources: &[Source],
) -> std::result::Result<Program, (u8, Vec<u8>)> {
    let mut parser = Parser {
        src: script,
        pos: 0,
        config,
        sources,
        mode: Mode::default(),
        source: 0,
        source_start: 0,
        program: Program::default(),
        blocks: vec![],
        labels: HashMap::new(),
        branches: vec![],
        raw_error: None,
        unplaced: false,
    };
    if let Err(reason) = parser.parse() {
        let detail = parser.raw_error.unwrap_or_else(|| reason.into_bytes());
        if detail.starts_with(b"can't find label") || detail == BARE_CLASS.as_bytes() {
            return Err((4, detail));
        }
        let prefix = place(script, sources, parser.pos, !parser.unplaced);
        return Err((1, [prefix, detail].concat()));
    }
    parser.program.end = place(script, sources, script.len(), false);
    Ok(parser.program)
}
/// The number of the source that holds `pos`, and where it starts.
fn source_at(sources: &[Source], pos: usize) -> (usize, usize) {
    let mut start = 0;
    for (index, source) in sources.iter().enumerate() {
        if pos <= start + source.len || index + 1 == sources.len() {
            return (index, start);
        }
        start += source.len + 1;
    }
    (0, 0)
}
/// The source that holds `pos`, as an error names it.
fn place(script: &[u8], sources: &[Source], pos: usize, exact: bool) -> Vec<u8> {
    // What ends a command at the end of its source is the line end between two.
    let (index, start) = source_at(sources, if exact { pos.max(1) - 1 } else { pos });
    let Some(Source { len, path, .. }) = sources.get(index) else {
        return Vec::new();
    };
    let pos = pos.min(start + len);
    let Some(path) = path else {
        let expression = sources[..=index].iter().filter(|s| s.path.is_none());
        let at = if exact { pos - start } else { 0 };
        return format!("-e expression #{}, char {at}: ", expression.count()).into_bytes();
    };
    let line = 1 + script[start..pos].iter().filter(|&&b| b == b'\n').count();
    [
        b"file ".as_slice(),
        path.as_slice(),
        format!(" line {line}: ").as_bytes(),
    ]
    .concat()
}
