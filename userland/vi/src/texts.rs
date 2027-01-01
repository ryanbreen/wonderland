//! Texts within code whose blanks are data: strings that go on in the next line, texts up to a
//! line with a word, and comments in brackets. A line that starts within one keeps its blanks,
//! whatever the language is. Each language only says how its texts start and end.
use bu_lines::interrupted;
use std::borrow::Cow;

/// As for colors: a longer line stays as it is. What it opens and closes still counts.
pub(crate) const LONGEST: usize = 10_000;
/// How many parts of a line are read between two looks for a Ctrl-C.
pub(crate) const PARTS: usize = 1024;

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
/// Whether a backslash takes a mark after it in the strings of SQL, as in some dialects, where
/// it is a character in others: if only so the strings of a line end with it. `open` says that
/// the line starts within one.
pub(crate) fn takes_marks(line: &[u8], mark: u8, open: bool) -> bool {
    let (mut all, mut others, mut slash) = (open, open, false);
    for &b in line {
        all ^= b == mark;
        others ^= b == mark && !slash;
        slash = b == b'\\' && !slash;
    }
    all && !others
}
/// Whether a backslash takes the end of a line.
fn continues(line: &[u8]) -> bool {
    line.iter().rev().take_while(|b| **b == b'\\').count() % 2 == 1
}
/// A name of letters, and how long it is.
fn name(text: &[u8]) -> usize {
    text.iter().take_while(|b| letter(b)).count()
}

/// How a text starts and ends in a language.
#[derive(Clone, Copy)]
pub(crate) enum Text {
    /// A comment between two marks, and one that can have others in it.
    Comment(&'static str, &'static str),
    Nested(&'static str, &'static str),
    /// A string between two equal marks. A backslash takes the character after it, or is one of
    /// its characters. One that ends with more of its marks has them too.
    String(&'static str),
    Raw(&'static str),
    /// A string between two other marks.
    Between(&'static str, &'static str),
    /// Brackets with as many = between them, [==[ and ]==]. After a mark it is a comment.
    Brackets(&'static str),
    /// PostgreSQL's $$ and $NAME$.
    Dollars,
    /// A template of JavaScript, whose ${...} can have others.
    Template,
    /// r#"..."# of Rust, and #"""..."""# of Swift.
    Hashes,
    /// R"NAME(...)NAME" of C++, and @"..." of C#.
    Named,
    Verbatim,
    /// The rest of the line.
    Rest(&'static str),
}

enum End {
    Mark {
        mark: Vec<u8>,
        escapes: bool,
        /// More of the same marks belong to the string.
        more: bool,
    },
    Nested {
        start: Vec<u8>,
        end: Vec<u8>,
        escapes: bool,
        depth: usize,
    },
    /// The marks that are open: a template, or a bracket in one.
    Template(Vec<u8>),
    Line,
}

/// A text that is open.
pub(crate) struct Open {
    end: End,
    pub comment: bool,
    /// It ends with its line, unless a backslash is last in that.
    short: bool,
}

impl Open {
    fn new(end: End) -> Self {
        Self {
            end,
            comment: false,
            short: false,
        }
    }
    pub(crate) fn mark(mark: &[u8], escapes: bool) -> Self {
        Self::new(End::Mark {
            mark: mark.to_vec(),
            escapes,
            more: false,
        })
    }
    /// A string that ends with its line.
    pub(crate) fn short(mark: u8) -> Self {
        Self {
            short: true,
            ..Self::mark(&[mark], true)
        }
    }
    /// A text between two marks that can have both in it.
    pub(crate) fn between(start: &[u8], end: &[u8], escapes: bool) -> Self {
        Self::new(End::Nested {
            start: start.to_vec(),
            end: end.to_vec(),
            escapes,
            depth: 1,
        })
    }
    /// Whether it ends with a mark.
    pub(crate) fn is(&self, wanted: u8) -> bool {
        matches!(&self.end, End::Mark { mark, .. } if mark[..] == [wanted])
    }
    /// Whether a backslash takes the character after it.
    pub(crate) fn escapes(&self) -> bool {
        matches!(self.end, End::Mark { escapes: true, .. })
    }
    /// For the strings of SQL, in which this can be another one in the next line.
    pub(crate) fn set_escapes(&mut self, slashes: [bool; 2]) {
        if let End::Mark { mark, escapes, .. } = &mut self.end {
            match mark[..] {
                [b'\''] => *escapes = slashes[0],
                [b'"'] => *escapes = slashes[1],
                _ => {}
            }
        }
    }
    /// Whether it goes on after a line in which it does not end.
    pub(crate) fn goes_on(&self, line: &[u8]) -> bool {
        // In Lua \z takes the end of a line too.
        !self.short || continues(line) || line.ends_with(b"\\z")
    }
    /// Where it ends in the rest of a line.
    pub(crate) fn end(&mut self, rest: &[u8]) -> Option<usize> {
        match &mut self.end {
            End::Line => Some(rest.len()),
            End::Mark {
                mark,
                escapes,
                more,
            } => {
                let end = match escapes {
                    true => string_end(rest, mark)?,
                    false => rest.windows(mark.len()).position(|part| part == *mark)? + mark.len(),
                };
                let others = rest[end..].iter().take(2);
                let others = others.take_while(|b| **b == mark[0]).count();
                Some(end + if *more { others } else { 0 })
            }
            End::Nested {
                start,
                end,
                escapes,
                depth,
            } => {
                let mut at = 0;
                while at < rest.len() {
                    if rest[at..].starts_with(end) {
                        at += end.len();
                        *depth -= 1;
                        if *depth == 0 {
                            return Some(at);
                        }
                    } else if rest[at..].starts_with(start) {
                        at += start.len();
                        *depth += 1;
                    } else {
                        at += 1 + usize::from(*escapes && rest[at] == b'\\');
                    }
                }
                None
            }
            End::Template(open) => {
                let mut at = 0;
                while let Some(&b) = rest.get(at) {
                    at += 1;
                    match (open.last(), b) {
                        (_, b'\\') => at += 1,
                        (Some(b'`'), b'`') | (Some(b'{'), b'}') => {
                            open.pop();
                        }
                        (Some(b'`'), b'$') if rest.get(at) == Some(&b'{') => {
                            at += 1;
                            open.push(b'{');
                        }
                        (Some(b'{'), b'{' | b'`') => open.push(b),
                        (Some(b'{'), b'"' | b'\'') => {
                            let near = &rest[at..rest.len().min(at + LONGEST)];
                            at += string_end(near, &[b]).unwrap_or(0);
                        }
                        _ => {}
                    }
                    if open.is_empty() {
                        return Some(at);
                    }
                }
                None
            }
        }
    }
}

impl Text {
    /// The text that starts at a place in a line, and how long its mark is there.
    pub(crate) fn start(self, line: &[u8], at: usize) -> Option<(usize, Open)> {
        let rest = &line[at..];
        let before = at.checked_sub(1).map(|at| line[at]);
        let joined = before.is_some_and(|b| letter(&b));
        let comment = |open| Open {
            comment: true,
            ..open
        };
        let marked = |mark: &[u8], escapes, more| {
            Open::new(End::Mark {
                mark: mark.to_vec(),
                escapes,
                more,
            })
        };
        let signs = |from: usize, sign: u8| {
            let rest = rest.get(from..).unwrap_or_default();
            from + rest.iter().take_while(|b| **b == sign).count()
        };
        // Most places have none.
        let starts = |mark: &str| rest.starts_with(mark.as_bytes()).then_some(mark.len());
        match self {
            Self::Comment(start, end) => {
                Some((starts(start)?, comment(Open::mark(end.as_bytes(), false))))
            }
            Self::Nested(start, end) => {
                let open = Open::between(start.as_bytes(), end.as_bytes(), false);
                Some((starts(start)?, comment(open)))
            }
            Self::String(mark) => {
                let more = mark.len() == 3;
                Some((starts(mark)?, marked(mark.as_bytes(), true, more)))
            }
            Self::Raw(mark) => {
                let more = mark.len() == 3;
                Some((starts(mark)?, marked(mark.as_bytes(), false, more)))
            }
            Self::Between(start, end) => Some((starts(start)?, Open::mark(end.as_bytes(), false))),
            Self::Brackets(mark) => {
                let from = starts(mark)?;
                if rest.get(from) != Some(&b'[') {
                    return None;
                }
                let to = signs(from + 1, b'=');
                if rest.get(to) != Some(&b'[') {
                    return None;
                }
                let end = [b"]", &rest[from + 1..to], b"]"].concat();
                let open = Open::mark(&end, false);
                Some((to + 1, if from > 0 { comment(open) } else { open }))
            }
            Self::Dollars => {
                if rest[0] != b'$' || joined || rest.get(1).is_some_and(u8::is_ascii_digit) {
                    return None;
                }
                let to = 1 + name(&rest[1..]);
                let mark = rest.get(..=to).filter(|mark| mark[to] == b'$')?;
                Some((mark.len(), Open::mark(mark, false)))
            }
            Self::Template => Some((starts("`")?, Open::new(End::Template(vec![b'`'])))),
            Self::Hashes => {
                let from = match rest {
                    [b'#', ..] if !joined => 0,
                    [b'r', ..] if !joined => 1,
                    [b'b' | b'c', b'r', ..] if !joined => 2,
                    _ => return None,
                };
                let to = signs(from, b'#');
                let quotes = match signs(to, b'"') - to {
                    0 => return None,
                    3.. if from == 0 => 3,
                    _ => 1,
                };
                let end = [&rest[to..to + quotes], &rest[from..to]].concat();
                Some((to + quotes, Open::mark(&end, false)))
            }
            Self::Named => {
                let name = rest.strip_prefix(b"R\"")?;
                if joined && !matches!(before, Some(b'u' | b'U' | b'L' | b'8')) {
                    return None;
                }
                // C++ has names of up to 16 characters.
                let length = name.iter().take(17).position(|b| *b == b'(')?;
                let end = [b")", &name[..length], b"\""].concat();
                Some((length + 3, Open::mark(&end, false)))
            }
            Self::Verbatim => {
                let length = ["@\"", "@$\"", "$@\""].into_iter().find_map(starts)?;
                Some((length, Open::mark(b"\"", false)))
            }
            Self::Rest(mark) => {
                starts(mark)?;
                Some((rest.len(), Open::new(End::Line)))
            }
        }
    }
}

/// How the languages have their texts whose lines go by other rules: those of C, and of Lisp.
struct Others {
    kinds: &'static str,
    remark: &'static str,
    /// Strings that end with their line.
    quotes: &'static str,
    texts: &'static [Text],
}

const OTHERS: &[Others] = &[
    Others {
        kinds: "toml",
        remark: "#",
        quotes: "\"'",
        texts: &[Text::String("\"\"\""), Text::Raw("'''")],
    },
    Others {
        kinds: "cpp cuda arduino",
        remark: "//",
        quotes: "\"",
        texts: &[Text::Comment("/*", "*/"), Text::Named],
    },
    Others {
        kinds: "java",
        remark: "//",
        quotes: "\"",
        texts: &[Text::Comment("/*", "*/"), Text::String("\"\"\"")],
    },
    Others {
        kinds: "cs",
        remark: "//",
        quotes: "\"",
        texts: &[
            Text::Comment("/*", "*/"),
            Text::Raw("\"\"\""),
            Text::Verbatim,
        ],
    },
    Others {
        kinds: "lisp",
        remark: ";",
        quotes: "",
        texts: &[Text::Nested("#|", "|#"), Text::String("\"")],
    },
];

/// What the lines in front of a line leave open in a language whose indents come from elsewhere.
pub(crate) struct Texts {
    rules: &'static Others,
    open: Option<Open>,
}

impl Texts {
    pub(crate) fn new(kind: &[u8]) -> Option<Self> {
        let is = |name: &str| name.as_bytes() == kind;
        let mut all = OTHERS.iter();
        let rules = all.find(|other| other.kinds.split(' ').any(is))?;
        Some(Self { rules, open: None })
    }
    /// Whether the next line is a part of a text. The rules of C and Lisp have their own for
    /// comments.
    pub(crate) fn in_text(&self) -> bool {
        self.open.as_ref().is_some_and(|open| !open.comment)
    }
    /// Read the next line. Returns it as code, where "" stands for a text that other lines have
    /// too.
    pub(crate) fn read<'a>(&mut self, line: &'a [u8]) -> Cow<'a, [u8]> {
        let mut at = 0;
        let mut code = Cow::Borrowed(line);
        if let Some(mut open) = self.open.take() {
            let Some(end) = open.end(line) else {
                let text = !open.comment;
                self.open = Some(open);
                return if text { Cow::Borrowed(b"") } else { code };
            };
            at = end;
            if !open.comment {
                let blanks = line[..end].iter().take_while(|b| b" \t".contains(b));
                let blanks = &line[..blanks.count()];
                code = [blanks, b"\"\"", &line[end..]].concat().into();
            }
        }
        let mut parts = 0;
        while at < line.len() {
            parts += 1;
            if parts % PARTS == 0 && interrupted() {
                break;
            }
            let rest = &line[at..];
            if rest.starts_with(self.rules.remark.as_bytes()) {
                break;
            }
            let mut texts = self.rules.texts.iter();
            if let Some((length, mut open)) = texts.find_map(|text| text.start(line, at)) {
                match open.end(&rest[length..]) {
                    Some(end) => at += length + end,
                    None => {
                        if !open.comment {
                            let kept = code.len() - rest.len();
                            code = [&code[..kept], b"\"\""].concat().into();
                        }
                        self.open = Some(open);
                        break;
                    }
                }
                continue;
            }
            at += match rest {
                [b'\\', _, ..] => 2,
                [b'\'', b'\\', _, b'\'', ..] => 4,
                [b'\'', _, b'\'', ..] => 3,
                [b, ..] if self.rules.quotes.as_bytes().contains(b) => {
                    string_end(&rest[1..], &[*b]).map_or(1, |end| end + 1)
                }
                _ => 1,
            };
        }
        code
    }
}
