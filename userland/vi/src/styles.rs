//! The indents of languages that are not like C, for the option indentexpr: those with brackets,
//! with words such as "then" and "end", Python, YAML, and markup. The rules are from what these
//! languages say about blocks, strings, and comments, and from what Debian's Vim was measured to
//! do with samples of our own.
//!
//! The lines above are read in order, and what they leave open says where the next line goes.
use bu_lines::Columns;

/// The most lines above that are read.
pub(crate) const FARTHEST: usize = 10_000;

/// Words that open a block, that start a statement which does so later, that end a part of a
/// block and start another, and that close one.
struct Words(&'static str, &'static str, &'static str, &'static str);

/// What a language has. A statement goes on after an operator, one line deeper.
const GOES_ON: u16 = 1;
/// A statement goes on until a semicolon. Its other lines keep their indents.
const KEEPS: u16 = 1 << 1;
/// One statement without braces can follow an if.
const HEADS: u16 = 1 << 2;
/// The cases of a switch are deeper than it is, or in the same column.
const CASES: u16 = 1 << 3;
const FLAT_CASES: u16 = 1 << 4;
/// Words count only where a command can start, and a backslash continues a line.
const SHELL: u16 = 1 << 5;
/// Texts that go up to a line with their last word: <<EOF.
const HERE: u16 = 1 << 6;
/// Patterns between slashes.
const SLASHES: u16 = 1 << 7;
/// Blocks belong to the line where the statement started.
const WHOLE: u16 = 1 << 8;
/// Tags can be among the statements, and keep their indents.
const TAGS: u16 = 1 << 9;
const PYTHON: u16 = 1 << 10;

struct Style {
    kinds: &'static str,
    /// What starts a comment up to the end of the line.
    remark: &'static str,
    /// Comments and strings that can have more than one line, with their ends.
    long: &'static [(&'static str, &'static str)],
    quotes: &'static str,
    has: u16,
    words: Words,
}

const NO_WORDS: Words = Words("", "", "", "");
const C_COMMENT: (&str, &str) = ("/*", "*/");
const STYLES: &[Style] = &[
    Style {
        kinds: "javascript typescript javascriptreact typescriptreact",
        remark: "//",
        long: &[C_COMMENT, ("`", "`")],
        quotes: "\"'",
        has: GOES_ON | HEADS | CASES | SLASHES | TAGS,
        words: NO_WORDS,
    },
    Style {
        kinds: "go",
        remark: "//",
        long: &[C_COMMENT, ("`", "`")],
        quotes: "\"'",
        has: FLAT_CASES | WHOLE,
        words: NO_WORDS,
    },
    Style {
        kinds: "kotlin swift scala dart groovy",
        remark: "//",
        long: &[C_COMMENT, ("\"\"\"", "\"\"\"")],
        quotes: "\"",
        has: GOES_ON | HEADS | CASES,
        words: NO_WORDS,
    },
    Style {
        kinds: "rust zig",
        remark: "//",
        long: &[C_COMMENT],
        quotes: "\"",
        has: GOES_ON,
        words: NO_WORDS,
    },
    Style {
        kinds: "css",
        remark: "",
        long: &[C_COMMENT],
        quotes: "\"'",
        has: 0,
        words: NO_WORDS,
    },
    Style {
        kinds: "json jsonc scss less",
        remark: "//",
        long: &[C_COMMENT],
        quotes: "\"'",
        has: 0,
        words: NO_WORDS,
    },
    Style {
        kinds: "php",
        remark: "//",
        long: &[C_COMMENT],
        quotes: "\"'",
        has: KEEPS | CASES,
        words: NO_WORDS,
    },
    Style {
        kinds: "perl",
        remark: "#",
        long: &[],
        quotes: "\"'",
        has: KEEPS | HERE | SLASHES,
        words: NO_WORDS,
    },
    Style {
        kinds: "sh zsh",
        remark: "#",
        long: &[("\"", "\""), ("'", "'")],
        quotes: "",
        has: SHELL | HERE | WHOLE,
        words: Words(
            "then do else",
            "if elif while until for select",
            "else elif",
            "fi done esac",
        ),
    },
    Style {
        kinds: "lua",
        remark: "--",
        long: &[("--[[", "]]"), ("[[", "]]")],
        quotes: "\"'",
        has: WHOLE,
        words: Words(
            "then do else repeat function",
            "if elseif while for",
            "else elseif",
            "end until",
        ),
    },
    Style {
        kinds: "python",
        remark: "#",
        long: &[("\"\"\"", "\"\"\""), ("'''", "'''")],
        quotes: "\"'",
        has: PYTHON,
        words: NO_WORDS,
    },
];

fn has_word(words: &str, wanted: &[u8]) -> bool {
    let mut words = words.split_ascii_whitespace();
    words.any(|word| word.as_bytes() == wanted)
}
fn letter(b: &u8) -> bool {
    b.is_ascii_alphanumeric() || *b == b'_' || !b.is_ascii()
}
fn word(text: &[u8]) -> &[u8] {
    &text[..text.iter().take_while(|b| letter(b)).count()]
}
fn find(text: &[u8], wanted: &[u8]) -> Option<usize> {
    text.windows(wanted.len()).position(|part| part == wanted)
}
/// Where a string or a comment ends whose rest this is, after its mark.
fn string_end(rest: &[u8], mark: &[u8]) -> Option<usize> {
    if !b"\"'`/|!,#".contains(&mark[0]) {
        return find(rest, mark).map(|at| at + mark.len());
    }
    let mut at = 0;
    while at < rest.len() {
        if rest[at..].starts_with(mark) {
            return Some(at + mark.len());
        }
        at += 1 + usize::from(rest[at] == b'\\');
    }
    None
}

/// The rules for a line and those after it.
pub(crate) enum Reader {
    Blocks(Blocks),
    Yaml(Yaml),
    Markup(Markup),
}

impl Reader {
    /// The rules of a type of files, which has the name that the option indentexpr gives it.
    pub(crate) fn new(kind: &[u8], columns: Columns, shift: usize) -> Option<Self> {
        let shift = shift as isize;
        Some(match kind {
            b"yaml" => Self::Yaml(Yaml {
                columns,
                shift,
                line: 0,
                key: 0,
                keyed: false,
                opens: false,
                text: None,
                body: false,
                lists: Vec::new(),
                depth: 0,
            }),
            b"html" | b"xml" | b"svg" => Self::Markup(Markup {
                loose: kind == b"html",
                columns,
                shift,
                open: Vec::new(),
                tag: None,
                next: 0,
                within: None,
                code: None,
            }),
            _ => Self::Blocks(Blocks::new(kind, columns, shift)?),
        })
    }
    pub(crate) fn read(&mut self, line: &[u8]) {
        match self {
            Self::Blocks(blocks) => blocks.read(line),
            Self::Yaml(yaml) => yaml.read(line),
            Self::Markup(markup) => markup.read(line),
        }
    }
    /// The indent for a line that comes next, or None if it keeps the one that it has.
    /// `typed` says that the line is new, and `text` what it has so far.
    pub(crate) fn indent(&self, text: &[u8], now: usize, typed: bool) -> Option<usize> {
        let (text, now) = (text.trim_ascii(), now as isize);
        let indent = match self {
            Self::Blocks(blocks) if blocks.has(PYTHON) => blocks.python(text, now),
            Self::Blocks(blocks) => blocks.indent(text),
            Self::Yaml(yaml) => yaml.indent(text, now, typed),
            Self::Markup(markup) => markup.indent(text),
        };
        Some(indent?.max(0) as usize)
    }
}

/// A block that is open.
struct Frame {
    row: usize,
    /// What closes it: a bracket, w for a word, or c for a case of the shell.
    close: u8,
    /// Where its end goes, and where its next statement goes.
    base: isize,
    next: isize,
    /// The bracket is the last on its line.
    hangs: bool,
    /// Where the text after it starts, or where the cases of a switch go.
    text: isize,
    /// It is a switch, or a case of the shell whose next line is a pattern.
    cases: bool,
    /// A statement in it goes on: after an operator, or until a word such as "then".
    goes_on: bool,
    header: bool,
    /// Where the statement after one without braces goes.
    back: Option<isize>,
    /// It has a line.
    used: bool,
    /// The parenthesis belongs to an if.
    condition: bool,
}

pub(crate) struct Blocks {
    style: &'static Style,
    /// Measured: only in TypeScript does a line go under the text after a parenthesis.
    aligns: bool,
    columns: Columns,
    shift: isize,
    row: usize,
    frames: Vec<Frame>,
    /// The end of a comment or a string that goes on, and the column of a comment.
    inside: Option<(Vec<u8>, Option<isize>)>,
    /// The text up to a line with this word comes next.
    here: Option<Vec<u8>>,
    /// Where the blocks go that this line opens.
    line: isize,
    /// The last character of the code so far.
    tail: u8,
    /// Measured: Python goes back after some statements. Its statements that are around the
    /// next line or in front of it, with their first words.
    before: Vec<(isize, Vec<u8>)>,
    /// The last line was one of tags.
    tags: bool,
}

/// How much of "if (...)" was there.
#[derive(Clone, Copy, PartialEq)]
enum Head {
    No,
    Word,
    Whole,
}

impl Blocks {
    fn new(kind: &[u8], columns: Columns, shift: isize) -> Option<Self> {
        let mut blocks = Self {
            style: STYLES.iter().find(|style| has_word(style.kinds, kind))?,
            aligns: kind.starts_with(b"typescript"),
            columns,
            shift,
            row: 0,
            frames: Vec::new(),
            inside: None,
            here: None,
            line: 0,
            tail: b';',
            before: Vec::new(),
            tags: false,
        };
        blocks.open(b' ', false, 0);
        blocks.top().base = 0;
        blocks.top().next = 0;
        Some(blocks)
    }
    fn has(&self, what: u16) -> bool {
        self.style.has & what != 0
    }
    fn width(&self, text: &[u8]) -> isize {
        self.columns.width(text) as isize
    }
    fn top(&mut self) -> &mut Frame {
        self.frames.last_mut().expect("the whole text is a block")
    }
    fn last(&self) -> &Frame {
        self.frames.last().expect("the whole text is a block")
    }
    fn open(&mut self, close: u8, hangs: bool, text: isize) {
        let next = self.line + self.shift;
        self.frames.push(Frame {
            row: self.row,
            close,
            base: self.line,
            next,
            hangs,
            text,
            cases: close == b'c',
            goes_on: false,
            header: false,
            back: None,
            used: false,
            condition: false,
        });
    }
    /// Close the block that ends here, and those that are open in it.
    fn close(&mut self, close: u8) -> bool {
        let found = self.frames.iter().rposition(|frame| frame.close == close);
        let Some(at) = found else { return false };
        let condition = self.frames[at].condition;
        if self.frames[at].row != self.row {
            self.line = self.frames[at].base;
        }
        self.frames.truncate(at);
        condition
    }

    /// Which block a line ends, or a part of it, by its first bracket or word.
    fn closes(&self, text: &[u8]) -> Option<&Frame> {
        let close = match text.first()? {
            b @ (b')' | b']' | b'}') => *b,
            _ => {
                let name = word(text);
                let Words(_, _, parts, ends) = &self.style.words;
                if text[name.len()..].starts_with(b"=") {
                    return None;
                }
                match () {
                    () if name == b"esac" => b'c',
                    () if has_word(parts, name) || has_word(ends, name) => b'w',
                    () => return None,
                }
            }
        };
        self.frames.iter().rev().find(|frame| frame.close == close)
    }

    /// Whether a line goes on with the statement before it by what it starts with.
    fn joins(&self, text: &[u8]) -> bool {
        let used = self.last().used;
        if !self.has(GOES_ON) || !used || b";{([,".contains(&self.tail) {
            return false;
        }
        match text {
            [b'.', b'.', ..] | [b'+', b'+', ..] | [b'?', b':', ..] => false,
            [b'.' | b'?' | b':' | b'|' | b'+', ..] | [b'&', b'&', ..] => true,
            _ => false,
        }
    }
    fn is_case(&self, text: &[u8]) -> bool {
        let top = self.last();
        let named = matches!(word(text), b"case" | b"default");
        named && top.cases && self.has(CASES | FLAT_CASES)
    }
    /// The statement has no semicolon yet, in a language that needs one.
    fn unfinished(&self) -> bool {
        let top = self.last();
        self.has(KEEPS) && top.used && b" }".contains(&top.close) && !b";{}:,".contains(&self.tail)
    }

    fn indent(&self, text: &[u8]) -> Option<isize> {
        if let Some((_, comment)) = &self.inside {
            return comment
                .map(|col| col + 1)
                .filter(|_| text.starts_with(b"*"));
        }
        if self.here.is_some() {
            return None;
        }
        if let Some(frame) = self.closes(text) {
            return Some(frame.base);
        }
        let top = self.last();
        if self.is_case(text) {
            return Some(top.text);
        }
        if self.has(SHELL) && top.close == b'c' && top.cases {
            return Some(top.text);
        }
        let starts = matches!(word(text), b"then" | b"do") && top.header;
        if (top.goes_on || top.header) && !starts || self.joins(text) {
            return Some(top.next + self.shift);
        }
        if self.unfinished() && !text.starts_with(b"{") {
            return None;
        }
        if self.has(TAGS) && (self.tags || text.starts_with(b"<")) {
            return None;
        }
        if text.starts_with(b"{") && top.back.is_some() {
            return Some(top.next - self.shift);
        }
        let aligns = self.aligns && top.close == b')' && !top.hangs && !top.used;
        Some(if aligns { top.text } else { top.next })
    }

    /// Python goes back after a statement that ends its block, and a line can go back further
    /// than any rule says.
    fn python(&self, text: &[u8], now: isize) -> Option<isize> {
        if self.inside.is_some() {
            return None;
        }
        let top = self.last();
        let deep = top.close != b' ';
        if deep {
            let step = if self.frames.len() > 2 { 1 } else { 2 };
            return Some(match top.used {
                true => top.next,
                false if !top.hangs => top.text,
                false => top.base + step * self.shift,
            });
        }
        if top.goes_on {
            return Some(top.back.unwrap_or(top.next + 2 * self.shift));
        }
        let parents = match word(text) {
            b"else" => "if elif for while try except",
            b"elif" => "if elif",
            b"except" => "try except",
            b"finally" => "try except else",
            b"case" => "case",
            _ => "",
        };
        let (indent, last) = self.before.last()?;
        let mut around = self.before.iter().rev();
        let mut around = around
            .by_ref()
            .filter(|(_, first)| has_word(parents, first));
        if let Some((nearest, _)) = around.next() {
            // An else can belong to each of these, and one that is in place stays.
            let stays = now <= *nearest && around.any(|(indent, _)| *indent == now);
            return Some(if stays { now } else { *nearest });
        }
        if self.tail == b':' {
            return Some(indent + self.shift);
        }
        let ends = has_word("return raise break continue pass", last);
        let most = indent - if ends { self.shift } else { 0 };
        // The user has gone back already.
        (now > most && !(ends && now < *indent)).then_some(most)
    }

    fn read(&mut self, line: &[u8]) {
        self.row += 1;
        if let Some(end) = &self.here {
            if line.trim_ascii() == end {
                self.here = None;
            }
            return;
        }
        let blanks = line.iter().take_while(|b| b" \t".contains(b)).count();
        let mut at = blanks;
        if let Some((end, _)) = &self.inside {
            let Some(found) = string_end(line, end) else {
                return;
            };
            at = found;
            self.inside = None;
        } else {
            let text = &line[blanks..];
            if text.is_empty() || self.remark(text, true) {
                return;
            }
            let indent = self.width(&line[..blanks]);
            self.start(text, indent);
        }
        self.scan(line, at, at == blanks);
    }

    /// Whether a comment is here that takes the rest of the line.
    fn remark(&self, text: &[u8], apart: bool) -> bool {
        let mark = self.style.remark.as_bytes();
        let long = self.style.long.iter();
        let mut long = long.filter(|(start, _)| text.starts_with(start.as_bytes()));
        // In a shell and the like # is one only after a blank.
        !mark.is_empty()
            && text.starts_with(mark)
            && (apart || mark != b"#")
            && long.next().is_none()
    }

    /// What the start of a line says.
    fn start(&mut self, text: &[u8], indent: isize) {
        self.line = indent;
        self.tags = text.starts_with(b"<");
        if let Some(base) = self.closes(text).map(|frame| frame.base) {
            self.line = base;
            return;
        }
        let goes_on = self.last().goes_on || self.last().header;
        if goes_on || self.joins(text) || self.unfinished() && text[0] != b'{' {
            if self.has(PYTHON) {
                self.top().back = Some(indent);
            } else if self.has(WHOLE) {
                self.line = self.last().next;
            }
            return;
        }
        if self.has(PYTHON) && self.last().close == b' ' {
            self.before.retain(|(other, _)| *other < indent);
            let first = word(text);
            let first = if first == b"async" {
                word(text[5..].trim_ascii_start())
            } else {
                first
            };
            self.before.push((indent, first.to_vec()));
            self.top().back = None;
        }
        let top = self.top();
        (top.next, top.used) = (indent, true);
    }

    fn scan(&mut self, line: &[u8], from: usize, fresh: bool) {
        let mut at = from;
        // Whether a command, a statement, or a pattern can start here.
        let mut first = fresh;
        let mut head = Head::No;
        let mut leads: &[u8] = b"";
        let mut here = None;
        let text = &line[from..];
        let case = self.is_case(text);
        let level = self.frames.len();
        let pattern = self.has(SHELL) && self.last().close == b'c' && self.last().cases;
        let pattern = pattern && fresh && word(text) != b"esac";
        if pattern {
            let end = text.iter().position(|&b| b == b')').unwrap_or(text.len());
            at += (end + 1).min(text.len());
            self.top().cases = false;
        }
        while at < line.len() {
            let rest = &line[at..];
            let apart = at == 0 || b" \t;(".contains(&line[at - 1]);
            if b" \t".contains(&rest[0]) {
                at += 1;
                continue;
            }
            if self.remark(rest, apart) {
                break;
            }
            let long = self.style.long.iter();
            let long = long.filter(|(start, _)| rest.starts_with(start.as_bytes()));
            if let Some((start, end)) = long.max_by_key(|(start, _)| start.len()) {
                let comment = start.starts_with('/') || start.starts_with("--");
                match string_end(&rest[start.len()..], end.as_bytes()) {
                    Some(end) => at += start.len() + end,
                    None => {
                        let col = comment.then(|| self.width(&line[..at]));
                        self.inside = Some((end.as_bytes().to_vec(), col));
                        at = line.len();
                    }
                }
                if !comment {
                    (self.tail, head, first) = (b'"', Head::No, false);
                }
                continue;
            }
            if let Some(mark) = self.style.quotes.bytes().find(|mark| *mark == rest[0]) {
                // One without an end is no string.
                at += string_end(&rest[1..], &[mark]).map_or(1, |end| end + 1);
                (self.tail, head, first) = (b'"', Head::No, false);
                continue;
            }
            if matches!(rest, [b'\'', _, b'\'', ..]) {
                // A character of Rust, where a quote alone starts a lifetime.
                (self.tail, head, first) = (b'"', Head::No, false);
                at += 3;
                continue;
            }
            if rest[0] == b'\\' {
                self.tail = if rest.len() > 1 { b'\\' } else { b'~' };
                at += 2;
                continue;
            }
            if self.has(SLASHES) && rest[0] == b'/' {
                let starts = b"=(,;:!&|?{}~[\n".contains(&self.tail) || first;
                if let Some(end) = pattern_end(&rest[1..]).filter(|_| starts) {
                    at += end + 1;
                    (self.tail, first) = (b'"', false);
                    continue;
                }
            }
            if self.has(HERE) && rest.starts_with(b"<<") && apart {
                let name = rest[2..]
                    .strip_prefix(b"-")
                    .or(rest[2..].strip_prefix(b"~"));
                let name = name.unwrap_or(&rest[2..]);
                let bare = name.iter().take_while(|b| b"'\"\\".contains(b)).count();
                let name = word(&name[bare..]);
                if name.first().is_some_and(|b| !b.is_ascii_digit()) {
                    here = Some(name.to_vec());
                }
            }
            let name = word(rest);
            if name.is_empty() {
                match rest[0] {
                    open @ (b'(' | b'[' | b'{') => {
                        let after = rest[1..].trim_ascii_start();
                        let hangs = after.is_empty() || self.remark(after, true);
                        let col = self.width(&line[..line.len() - after.len()]);
                        let close = match open {
                            b'(' => b')',
                            b'[' => b']',
                            _ => b'}',
                        };
                        self.open(close, hangs, col);
                        self.top().condition = open == b'(' && head == Head::Word;
                        if open == b'{' && has_word("switch select", leads) {
                            self.top().cases = true;
                            let step = if self.has(CASES) { self.shift } else { 0 };
                            self.top().text = self.line + step;
                        }
                        head = Head::No;
                    }
                    close @ (b')' | b']' | b'}') => {
                        let condition = self.close(close);
                        head = if condition { Head::Whole } else { Head::No };
                    }
                    b';' if rest.starts_with(b";;") && self.last().close == b'c' => {
                        self.top().cases = true;
                        head = Head::No;
                    }
                    _ => head = Head::No,
                }
                first = b";|&({!=".contains(&rest[0]);
                let twice = self.tail == rest[0] && b"+-".contains(&rest[0]);
                let arrow = self.tail == b'=' && rest[0] == b'>';
                self.tail = match rest[0] {
                    _ if twice => b'a',
                    _ if arrow => b'=',
                    b => b,
                };
                at += 1;
                continue;
            }
            if leads.is_empty() {
                leads = name;
            }
            let member = matches!(self.tail, b'.' | b':' | b'$' | b'@') && at > 0 && !apart;
            let key = rest[name.len()..].starts_with(b":");
            if !member && !(key && self.has(WHOLE)) {
                first = self.name(name, rest, first);
            } else {
                first = false;
            }
            head = match name {
                _ if !self.has(HEADS) || member => Head::No,
                b"if" | b"for" | b"while" if leads == name && fresh || head == Head::Whole => {
                    match name == b"while" && line[from] == b'}' {
                        true => Head::No,
                        false => Head::Word,
                    }
                }
                b"else" | b"do" => Head::Whole,
                b"await" if head == Head::Word => head,
                _ => Head::No,
            };
            self.tail = b'a';
            at += name.len();
            let parts = match name {
                b"s" | b"tr" | b"y" => 2,
                b"m" | b"qr" | b"qw" => 1,
                _ => 0,
            };
            if parts > 0 && !member && self.style.kinds == "perl" {
                if let Some(mark) = line.get(at).filter(|b| b"/|!,#".contains(b)) {
                    at += 1;
                    for _ in 0..parts {
                        at += string_end(&line[at..], &[*mark]).unwrap_or(0);
                    }
                }
            }
        }
        self.here = here;
        if case || pattern {
            // The statements after a label go deeper than it.
            let (line, shift) = (self.line, self.shift);
            if let Some(frame) = self.frames.get_mut(level - 1) {
                (frame.text, frame.next) = (line, line + shift);
            }
        }
        self.end(head == Head::Whole, leads);
    }

    /// What a word does. Says whether a command can come after it.
    fn name(&mut self, name: &[u8], rest: &[u8], first: bool) -> bool {
        let Words(opens, heads, parts, _) = &self.style.words;
        if opens.is_empty() || self.has(SHELL) && !first {
            return false;
        }
        if self.has(SHELL) && name == b"case" && rest.trim_ascii_end().ends_with(b" in") {
            self.open(b'c', true, self.line + self.shift);
            return false;
        }
        if name == b"esac" {
            self.close(b'c');
            return false;
        }
        if has_word(parts, name) {
            self.close(b'w');
        }
        if has_word(heads, name) {
            self.top().header = true;
            return true;
        }
        if has_word(opens, name) {
            self.top().header = false;
            self.open(b'w', true, 0);
            return true;
        }
        if has_word(self.style.words.3, name) {
            self.close(b'w');
        }
        false
    }

    /// What the line leaves for the next one.
    fn end(&mut self, head: bool, leads: &[u8]) {
        let (shift, tail) = (self.shift, self.tail);
        let goes_on = match () {
            () if self.has(SHELL) => b"|~".contains(&tail) || tail == b'&' && leads != b"wait",
            () if self.has(PYTHON) => tail == b'~',
            () if !self.has(GOES_ON) => false,
            () if tail == b',' => matches!(leads, b"var" | b"let" | b"const"),
            () => b"=+-*%&|^?".contains(&tail),
        };
        let python = self.has(PYTHON);
        let top = self.top();
        let new = top.close != b' ' && !top.used;
        top.goes_on = goes_on && !new;
        if head {
            top.back.get_or_insert(top.next);
            top.next += shift;
        } else if !goes_on && !new && !python {
            top.next = top.back.take().unwrap_or(top.next);
        }
    }
}

/// Where a pattern between slashes ends, after the second one.
fn pattern_end(rest: &[u8]) -> Option<usize> {
    let (mut at, mut set) = (0, false);
    while at < rest.len() {
        match rest[at] {
            b'\\' => at += 1,
            b'[' => set = true,
            b']' => set = false,
            b'/' if !set => return Some(at + 1),
            _ => {}
        }
        at += 1;
    }
    None
}

pub(crate) struct Yaml {
    columns: Columns,
    shift: isize,
    /// The last line that is no comment: its indent, and where its key starts, after a dash.
    line: isize,
    key: isize,
    /// It has a key, and no value for it.
    keyed: bool,
    opens: bool,
    /// The column of a key whose text is on the lines below, and whether it has one of them.
    text: Option<isize>,
    body: bool,
    /// The columns of the lists that are open, and how many brackets are.
    lists: Vec<isize>,
    depth: usize,
}

/// Where the value after a key starts, if there is a key.
fn after_key(text: &[u8]) -> Option<usize> {
    let from = match text.first()? {
        mark @ (b'"' | b'\'') => string_end(&text[1..], &[*mark])? + 1,
        b'[' | b'{' | b'#' => return None,
        _ => 0,
    };
    let rest = &text[from..];
    let ends = |at: &usize| rest[*at] == b':' && matches!(rest.get(at + 1), None | Some(b' '));
    let at = (0..rest.len()).find(ends)?;
    Some(from + at + 1)
}
/// The blanks and the dashes in front of a key.
fn dashes(text: &[u8]) -> usize {
    let mut at = 0;
    while text[at..].starts_with(b"- ") {
        at += 1 + text[at + 1..].iter().take_while(|&&b| b == b' ').count();
    }
    at
}

impl Yaml {
    fn read(&mut self, line: &[u8]) {
        let blanks = line.iter().take_while(|&&b| b == b' ').count();
        let text = line[blanks..].trim_ascii_end();
        let indent = self.columns.width(&line[..blanks]) as isize;
        if text.is_empty() {
            return;
        }
        if self.text.is_some_and(|parent| indent > parent) {
            self.body = true;
            return;
        }
        self.text = None;
        if text.starts_with(b"#") || text == b"---" {
            return;
        }
        let deep = self.depth > 0;
        let (mut quote, mut before) = (0, b' ');
        for &b in text {
            match b {
                _ if quote != 0 => quote = if b == quote { 0 } else { quote },
                b'"' | b'\'' if b" [{,:".contains(&before) => quote = b,
                b'[' | b'{' => self.depth += 1,
                b']' | b'}' => self.depth = self.depth.saturating_sub(1),
                b'#' if before == b' ' => break,
                _ => {}
            }
            before = b;
        }
        if deep {
            return;
        }
        let at = dashes(text);
        self.lists.retain(|&column| column < indent);
        if at > 0 || text == b"-" {
            self.lists.push(indent);
        }
        (self.line, self.key) = (indent, indent + at as isize);
        let value = after_key(&text[at..]).map(|end| text[at + end..].trim_ascii());
        let value = value.map(|value| match find(value, b" #") {
            _ if value.starts_with(b"#") => b"",
            Some(at) => value[..at].trim_ascii_end(),
            None => value,
        });
        self.keyed = value.is_some();
        // A name for the value, or its type, is no value.
        let named = |value: &[u8]| b"&!".contains(&value[0]) && !value.contains(&b' ');
        self.opens = value.is_some_and(|value| value.is_empty() || named(value));
        let folds = value.is_some_and(|value| value.starts_with(b"|") || value.starts_with(b">"));
        (self.text, self.body) = (folds.then_some(self.key), false);
    }

    fn indent(&self, text: &[u8], now: isize, typed: bool) -> Option<isize> {
        if let Some(parent) = self.text {
            if typed && !self.body {
                return Some(parent + self.shift);
            }
            if now > parent {
                return None;
            }
        }
        if self.depth > 0 {
            return None;
        }
        let dash = text == b"-" || text.starts_with(b"- ");
        if self.opens {
            // A list can start in the column of its key.
            let stays = now < self.key || dash && now == self.key;
            return (typed || !stays).then_some(self.key + self.shift);
        }
        if dash {
            let mut lists = self.lists.iter().rev();
            return lists.find(|&&column| column <= now).copied();
        }
        let goes = now > self.key || typed && self.keyed && now == self.line;
        (goes && after_key(text).is_some()).then_some(self.key)
    }
}

/// HTML and XML.
pub(crate) struct Markup {
    /// The rules of HTML: tags without an end, and those that others end.
    loose: bool,
    columns: Columns,
    shift: isize,
    /// The elements that are open, with the indents of the lines where they start.
    open: Vec<(Vec<u8>, isize)>,
    /// A tag goes on in the next line, whose words go here.
    tag: Option<isize>,
    next: isize,
    /// The end of a comment, or of an element whose text is another language.
    within: Option<&'static [u8]>,
    code: Option<Box<Blocks>>,
}

/// Elements of HTML that have no end, and those that do not indent what is in them.
const ALONE: &str = "area base br col hr img input link meta source track wbr";
const LEVEL: &str = "p option pre";

/// The name of a tag, in small letters.
fn tag(text: &[u8]) -> Vec<u8> {
    let part = |b: &&u8| letter(b) || b"-:.".contains(b);
    let name: Vec<u8> = text.iter().take_while(part).copied().collect();
    name.to_ascii_lowercase()
}

impl Markup {
    fn read(&mut self, line: &[u8]) {
        let blanks = line.iter().take_while(|b| b" \t".contains(b)).count();
        let indent = self.columns.width(&line[..blanks]) as isize;
        let mut at = blanks;
        if at == line.len() {
            return;
        }
        let mut depth = self.open.len();
        let mut level = None;
        if let Some(end) = self.within {
            let Some(found) = find(&line.to_ascii_lowercase(), end) else {
                if let Some(code) = &mut self.code {
                    code.read(line);
                }
                return;
            };
            at = found;
            (self.within, self.code) = (None, None);
            if end == b"-->" {
                at += 3;
            }
        }
        let mut goes_on = self.tag.take().is_some();
        let start = goes_on
            .then(|| self.open.last().map(|(_, indent)| *indent))
            .flatten();
        let start = start.unwrap_or(indent);
        // What a tag from the line above opens starts here.
        depth -= usize::from(goes_on && depth > 0);
        while at < line.len() {
            if goes_on {
                // The words of a tag, up to its end.
                match line[at] {
                    mark @ (b'"' | b'\'') => {
                        at += string_end(&line[at + 1..], &[mark]).map_or(line.len(), |end| end + 1)
                    }
                    b'>' => {
                        goes_on = false;
                        let alone = at > 0 && line[at - 1] == b'/';
                        at += 1;
                        let ends = |(name, _): &(Vec<u8>, isize)| {
                            alone || self.loose && has_word(ALONE, name)
                        };
                        if self.open.last().is_some_and(ends) {
                            self.open.pop();
                            depth = depth.min(self.open.len());
                            continue;
                        }
                        let kind: Option<(&[u8], &[u8])> = match self.open.last() {
                            Some((name, _)) if self.loose => match &name[..] {
                                b"script" => Some((b"</script", b"javascript")),
                                b"style" => Some((b"</style", b"css")),
                                b"pre" => Some((b"</pre", b"")),
                                b"textarea" => Some((b"</textarea", b"")),
                                _ => None,
                            },
                            _ => None,
                        };
                        if let Some((end, kind)) = kind {
                            if find(&line[at..].to_ascii_lowercase(), end).is_none() {
                                self.within = Some(end);
                                let inner = start + self.shift;
                                let code = Blocks::new(kind, self.columns, self.shift);
                                self.code = code.map(|mut code| {
                                    code.top().next = inner;
                                    Box::new(code)
                                });
                                break;
                            }
                        }
                    }
                    _ => at += 1,
                }
                continue;
            }
            let rest = &line[at..];
            if rest.starts_with(b"<!--") {
                match find(rest, b"-->") {
                    Some(end) => at += end + 3,
                    None => {
                        self.within = Some(b"-->");
                        break;
                    }
                }
            } else if let Some(name) = rest.strip_prefix(b"</") {
                let name = tag(name);
                if let Some(found) = self.open.iter().rposition(|(other, _)| *other == name) {
                    if found < depth {
                        (depth, level) = (found, Some(self.open[found].1));
                    }
                    self.open.truncate(found);
                }
                at += find(rest, b">").map_or(rest.len(), |end| end + 1);
            } else if rest[0] == b'<' && rest.get(1).is_some_and(u8::is_ascii_alphabetic) {
                let name = tag(&rest[1..]);
                at += 1 + name.len();
                self.open.push((name, start));
                goes_on = true;
                let words = line[at..].trim_ascii_start();
                self.tag = Some(match words.is_empty() {
                    true => start + 2 * self.shift,
                    false => self.columns.width(&line[..line.len() - words.len()]) as isize,
                });
            } else {
                at += 1;
            }
        }
        if !goes_on {
            self.tag = None;
        } else if self.tag.is_none() {
            self.tag = Some(indent);
        }
        let new = self.open.get(depth..).unwrap_or_default();
        let deeper = |(name, _): &(Vec<u8>, isize)| !self.loose || !has_word(LEVEL, name);
        self.next = match new.iter().any(deeper) {
            true => start + self.shift,
            false => level.unwrap_or(start),
        };
    }

    fn indent(&self, text: &[u8]) -> Option<isize> {
        if let Some(name) = text.strip_prefix(b"</") {
            let name = tag(name);
            let mut open = self.open.iter().rev();
            if let Some((_, indent)) = open.find(|(other, _)| *other == name) {
                return Some(*indent);
            }
        }
        if self.within.is_some() {
            return self.code.as_ref().and_then(|code| code.indent(text));
        }
        Some(self.tag.unwrap_or(self.next))
    }
}
