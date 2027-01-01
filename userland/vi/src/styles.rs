//! The indents of languages that are not like C, for the option indentexpr: those with brackets,
//! with words such as "then" and "end", Python, YAML, markup, makefiles, and Vim script. The rules are from what these
//! languages say about blocks, strings, and comments, and from what Debian's Vim was measured to
//! do with samples of our own.
//!
//! The lines above are read in order, and what they leave open says where the next line goes.
use crate::scripts::Script;
use bu_lines::{interrupted, Columns};
use std::borrow::Cow;

/// The most lines above that are read.
pub(crate) const FARTHEST: usize = 10_000;
/// How many parts of a line are read between two looks for a Ctrl-C.
const PARTS: usize = 1024;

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
/// Texts that go up to a line with their last word: <<EOF, or <<<EOF in PHP.
const HERE: u16 = 1 << 6;
/// Patterns between slashes.
const SLASHES: u16 = 1 << 7;
/// Blocks belong to the line where the statement started.
const WHOLE: u16 = 1 << 8;
/// Tags can be among the statements, and keep their indents.
const TAGS: u16 = 1 << 9;
const PYTHON: u16 = 1 << 10;
/// A statement ends with its line, unless that ends with a comma, an operator for two conditions,
/// or a backslash. Its next line goes below its second word, or below the first argument.
const LINES: u16 = 1 << 11;
/// A statement goes on until a semicolon, one line deeper.
const DEEPER: u16 = 1 << 12;
/// Words count only in front of a parenthesis, and in small and big letters.
const COMMANDS: u16 = 1 << 13;
const SQL: u16 = 1 << 14;

struct Style {
    kinds: &'static str,
    /// What starts a comment up to the end of the line, one mark after the other.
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
        has: KEEPS | CASES | HERE,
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
    Style {
        kinds: "awk",
        remark: "#",
        long: &[],
        quotes: "\"",
        has: HEADS | CASES | SLASHES | LINES | WHOLE,
        words: NO_WORDS,
    },
    Style {
        kinds: "nginx",
        remark: "#",
        long: &[],
        quotes: "\"'",
        has: DEEPER,
        words: NO_WORDS,
    },
    Style {
        kinds: "terraform",
        remark: "# //",
        long: &[C_COMMENT],
        quotes: "\"",
        has: HERE,
        words: NO_WORDS,
    },
    Style {
        kinds: "cmake",
        remark: "#",
        long: &[("\"", "\""), ("#[[", "]]"), ("[[", "]]"), ("[=[", "]=]")],
        quotes: "",
        has: COMMANDS,
        words: Words(
            "if elseif else foreach while function macro block",
            "",
            "elseif else",
            "endif endforeach endwhile endfunction endmacro endblock",
        ),
    },
    Style {
        kinds: "sql",
        remark: "--",
        long: &[C_COMMENT],
        quotes: "\"'",
        has: KEEPS | SQL,
        words: Words(
            "begin then else loop repeat exception",
            "",
            "elsif elseif else exception until",
            "end",
        ),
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
    let mut parts = text.windows(wanted.len());
    parts.position(|part| part.eq_ignore_ascii_case(wanted))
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

/// Whether a word is alone on a line below the one that is read. The second argument says that
/// tabs can be in front of it.
pub(crate) type Below<'a> = &'a dyn Fn(&[u8], bool) -> bool;

/// The rules for a line and those after it.
pub(crate) enum Reader {
    Blocks(Blocks),
    Yaml(Yaml),
    Markup(Markup),
    Make(Make),
    Script(Script),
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
                flow: Flow::default(),
                any: false,
                open: Vec::new(),
                nests: false,
                moved: 0,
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
            b"make" => Self::Make(Make {
                columns,
                shift,
                next: 0,
                after: None,
                below: false,
                rule: false,
                shell: 0,
                open: Vec::new(),
            }),
            b"vim" => Self::Script(Script::new(columns, shift)),
            _ => Self::Blocks(Blocks::new(kind, columns, shift)?),
        })
    }
    /// Read the next line. `was` is the column of its text before it got the indent that it has
    /// now, if it had another one.
    pub(crate) fn read(&mut self, line: &[u8], was: Option<usize>, below: Below) {
        let was = was.map(|was| was as isize);
        match self {
            Self::Blocks(blocks) => blocks.read(line, was, below),
            Self::Yaml(yaml) => yaml.read(line, was),
            Self::Markup(markup) => markup.read(line),
            Self::Make(make) => make.read(line),
            Self::Script(script) => script.read(line),
        }
    }
    /// How many blanks a line has in front that can change. In YAML a tab is text.
    pub(crate) fn blanks(&self, line: &[u8]) -> usize {
        let tabs = !matches!(self, Self::Yaml(_));
        let blank = |b: &&u8| **b == b' ' || tabs && **b == b'\t';
        line.iter().take_while(blank).count()
    }
    /// Whether the next line is a part of a text, where blanks count.
    pub(crate) fn in_text(&self) -> bool {
        match self {
            Self::Blocks(blocks) => blocks.in_text(),
            Self::Yaml(yaml) => yaml.text.is_some() || yaml.flow.quote != 0,
            Self::Markup(markup) => match &markup.code {
                Some(code) => code.in_text(),
                None => markup.within.is_some(),
            },
            Self::Make(_) => false,
            Self::Script(script) => script.in_text(),
        }
    }
    /// The indent for a line that comes next, or None if it keeps the one that it has.
    /// `typed` says that the line is new, and `text` what it has so far.
    pub(crate) fn indent(&self, text: &[u8], now: usize, typed: bool) -> Option<usize> {
        let (text, now) = (text.trim_ascii(), now as isize);
        let indent = match self {
            Self::Blocks(blocks) if blocks.has(PYTHON) => blocks.python(text, now, typed),
            Self::Blocks(blocks) => blocks.indent(text),
            Self::Yaml(yaml) if typed => yaml.indent(text, now),
            Self::Yaml(yaml) => yaml.move_to(text, now),
            Self::Markup(markup) => markup.indent(text),
            // A tab says what a line is, so those that are there keep theirs.
            Self::Make(make) if typed => Some(make.indent(text)),
            Self::Make(_) => None,
            Self::Script(script) => script.indent(text),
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
    /// It is in a calculation of the shell, where << starts no text, or can be in one.
    sum: bool,
    index: bool,
}

/// A text up to a line with a word.
struct Here {
    end: Vec<u8>,
    /// The blanks that can be in front of that word.
    blanks: &'static [u8],
    /// Code can come after it.
    goes_on: bool,
}

impl Here {
    /// Where the text ends in a line.
    fn end(&self, line: &[u8]) -> Option<usize> {
        let blanks = line.iter().take_while(|b| self.blanks.contains(b)).count();
        let rest = line[blanks..].strip_prefix(&self.end[..])?;
        let ends = rest.is_empty() || self.goes_on && !letter(&rest[0]);
        ends.then_some(line.len() - rest.len())
    }
    fn is_below(&self, below: Below) -> bool {
        below(&self.end, !self.blanks.is_empty())
    }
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
    /// In a shell: a backslash is one more character of that string, a command in that string
    /// can take a text, and all of this line was searched for such texts.
    raw: bool,
    expands: bool,
    searched: bool,
    /// The texts that come next.
    here: Vec<Here>,
    /// Where the blocks go that this line opens.
    line: isize,
    /// The last character of the code so far.
    tail: u8,
    /// Measured: Python goes back after some statements. Its statements that are around the
    /// next line or in front of it, with the indents that they had and have, and their first
    /// words.
    before: Vec<(isize, isize, Vec<u8>)>,
    /// The last line was one of tags.
    tags: bool,
    /// Where the second word of this statement is.
    second: isize,
    /// The last word was an end, which a word such as "loop" can follow.
    ended: bool,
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
            aligns: kind.starts_with(b"typescript") || kind == b"awk",
            columns,
            shift,
            row: 0,
            frames: Vec::new(),
            inside: None,
            raw: false,
            expands: false,
            searched: false,
            here: Vec::new(),
            line: 0,
            tail: b';',
            before: Vec::new(),
            tags: false,
            second: 0,
            ended: false,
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
            sum: false,
            index: false,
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

    /// A word as the lists of words have it.
    fn named<'a>(&self, name: &'a [u8]) -> Cow<'a, [u8]> {
        match self.has(COMMANDS | SQL) {
            true => name.to_ascii_lowercase().into(),
            false => name.into(),
        }
    }
    /// Which block a line ends, or a part of it, by its first bracket or word.
    fn closes(&self, text: &[u8]) -> Option<&Frame> {
        let close = match text.first()? {
            b @ (b')' | b']' | b'}') => *b,
            _ => {
                let name = &self.named(word(text))[..];
                let Words(_, _, parts, ends) = &self.style.words;
                let top = self.last();
                if self.has(SQL) && top.cases && matches!(name, b"when" | b"else") {
                    // Measured: a case is no deeper than its line.
                    return Some(top);
                }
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
        let ends: &[u8] = if self.has(SQL) { b";" } else { b";{}:," };
        let blocks: &[u8] = if self.has(SQL) { b" w" } else { b" }" };
        self.has(KEEPS | DEEPER)
            && top.used
            && !(self.has(SQL) && top.cases)
            && blocks.contains(&top.close)
            && !ends.contains(&self.tail)
    }
    /// Whether the first word closes a block, and does not only start another part of one.
    fn ends(&self, text: &[u8]) -> bool {
        has_word(self.style.words.3, &self.named(word(text)))
    }

    fn indent(&self, text: &[u8]) -> Option<isize> {
        if let Some((_, comment)) = &self.inside {
            return comment
                .map(|col| col + 1)
                .filter(|_| text.starts_with(b"*"));
        }
        if !self.here.is_empty() {
            return None;
        }
        if let Some(frame) = self.closes(text) {
            let inner = self.has(SQL) && frame.cases && !self.ends(text);
            return Some(if inner { frame.text } else { frame.base });
        }
        let top = self.last();
        if self.has(LINES) && top.goes_on && top.close != b')' {
            return Some(self.second);
        }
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
            if self.has(DEEPER) {
                return Some(top.next + self.shift);
            }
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
    /// than any rule says. A line that is typed has no block yet, but one that has its place
    /// stays in the block that it belongs to.
    fn python(&self, text: &[u8], now: isize, typed: bool) -> Option<isize> {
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
        let opens = self.tail == b':';
        let mut same = self.before.iter().filter(|(was, ..)| *was == now);
        if let (false, Some((_, indent, _)), None) = (typed, same.next(), same.next()) {
            if !opens || self.before.last().is_some_and(|(was, ..)| now < *was) {
                return Some(*indent);
            }
        }
        let parents = match word(text) {
            b"else" => "if elif for while try except",
            b"elif" => "if elif",
            b"except" => "try except",
            b"finally" => "try except else",
            b"case" => "case",
            _ => "",
        };
        let (_, indent, last) = self.before.last()?;
        let mut around = self.before.iter().rev();
        let mut around = around
            .by_ref()
            .filter(|(.., first)| has_word(parents, first));
        if let Some((_, nearest, _)) = around.next() {
            // An else can belong to each of these, and one that is in place stays.
            let stays = now <= *nearest && around.any(|(_, indent, _)| *indent == now);
            return Some(if stays { now } else { *nearest });
        }
        if opens {
            return Some(indent + self.shift);
        }
        let ends = has_word("return raise break continue pass", last);
        let most = indent - if ends { self.shift } else { 0 };
        // The user has gone back already.
        (now > most && !(ends && now < *indent)).then_some(most)
    }

    fn in_text(&self) -> bool {
        !self.here.is_empty() || matches!(self.inside, Some((_, None)))
    }

    fn read(&mut self, line: &[u8], was: Option<isize>, below: Below) {
        self.row += 1;
        if let Some(here) = self.here.first() {
            if let Some(end) = here.end(line) {
                self.here.remove(0);
                if end < line.len() {
                    self.scan(line, end, false, below);
                }
            }
            return;
        }
        let blanks = line.iter().take_while(|b| b" \t".contains(b)).count();
        let mut at = blanks;
        self.searched = false;
        self.expands &= self.inside.is_some();
        if let Some((end, _)) = &self.inside {
            let found = match self.raw {
                true => find(line, end).map(|at| at + 1),
                false => string_end(line, end),
            };
            if self.has(SHELL) && !self.raw {
                self.search(line, found, below);
            }
            let Some(found) = found else {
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
            self.start(text, indent, was.unwrap_or(indent));
        }
        self.scan(line, at, at == blanks, below);
    }

    /// Look for the texts of a command within a string of the shell, whose end is known. Its
    /// quotation marks and those of the command can be the same, so this goes up to the end of
    /// the line, and counts only what ends in a line below.
    fn search(&mut self, rest: &[u8], end: Option<usize>, below: Below) {
        let string = &rest[..end.unwrap_or(rest.len())];
        self.expands |= string.contains(&b'`') || find(string, b"$(").is_some();
        if !self.expands || self.searched {
            return;
        }
        self.searched = true;
        let mut at = 0;
        while let Some(found) = find(&rest[at..], b"<<") {
            at += found + 2;
            if rest[at..].starts_with(b"<") {
                at += 1;
            } else if let Some((here, length)) = here_of_shell(&rest[at..]) {
                at += length;
                if here.is_below(below) {
                    self.here.push(here);
                }
            }
        }
    }

    /// Whether a comment is here that takes the rest of the line.
    fn remark(&self, text: &[u8], apart: bool) -> bool {
        let mut marks = self
            .style
            .remark
            .split_ascii_whitespace()
            .map(str::as_bytes);
        let long = self.style.long.iter();
        let mut long = long.filter(|(start, _)| text.starts_with(start.as_bytes()));
        // In a shell and the like # is one only after a blank.
        marks.any(|mark| text.starts_with(mark) && (apart || mark != b"#")) && long.next().is_none()
    }

    /// What the start of a line says.
    fn start(&mut self, text: &[u8], indent: isize, was: isize) {
        self.line = indent;
        self.tags = text.starts_with(b"<");
        if let Some(frame) = self.closes(text) {
            let inner = self.has(SQL) && frame.cases && !self.ends(text);
            self.line = if inner { frame.text } else { frame.base };
            return;
        }
        let goes_on = self.last().goes_on || self.last().header;
        if self.has(LINES) && !goes_on {
            let first = text.iter().take_while(|b| !b" \t".contains(b)).count();
            let blanks = text[first..]
                .iter()
                .take_while(|b| b" \t".contains(b))
                .count();
            self.second = match first + blanks < text.len() {
                true => indent + self.width(&text[..first + blanks]),
                false => indent + self.shift,
            };
        }
        if goes_on || self.joins(text) || self.unfinished() && text[0] != b'{' {
            if self.has(PYTHON) {
                self.top().back = Some(indent);
            } else if self.has(WHOLE) {
                self.line = self.last().next;
            }
            return;
        }
        if self.has(PYTHON) && self.last().close == b' ' {
            self.before.retain(|(_, other, _)| *other < indent);
            let first = word(text);
            let first = if first == b"async" {
                word(text[5..].trim_ascii_start())
            } else {
                first
            };
            self.before.push((was, indent, first.to_vec()));
            self.top().back = None;
        }
        let top = self.top();
        (top.next, top.used) = (indent, true);
    }

    fn scan(&mut self, line: &[u8], from: usize, fresh: bool, below: Below) {
        let mut at = from;
        // Whether a command, a statement, or a pattern can start here.
        let mut first = fresh;
        let mut head = Head::No;
        let mut leads: &[u8] = b"";
        // The column of a place in the line, for which it is read once.
        let (mut col, mut measured) = (0, 0);
        let mut parts = 0;
        // Where the last calculation of this line ends.
        let sums = line.windows(2).rposition(|marks| marks == b"))");
        let text = &line[from..];
        let case = self.is_case(text);
        let level = self.frames.len();
        let pattern = self.has(SHELL) && self.last().close == b'c' && self.last().cases;
        let pattern = pattern && fresh && word(text) != b"esac";
        if pattern {
            at += case_end(text);
            self.top().cases = false;
        }
        while at < line.len() {
            parts += 1;
            if parts % PARTS == 0 && interrupted() {
                return;
            }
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
                let comment = start.starts_with(['/', '#']) || start.starts_with("--");
                let shell = self.has(SHELL);
                self.raw = shell && rest[0] == b'\'' && (at == 0 || line[at - 1] != b'$');
                let found = match self.raw {
                    true => find(&rest[1..], b"'").map(|at| at + 1),
                    false => string_end(&rest[start.len()..], end.as_bytes()),
                };
                if shell && rest[0] == b'"' {
                    self.search(&rest[1..], found, below);
                }
                match found {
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
                let before = line[..at].trim_ascii_end();
                let words = [&b"case"[..], b"return", b"print"];
                let starts = b"=(,;:!&|?{}~[\n".contains(&self.tail)
                    || first
                    || self.tail == b'a' && words.iter().any(|word| before.ends_with(word));
                if let Some(end) = starts.then(|| pattern_end(&rest[1..])).flatten() {
                    at += end + 1;
                    (self.tail, first) = (b'"', false);
                    continue;
                }
            }
            if self.has(HERE) && rest.starts_with(b"<<") {
                let long = rest.starts_with(b"<<<");
                let found = match self.style.kinds {
                    "php" => long.then(|| here_of_php(&rest[3..])).flatten(),
                    // Measured: in a calculation it moves bits. Where it only may be in one, a
                    // text has its last line.
                    "sh zsh" if long || self.searched || self.last().sum => None,
                    "sh zsh" => here_of_shell(&rest[2..]).filter(|(here, _)| {
                        let number = here.end.first().is_some_and(u8::is_ascii_digit);
                        let sum = number || self.last().index || leads == b"let";
                        !sum || here.is_below(below)
                    }),
                    "terraform" => here_of_terraform(&rest[2..]),
                    _ => here_of_perl(&rest[2..]).filter(|_| apart),
                };
                let mark = if long { 3 } else { 2 };
                at += mark + found.as_ref().map_or(0, |(_, length)| *length);
                (self.tail, head, first) = (b'<', Head::No, false);
                if let Some((here, _)) = found {
                    self.here.push(here);
                    self.tail = b'"';
                }
                continue;
            }
            let name = word(rest);
            if name.is_empty() {
                match rest[0] {
                    open @ (b'(' | b'[' | b'{') => {
                        let after = rest[1..].trim_ascii_start();
                        let hangs = after.is_empty() || self.remark(after, true);
                        let to = line.len() - after.len();
                        col = self.columns.width_from(&line[measured..to], col);
                        measured = to;
                        let close = match open {
                            b'(' => b')',
                            b'[' => b']',
                            _ => b'}',
                        };
                        let before = at.checked_sub(1).map(|at| line[at]);
                        let index = match open {
                            b'(' => before == Some(b'('),
                            b'[' => before.is_some_and(|b| b == b'$' || letter(&b)),
                            _ => false,
                        };
                        let sum = open == b'(' && index && sums.is_some_and(|end| at < end);
                        let (sum, index) = (sum || self.last().sum, index || self.last().index);
                        self.open(close, hangs, col as isize);
                        (self.top().sum, self.top().index) = (sum, index);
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
        if self.has(SQL) {
            self.name_of_sql(&name.to_ascii_lowercase(), &rest[name.len()..]);
            return false;
        }
        let called = rest[name.len()..].trim_ascii_start().starts_with(b"(");
        if self.has(COMMANDS) && (!called || self.last().close == b')') {
            return false;
        }
        let name = &self.named(name)[..];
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

    /// The same in SQL, and in the languages for the functions of a database.
    fn name_of_sql(&mut self, name: &[u8], rest: &[u8]) {
        let Words(opens, _, parts, ends) = &self.style.words;
        let rest = rest.trim_ascii_start();
        if std::mem::take(&mut self.ended) && matches!(name, b"if" | b"loop" | b"case" | b"repeat")
        {
            return;
        }
        let last = rest.is_empty() || self.remark(rest, true);
        if self.last().cases && matches!(name, b"when" | b"then" | b"else") {
            // What a case has for it goes deeper, if that is not in the same line.
            let deeper = if name != b"when" && last {
                self.shift
            } else {
                0
            };
            let top = self.top();
            top.next = top.text + deeper;
            return;
        }
        if name == b"case" {
            self.open(b'w', true, self.line);
            let top = self.top();
            (top.cases, top.next) = (true, top.base);
            return;
        }
        // A transaction has no end of its own, and these are functions too.
        let begins =
            |word: &[u8]| rest.len() >= word.len() && rest[..word.len()].eq_ignore_ascii_case(word);
        let whole =
            name == b"begin" && (rest.starts_with(b";") || begins(b"tran") || begins(b"work"));
        if whole || name == b"repeat" && rest.starts_with(b"(") {
            return;
        }
        if has_word(parts, name) || has_word(ends, name) {
            self.close(b'w');
            self.ended = name == b"end";
        }
        if has_word(opens, name) {
            self.open(b'w', true, self.line + self.shift);
            self.top().cases = name == b"exception";
        }
    }

    /// What the line leaves for the next one.
    fn end(&mut self, head: bool, leads: &[u8]) {
        let (shift, tail) = (self.shift, self.tail);
        let goes_on = match () {
            () if self.has(SHELL) => b"|~".contains(&tail) || tail == b'&' && leads != b"wait",
            () if self.has(PYTHON) => tail == b'~',
            () if self.has(LINES) => b",&|~".contains(&tail) && self.last().close != b')',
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

/// The word that ends a text of the shell, whose quotation marks do not count, and the length
/// of what names it. POSIX.1-2024, Shell Command Language, 2.7.4.
fn here_of_shell(rest: &[u8]) -> Option<(Here, usize)> {
    let blanks: &[u8] = if rest.starts_with(b"-") { b"\t" } else { b"" };
    let mut at = blanks.len();
    at += rest[at..].iter().take_while(|b| b" \t".contains(b)).count();
    let (start, mut end) = (at, Vec::new());
    while let Some(&b) = rest.get(at).filter(|b| !b" \t;&|<>()".contains(b)) {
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
    let here = Here {
        end,
        blanks,
        goes_on: false,
    };
    (at > start).then_some((here, at))
}
/// A word that can be in quotation marks, and its length with them.
fn quoted(rest: &[u8]) -> Option<(&[u8], usize)> {
    match rest.first()? {
        mark @ (b'"' | b'\'') => {
            let length = rest[1..].iter().position(|b| b == mark)?;
            Some((&rest[1..=length], length + 2))
        }
        b'0'..=b'9' => None,
        _ => Some((word(rest), word(rest).len())).filter(|(name, _)| !name.is_empty()),
    }
}
/// The same for Perl's manual, perlop, <<EOF. A blank can only come before a quotation mark.
fn here_of_perl(rest: &[u8]) -> Option<(Here, usize)> {
    let deep = rest.starts_with(b"~");
    let mut at = usize::from(deep);
    let blanks = rest[at..].iter().take_while(|b| b" \t".contains(b));
    let blanks = blanks.count();
    if matches!(rest.get(at + blanks), Some(b'"' | b'\'')) {
        at += blanks;
    }
    let (end, length) = quoted(&rest[at..])?;
    let here = Here {
        end: end.to_vec(),
        blanks: if deep { b" \t" } else { b"" },
        goes_on: false,
    };
    Some((here, at + length))
}
/// Terraform's language, Strings and Templates: <<EOF and <<-EOF.
fn here_of_terraform(rest: &[u8]) -> Option<(Here, usize)> {
    let from = usize::from(rest.starts_with(b"-"));
    let end = word(&rest[from..]);
    let here = Here {
        end: end.to_vec(),
        blanks: b" \t",
        goes_on: false,
    };
    (!end.is_empty()).then_some((here, from + end.len()))
}
/// PHP's manual, Heredoc.
fn here_of_php(rest: &[u8]) -> Option<(Here, usize)> {
    let blanks = rest.iter().take_while(|b| b" \t".contains(b)).count();
    let (end, length) = quoted(&rest[blanks..])?;
    let here = Here {
        end: end.to_vec(),
        blanks: b" \t",
        goes_on: true,
    };
    Some((here, blanks + length))
}

/// Where the pattern of a case in the shell ends, after its parenthesis.
fn case_end(text: &[u8]) -> usize {
    let mut at = usize::from(text.starts_with(b"("));
    while at < text.len() {
        let mark = text[at];
        at += 1;
        match mark {
            b')' => return at,
            b'\\' => at += 1,
            b'\'' => at += find(&text[at..], b"'").map_or(0, |end| end + 1),
            b'"' => at += string_end(&text[at..], b"\"").unwrap_or(0),
            _ => {}
        }
    }
    text.len()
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
    /// The column of a key or a dash whose text is on the lines below, as it was and is, and
    /// whether it has one of them.
    text: Option<(isize, isize)>,
    body: bool,
    /// The columns of the lists that are open.
    lists: Vec<isize>,
    flow: Flow,
    /// A line was there, and the columns of the dashes and the keys that are around the next
    /// one, as they were and are. The last of them has no value yet, and the last line went so
    /// far. So each line stays in the block that it belongs to, whatever indent that gets.
    any: bool,
    open: Vec<(isize, isize)>,
    nests: bool,
    moved: isize,
}

/// Where a text in quotation marks ends whose rest this is. YAML 1.2.2, 7.3.
fn quote_end(rest: &[u8], mark: u8) -> Option<usize> {
    if mark == b'"' {
        return string_end(rest, b"\"");
    }
    let mut at = 0;
    loop {
        at += rest[at..].iter().position(|&b| b == mark)? + 1;
        if rest.get(at) != Some(&mark) {
            return Some(at);
        }
        at += 1;
    }
}
/// A list or a map in brackets, or a text in quotation marks, that can have more than one line:
/// how many brackets are open, and the mark.
#[derive(Default)]
pub(crate) struct Flow {
    depth: usize,
    quote: u8,
}

impl Flow {
    pub(crate) fn is_open(&self) -> bool {
        self.depth > 0 || self.quote != 0
    }
    /// Read a value, or the next line of one. Says where it ends, if it does.
    pub(crate) fn read(&mut self, text: &[u8]) -> Option<usize> {
        let (mut at, mut before) = (0, b' ');
        loop {
            if self.quote != 0 {
                at += quote_end(&text[at..], self.quote)?;
                (self.quote, before) = (0, b'"');
                if self.depth == 0 {
                    return Some(at);
                }
            }
            let b = *text.get(at)?;
            at += 1;
            match b {
                b'"' | b'\'' if b" \t[{,:".contains(&before) => self.quote = b,
                b'[' | b'{' => self.depth += 1,
                b']' | b'}' => {
                    self.depth = self.depth.saturating_sub(1);
                    if self.depth == 0 {
                        return Some(at);
                    }
                }
                b'#' if b" \t".contains(&before) => return None,
                _ => {}
            }
            before = b;
        }
    }
}

/// A value without a name for it, or its type, in front.
pub(crate) fn bare(mut value: &[u8]) -> &[u8] {
    while let Some(b'&' | b'!') = value.first() {
        let end = value.iter().position(|&b| b == b' ');
        value = value[end.unwrap_or(value.len())..].trim_ascii_start();
    }
    if value.starts_with(b"#") {
        return b"";
    }
    value
}

/// A value that is no text in quotation marks, without the comment after it.
pub(crate) fn plain(value: &[u8]) -> &[u8] {
    match find(value, b" #") {
        _ if value.starts_with(b"#") => b"",
        Some(at) => value[..at].trim_ascii_end(),
        None => value,
    }
}

/// Where the value after a key starts, if there is a key.
pub(crate) fn after_key(text: &[u8]) -> Option<usize> {
    let from = match text.first()? {
        mark @ (b'"' | b'\'') => quote_end(&text[1..], *mark)? + 1,
        b'[' | b'{' | b'#' => return None,
        _ => 0,
    };
    let rest = plain(&text[from..]);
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
    fn read(&mut self, line: &[u8], was: Option<isize>) {
        let blanks = line.iter().take_while(|&&b| b == b' ').count();
        let text = line[blanks..].trim_ascii_end();
        let indent = self.columns.width(&line[..blanks]) as isize;
        let was = was.unwrap_or(indent);
        if text.is_empty() {
            return;
        }
        if self.flow.is_open() {
            self.flow.read(text);
            return;
        }
        if self.text.is_some_and(|(parent, _)| was > parent) {
            self.body = true;
            return;
        }
        self.text = None;
        if text.starts_with(b"#") {
            return;
        }
        if matches!(text, b"---" | b"..." | [b'-', b'-', b'-', b' ', ..]) {
            // Another text starts.
            (self.line, self.key) = (0, 0);
            (self.keyed, self.opens, self.nests) = (false, false, false);
            self.lists.clear();
            self.open.clear();
            let folds = matches!(bare(text[3..].trim_ascii_start()), [b'|' | b'>', ..]);
            (self.text, self.body) = (folds.then_some((-1, -1)), false);
            return;
        }
        let at = dashes(text);
        self.lists.retain(|&column| column < indent);
        if at > 0 || text == b"-" {
            self.lists.push(indent);
        }
        (self.line, self.key) = (indent, indent + at as isize);
        let content = &text[at..];
        let value = after_key(content).map(|end| content[end..].trim_ascii());
        let value = value.map(|value| match bare(value) {
            [b'"' | b'\'' | b'[' | b'{', ..] => value,
            _ => plain(value),
        });
        self.keyed = value.is_some();
        // A name for the value, or its type, is no value.
        let named = |value: &[u8]| b"&!".contains(&value[0]) && !value.contains(&b' ');
        self.opens = value.is_some_and(|value| value.is_empty() || named(value));

        (self.any, self.moved) = (true, indent - was);
        self.open.retain(|(column, _)| *column < was);
        let ends = |at: &usize| *at == 0 || text[*at - 1] == b' ';
        let dashed = |at: &usize| text[*at] == b'-' && ends(at);
        let last = usize::from(content == b"-");
        let marks = (0..at + last).filter(dashed);
        let keyed = value.is_some() || content.starts_with(b"? ");
        let columns = marks.chain(keyed.then_some(at));
        let columns = columns.map(|at| (was + at as isize, indent + at as isize));
        self.open.extend(columns);
        let value = match value {
            Some(value) => bare(value),
            None if last > 0 => b"",
            None => bare(content),
        };
        self.nests = value.is_empty();
        let place = self.open.last().copied();
        let folds = matches!(value, [b'|' | b'>', ..]);
        (self.text, self.body) = (place.filter(|_| folds), false);
        if let [b'"' | b'\'' | b'[' | b'{', ..] = value {
            self.flow.read(value);
        }
    }

    /// The indent of a line that is typed.
    fn indent(&self, text: &[u8], now: isize) -> Option<isize> {
        if let Some((_, parent)) = self.text {
            if !self.body {
                return Some(parent + self.shift);
            }
            if now > parent {
                return None;
            }
        }
        if self.flow.is_open() {
            return None;
        }
        if self.opens {
            return Some(self.key + self.shift);
        }
        if text == b"-" || text.starts_with(b"- ") {
            let mut lists = self.lists.iter().rev();
            return lists.find(|&&column| column <= now).copied();
        }
        let goes = now > self.key || self.keyed && now == self.line;
        (goes && after_key(text).is_some()).then_some(self.key)
    }

    /// The indent of a line that is there already. What the indents say is what the file says:
    /// a line below a key without a value can belong to it, or come after it. Of lines of only
    /// blanks, those of a text come here.
    fn move_to(&self, text: &[u8], now: isize) -> Option<isize> {
        // Text, and what goes on from the line above, goes as far as that line went.
        let along = Some(now + self.moved);
        let within = self.text.is_some_and(|(parent, _)| now > parent);
        if within || text.is_empty() || self.flow.is_open() {
            return along;
        }
        let around = self.open.iter().rev().find(|(was, _)| *was <= now);
        let remark = text.starts_with(b"#");
        let Some(&(was, column)) = around else {
            let first = !self.any && after_key(text).is_some();
            return first.then_some(0);
        };
        let last = self.open.last() == around;
        match () {
            () if was == now => Some(column),
            () if last && self.nests => Some(column + self.shift),
            () if remark || !last => None,
            () => along,
        }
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
            let Some(found) = find(line, end) else {
                if let Some(code) = &mut self.code {
                    code.read(line, None, &|_, _| false);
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
        // Where the words of the last tag start, if they do in this line.
        let mut words = None;
        let mut parts = 0;
        while at < line.len() {
            parts += 1;
            if parts % PARTS == 0 && interrupted() {
                return;
            }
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
                            if find(&line[at..], end).is_none() {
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
                words = Some(line.len() - line[at..].trim_ascii_start().len());
            } else {
                at += 1;
            }
        }
        self.tag = goes_on.then(|| match words {
            None => indent,
            Some(at) if at == line.len() => start + 2 * self.shift,
            Some(at) => self.columns.width(&line[..at]) as isize,
        });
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

/// A makefile: recipes below a rule, lines between ifdef and endif, and lines that go on.
pub(crate) struct Make {
    columns: Columns,
    shift: isize,
    /// Where the next line goes.
    next: isize,
    /// Where the line goes after one that a backslash continues.
    after: Option<isize>,
    /// Whether a line with an indent came last, so that the next one can start a rule.
    below: bool,
    /// Whether a rule is open, so that a line with a tab is a part of its recipe.
    rule: bool,
    /// How many times if is open in the recipe.
    shell: usize,
    /// For each ifdef and its like that is open, how many were there.
    open: Vec<usize>,
}

/// Words of a shell that a command can follow.
const BEFORE: &str = "if then else elif while until do !";

/// What starts a part of a makefile that endif ends.
const OPENS: &str = "ifdef ifndef ifeq ifneq";

impl Make {
    fn read(&mut self, line: &[u8]) {
        let blanks = line.iter().take_while(|b| b" \t".contains(b)).count();
        let here = self.columns.width(&line[..blanks]) as isize;
        let text = &line[blanks..];
        let slashes = text.iter().rev().take_while(|&&b| b == b'\\').count();
        let goes_on = slashes % 2 == 1;
        let tab = line.starts_with(b"\t");
        if self.rule && (tab || self.after.is_some()) {
            self.shell = ifs(text, self.shell);
        }
        if let Some(after) = self.after {
            self.next = if goes_on { here } else { after };
            self.after = self.after.filter(|_| goes_on);
            self.below = !goes_on && after > 0;
            return;
        }
        let first = word(text);
        let opens = has_word(OPENS, first);
        if !(self.rule && tab || text.is_empty() || text[0] == b'#') {
            match first {
                _ if opens => self.open.push(self.shell),
                b"else" => self.shell = self.open.last().copied().unwrap_or(0),
                b"endif" => drop(self.open.pop()),
                _ => (self.rule, self.shell) = (is_rule(text), 0),
            }
        }
        let (below, longer) = match blanks == 0 && is_rule(text) {
            true => (self.shift, self.shift),
            false if opens || first == b"else" => (self.shift, here + 4),
            false => (here, here + if tab { self.shift } else { 4 }),
        };
        self.next = if goes_on { longer } else { below };
        self.after = goes_on.then_some(below);
        self.below = !goes_on && blanks > 0;
    }

    fn indent(&self, text: &[u8]) -> isize {
        let own = match word(text) {
            _ if self.after.is_some() => false,
            // A shell has an else too.
            b"else" => self
                .open
                .last()
                .is_some_and(|&outside| self.shell <= outside),
            b"endif" => !self.open.is_empty(),
            _ => {
                let starts = self.rule && (is_directive(text) || is_assignment(text));
                starts || (self.rule || self.below) && is_target(text)
            }
        };
        match own {
            true if self.rule || is_target(text) => 0,
            true => (self.next - self.shift).max(0),
            false => self.next,
        }
    }
}

/// How many times if is open after a line of a recipe, where a command can start.
fn ifs(text: &[u8], mut open: usize) -> usize {
    let mut starts = true;
    for word in text
        .split(|b| b" \t".contains(b))
        .filter(|word| !word.is_empty())
    {
        let name = match starts {
            true => &word[word.iter().take_while(|b| b"@-+(".contains(b)).count()..],
            false => b"",
        };
        let ends = name
            .iter()
            .position(|b| b";)&|".contains(b))
            .unwrap_or(name.len());
        match &name[..ends] {
            b"if" => open += 1,
            b"fi" => open = open.saturating_sub(1),
            _ => {}
        }
        starts =
            b";&|({".contains(&word[word.len() - 1]) || starts && has_word(BEFORE, &name[..ends]);
    }
    open
}

/// Whether a line starts with a word that make knows and a shell does not.
fn is_directive(text: &[u8]) -> bool {
    const ALONE: &str = "include sinclude -include define undefine override unexport vpath";
    let end = text.iter().position(|b| b" \t".contains(b));
    match end {
        Some(end) => has_word(OPENS, &text[..end]) || has_word(ALONE, &text[..end]),
        None => false,
    }
}

/// Whether a line sets a variable of make, in a way that is no command of a shell, as X=1 is.
fn is_assignment(text: &[u8]) -> bool {
    let Some(at) = text.iter().position(|&b| b == b'=') else {
        return false;
    };
    let before = &text[..at];
    let blank = |name: &[u8]| name.last().is_some_and(|b| b" \t".contains(b));
    let name = &before[..at
        - before
            .iter()
            .rev()
            .take_while(|b| b":?!+".contains(b))
            .count()];
    let sign = &before[name.len()..];
    let own = blank(name) || !sign.is_empty() && sign != b"+";
    own && text.get(at + 1) != Some(&b'=') && is_name(name)
}

/// Whether a text is one word, and not the start of a command with @ or its like.
fn is_name(text: &[u8]) -> bool {
    let text = text.trim_ascii_end();
    !text.is_empty() && !b"@-+".contains(&text[0]) && !text.iter().any(|b| b" \t".contains(b))
}

/// Whether a line starts with one target and a colon, and not with a command such as scp a:b,
/// or while : of a shell.
fn is_target(text: &[u8]) -> bool {
    let name = &text[..colon(text).unwrap_or(0)];
    is_name(name) && !has_word(BEFORE, name.trim_ascii_end())
}

/// Whether a line of a makefile has targets and a colon, which that of := is not.
fn is_rule(text: &[u8]) -> bool {
    colon(text).is_some_and(|at| {
        let colons = text[at..].iter().take_while(|&&b| b == b':').count();
        text.get(at + colons) != Some(&b'=')
    })
}

/// Where the first colon of a line of a makefile is, outside $(...), a comment, and the value
/// after =.
fn colon(text: &[u8]) -> Option<usize> {
    let mut deep = 0_usize;
    let mut at = 0;
    while at < text.len() {
        match text[at] {
            b'\\' => at += 1,
            b'(' | b'{' => deep += 1,
            b')' | b'}' => deep = deep.saturating_sub(1),
            b'#' | b'=' if deep == 0 => return None,
            b':' if deep == 0 => return Some(at),
            _ => {}
        }
        at += 1;
    }
    None
}
