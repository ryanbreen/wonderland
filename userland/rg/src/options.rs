//! The command line and the settings file.
use super::color::Colors;
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Standard,
    Count,
    CountMatches,
    With,
    Without,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Case {
    Minded,
    Ignored,
    Smart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Default,
    Perl,
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Path,
    Modified,
    Accessed,
    Created,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    Never,
    Auto,
    Always,
    Ansi,
}

/// What a file with a NUL in it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Binary {
    Auto,
    /// Search it, and say only that it matches.
    Search,
    Text,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Encoding {
    Auto,
    None,
    Named(String),
}

#[derive(Debug, Clone)]
pub enum TypeChange {
    Take(String),
    Leave(String),
    Add(String),
    Clear(String),
}

#[derive(Debug, Clone)]
pub struct Options {
    pub patterns: Vec<Vec<u8>>,
    /// Files with patterns, and how many patterns were given before each.
    pub pattern_files: Vec<OsString>,
    pub mode: Mode,
    pub files: bool,
    pub type_list: bool,
    pub quiet: bool,
    pub case: Case,
    pub engine: Engine,
    pub fixed: bool,
    pub word: bool,
    pub line: bool,
    pub invert: bool,
    pub multiline: bool,
    pub dotall: bool,
    pub crlf: bool,
    pub null_data: bool,
    pub unicode: bool,
    pub stop: bool,
    pub binary: Binary,
    pub encoding: Encoding,
    pub zip: bool,
    pub pre: Option<OsString>,
    pub pre_globs: Vec<String>,
    pub most: Option<u64>,
    pub threads: usize,
    /// The lines before and after a match, which -A and -B say, and else -C.
    pub before: usize,
    pub after: usize,
    own: (Option<usize>, Option<usize>),
    pub passthru: bool,
    pub follow: bool,
    /// Globs, and whether each has no regard to case.
    pub globs: Vec<(String, bool)>,
    pub glob_icase: bool,
    pub hidden: bool,
    pub ignore_files: Vec<OsString>,
    pub ignore_icase: bool,
    pub depth: Option<usize>,
    pub size: Option<u64>,
    pub no_dot: bool,
    pub no_exclude: bool,
    pub no_files: bool,
    pub no_global: bool,
    pub no_parent: bool,
    pub no_vcs: bool,
    pub no_require_git: bool,
    pub no_ignore_messages: bool,
    pub no_messages: bool,
    pub one_system: bool,
    pub types: Vec<TypeChange>,
    pub unrestricted: usize,
    pub offsets: bool,
    pub color: When,
    pub colors: Colors,
    pub column: Option<bool>,
    pub separator: Option<Vec<u8>>,
    pub field_context: Vec<u8>,
    pub field_match: Vec<u8>,
    pub heading: Option<bool>,
    pub zero: bool,
    pub line_buffered: bool,
    pub numbers: Option<bool>,
    pub width: Option<usize>,
    pub preview: bool,
    pub null: bool,
    pub only: bool,
    pub path_separator: Option<u8>,
    pub replace: Option<Vec<u8>>,
    pub sort: Option<(Order, bool)>,
    pub trim: bool,
    pub vimgrep: bool,
    pub names: Option<bool>,
    pub stats: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            patterns: Vec::new(),
            pattern_files: Vec::new(),
            mode: Mode::Standard,
            files: false,
            type_list: false,
            quiet: false,
            case: Case::Minded,
            engine: Engine::Default,
            fixed: false,
            word: false,
            line: false,
            invert: false,
            multiline: false,
            dotall: false,
            crlf: false,
            null_data: false,
            unicode: true,
            stop: false,
            binary: Binary::Auto,
            encoding: Encoding::Auto,
            zip: false,
            pre: None,
            pre_globs: Vec::new(),
            most: None,
            threads: 0,
            before: 0,
            after: 0,
            own: (None, None),
            passthru: false,
            follow: false,
            globs: Vec::new(),
            glob_icase: false,
            hidden: false,
            ignore_files: Vec::new(),
            ignore_icase: false,
            depth: None,
            size: None,
            no_dot: false,
            no_exclude: false,
            no_files: false,
            no_global: false,
            no_parent: false,
            no_vcs: false,
            no_require_git: false,
            no_ignore_messages: false,
            no_messages: false,
            one_system: false,
            types: Vec::new(),
            unrestricted: 0,
            offsets: false,
            color: When::Auto,
            colors: Colors::default(),
            column: None,
            separator: Some(b"--".to_vec()),
            field_context: b"-".to_vec(),
            field_match: b":".to_vec(),
            heading: None,
            zero: false,
            line_buffered: false,
            numbers: None,
            width: None,
            preview: false,
            null: false,
            only: false,
            path_separator: None,
            replace: None,
            sort: None,
            trim: false,
            vimgrep: false,
            names: None,
            stats: false,
        }
    }
}

/// What to do besides a search.
pub enum Special {
    Help,
    Version,
    PerlVersion,
}

/// The letter, the name, what the flag is called in `apply`, and whether it takes a value.
const FLAGS: &[(char, &str, &str, bool)] = &[
    ('e', "regexp", "", true),
    ('f', "file", "", true),
    ('A', "after-context", "", true),
    ('B', "before-context", "", true),
    ('\0', "binary", "", false),
    ('\0', "no-binary", "", false),
    ('\0', "block-buffered", "", false),
    ('\0', "no-block-buffered", "", false),
    ('b', "byte-offset", "", false),
    ('\0', "no-byte-offset", "", false),
    ('s', "case-sensitive", "", false),
    ('\0', "color", "", true),
    ('\0', "colors", "", true),
    ('\0', "column", "", false),
    ('\0', "no-column", "", false),
    ('C', "context", "", true),
    ('\0', "context-separator", "", true),
    ('\0', "no-context-separator", "", false),
    ('c', "count", "", false),
    ('\0', "count-matches", "", false),
    ('\0', "crlf", "", false),
    ('\0', "no-crlf", "", false),
    ('\0', "dfa-size-limit", "", true),
    ('E', "encoding", "", true),
    ('\0', "no-encoding", "", false),
    ('\0', "engine", "", true),
    ('\0', "field-context-separator", "", true),
    ('\0', "field-match-separator", "", true),
    ('\0', "files", "", false),
    ('l', "files-with-matches", "", false),
    ('\0', "files-without-match", "", false),
    ('F', "fixed-strings", "", false),
    ('\0', "no-fixed-strings", "", false),
    ('L', "follow", "", false),
    ('\0', "no-follow", "", false),
    ('g', "glob", "", true),
    ('\0', "glob-case-insensitive", "", false),
    ('\0', "no-glob-case-insensitive", "", false),
    ('\0', "heading", "", false),
    ('\0', "no-heading", "", false),
    ('h', "help", "", false),
    ('.', "hidden", "", false),
    ('\0', "no-hidden", "", false),
    ('\0', "iglob", "", true),
    ('i', "ignore-case", "", false),
    ('\0', "ignore-file", "", true),
    ('\0', "ignore-file-case-insensitive", "", false),
    ('\0', "no-ignore-file-case-insensitive", "", false),
    ('\0', "include-zero", "", false),
    ('\0', "no-include-zero", "", false),
    ('v', "invert-match", "", false),
    ('\0', "no-invert-match", "", false),
    ('\0', "json", "", false),
    ('\0', "no-json", "", false),
    ('\0', "line-buffered", "", false),
    ('\0', "no-line-buffered", "", false),
    ('n', "line-number", "", false),
    ('N', "no-line-number", "", false),
    ('x', "line-regexp", "", false),
    ('M', "max-columns", "", true),
    ('\0', "max-columns-preview", "", false),
    ('\0', "no-max-columns-preview", "", false),
    ('m', "max-count", "", true),
    ('d', "max-depth", "", true),
    ('\0', "maxdepth", "max-depth", true),
    ('\0', "max-filesize", "", true),
    ('\0', "mmap", "", false),
    ('\0', "no-mmap", "", false),
    ('U', "multiline", "", false),
    ('\0', "no-multiline", "", false),
    ('\0', "multiline-dotall", "", false),
    ('\0', "no-multiline-dotall", "", false),
    ('\0', "no-config", "", false),
    ('\0', "no-ignore", "", false),
    ('\0', "ignore", "", false),
    ('\0', "no-ignore-dot", "", false),
    ('\0', "ignore-dot", "", false),
    ('\0', "no-ignore-exclude", "", false),
    ('\0', "ignore-exclude", "", false),
    ('\0', "no-ignore-files", "", false),
    ('\0', "ignore-files", "", false),
    ('\0', "no-ignore-global", "", false),
    ('\0', "ignore-global", "", false),
    ('\0', "no-ignore-messages", "", false),
    ('\0', "ignore-messages", "", false),
    ('\0', "no-ignore-parent", "", false),
    ('\0', "ignore-parent", "", false),
    ('\0', "no-ignore-vcs", "", false),
    ('\0', "ignore-vcs", "", false),
    ('\0', "no-messages", "", false),
    ('\0', "messages", "", false),
    ('\0', "no-require-git", "", false),
    ('\0', "require-git", "", false),
    ('\0', "no-unicode", "", false),
    ('\0', "unicode", "", false),
    ('0', "null", "", false),
    ('\0', "null-data", "", false),
    ('\0', "one-file-system", "", false),
    ('\0', "no-one-file-system", "", false),
    ('o', "only-matching", "", false),
    ('\0', "path-separator", "", true),
    ('\0', "passthru", "", false),
    ('\0', "passthrough", "passthru", false),
    ('P', "pcre2", "", false),
    ('\0', "no-pcre2", "", false),
    ('\0', "auto-hybrid-regex", "", false),
    ('\0', "no-auto-hybrid-regex", "", false),
    ('\0', "pcre2-version", "", false),
    ('\0', "pre", "", true),
    ('\0', "no-pre", "", false),
    ('\0', "pre-glob", "", true),
    ('p', "pretty", "", false),
    ('q', "quiet", "", false),
    ('\0', "regex-size-limit", "", true),
    ('r', "replace", "", true),
    ('z', "search-zip", "", false),
    ('\0', "no-search-zip", "", false),
    ('S', "smart-case", "", false),
    ('\0', "sort", "", true),
    ('\0', "sortr", "", true),
    ('\0', "sort-files", "", false),
    ('\0', "no-sort-files", "", false),
    ('\0', "stats", "", false),
    ('\0', "no-stats", "", false),
    ('\0', "stop-on-nonmatch", "", false),
    ('a', "text", "", false),
    ('\0', "no-text", "", false),
    ('j', "threads", "", true),
    ('\0', "trim", "", false),
    ('\0', "no-trim", "", false),
    ('t', "type", "", true),
    ('T', "type-not", "", true),
    ('\0', "type-add", "", true),
    ('\0', "type-clear", "", true),
    ('\0', "type-list", "", false),
    ('u', "unrestricted", "", false),
    ('V', "version", "", false),
    ('\0', "vimgrep", "", false),
    ('H', "with-filename", "", false),
    ('I', "no-filename", "", false),
    ('w', "word-regexp", "", false),
];

/// Flags of the original that are refused, so that nobody takes them for done.
const REFUSED: &[(&str, bool)] = &[
    ("debug", false),
    ("trace", false),
    ("generate", true),
    ("hostname-bin", true),
    ("hyperlink-format", true),
    ("no-pcre2-unicode", false),
    ("pcre2-unicode", false),
];

/// What a size such as 10K is in bytes.
fn size(text: &str) -> Result<u64, String> {
    let (digits, shift) = match text.chars().last() {
        Some('K') => (&text[..text.len() - 1], 10),
        Some('M') => (&text[..text.len() - 1], 20),
        Some('G') => (&text[..text.len() - 1], 30),
        _ => (text, 0),
    };
    let plain = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    let number = digits.parse::<u64>().ok().filter(|_| plain);
    number.and_then(|n| n.checked_mul(1 << shift)).ok_or_else(|| {
        format!(
            "invalid size: invalid format for size '{text}', which should be a non-empty \
             sequence of digits followed by an optional 'K', 'M' or 'G' suffix"
        )
    })
}

fn number<T: std::str::FromStr<Err = std::num::ParseIntError>>(text: &str) -> Result<T, String> {
    let read = text.parse::<T>();
    read.map_err(|error| format!("value is not a valid number: {error}"))
}

/// TEXT with \t, \n, \r, \0, \\, and \xFF for what they stand for.
fn unescape(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        if b != b'\\' {
            out.push(b);
            continue;
        }
        let byte = match rest.first() {
            Some(b't') => b'\t',
            Some(b'n') => b'\n',
            Some(b'r') => b'\r',
            Some(b'0') => 0,
            Some(b'\\') => b'\\',
            Some(b'x') => {
                let digits = rest.get(1..3).and_then(|d| std::str::from_utf8(d).ok());
                let digits = digits.filter(|d| d.bytes().all(|b| b.is_ascii_hexdigit()));
                match digits.and_then(|d| u8::from_str_radix(d, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        rest = &rest[3..];
                    }
                    None => out.push(b),
                }
                continue;
            }
            _ => {
                out.push(b);
                continue;
            }
        };
        out.push(byte);
        rest = &rest[1..];
    }
    out
}

/// How many letters to change, take out, or put in to make A of B.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, &y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (corner + usize::from(x != y)).min(above + 1).min(row[j] + 1);
            corner = above;
        }
    }
    row[b.len()]
}

fn unknown(name: &str) -> String {
    let mut near: Vec<&str> = Vec::new();
    for flag in FLAGS {
        let most = name.len().max(flag.1.len()) / 4;
        let holds = name.len() > 4 && flag.1.contains(name);
        if distance(name, flag.1) <= most.min(3) || holds {
            near.push(flag.1);
        }
    }
    let mut text = format!("unrecognized flag --{name}");
    if !near.is_empty() {
        let near: Vec<String> = near.iter().map(|name| format!("--{name}")).collect();
        text += &format!("\n\nsimilar flags that are available: {}", near.join(", "));
    }
    text
}

impl Options {
    /// Read ARGS. The words that are no flags go to WORDS.
    pub fn read(
        &mut self,
        args: Vec<OsString>,
        words: &mut Vec<OsString>,
    ) -> Result<Option<Special>, String> {
        let mut special = None;
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let bytes = arg.as_bytes();
            if bytes == b"--" {
                words.extend(args.by_ref());
                break;
            }
            if let Some(long) = bytes.strip_prefix(b"--") {
                let (name, mut value) = match long.iter().position(|&b| b == b'=') {
                    Some(at) => (&long[..at], Some(long[at + 1..].to_vec())),
                    None => (long, None),
                };
                let name = String::from_utf8_lossy(name).into_owned();
                if let Some(flag) = REFUSED.iter().find(|flag| flag.0 == name) {
                    return Err(format!("the option --{} is not supported", flag.0));
                }
                let Some(flag) = FLAGS.iter().find(|flag| flag.1 == name) else {
                    return Err(unknown(&name));
                };
                let shown = format!("--{name}");
                if flag.3 && value.is_none() {
                    value = args.next().map(OsString::into_vec);
                    if value.is_none() {
                        return Err(format!(
                            "missing value for flag {shown}: missing argument for option '{shown}'"
                        ));
                    }
                }
                if let Some(value) = value.as_ref().filter(|_| !flag.3) {
                    let value = String::from_utf8_lossy(value);
                    return Err(format!(
                        "invalid CLI arguments: unexpected argument for option '{shown}': \
                         \"{value}\""
                    ));
                }
                let found = self.apply(flag, &shown, value.unwrap_or_default())?;
                special = special.or(found);
                continue;
            }
            if bytes.len() < 2 || bytes[0] != b'-' {
                words.push(arg);
                continue;
            }
            let mut at = 1;
            while at < bytes.len() {
                let letter = char::from(bytes[at]);
                at += 1;
                let shown = format!("-{letter}");
                let Some(flag) = FLAGS.iter().find(|flag| flag.0 == letter && letter != '\0')
                else {
                    return Err(format!("unrecognized flag {shown}"));
                };
                let mut value = Vec::new();
                if flag.3 {
                    let rest = &bytes[at..];
                    at = bytes.len();
                    if rest.is_empty() {
                        let next = args.next().map(OsString::into_vec);
                        value = next.ok_or_else(|| {
                            format!(
                                "missing value for flag {shown}: missing argument for option \
                                 '{shown}'"
                            )
                        })?;
                    } else {
                        value = rest.strip_prefix(b"=").unwrap_or(rest).to_vec();
                    }
                }
                let found = self.apply(flag, &shown, value)?;
                special = special.or(found);
            }
        }
        self.before = self.own.0.unwrap_or(self.before);
        self.after = self.own.1.unwrap_or(self.after);
        Ok(special)
    }

    /// The last flag that says what to do counts.
    fn mode(&mut self, mode: Mode) {
        self.mode = mode;
        (self.files, self.type_list) = (false, false);
    }

    fn apply(
        &mut self,
        flag: &(char, &str, &str, bool),
        shown: &str,
        value: Vec<u8>,
    ) -> Result<Option<Special>, String> {
        let wrong = |error: String| format!("error parsing flag {shown}: {error}");
        let text = || {
            let text = std::str::from_utf8(&value);
            text.map(str::to_string)
                .map_err(|_| wrong("value is not valid UTF-8".into()))
        };
        let name = if flag.2.is_empty() { flag.1 } else { flag.2 };
        match name {
            "regexp" => self.patterns.push(value),
            "file" => self.pattern_files.push(OsString::from_vec(value)),
            "after-context" => {
                self.own.1 = Some(number(&text()?).map_err(wrong)?);
                self.passthru = false;
            }
            "before-context" => {
                self.own.0 = Some(number(&text()?).map_err(wrong)?);
                self.passthru = false;
            }
            "context" => self.context(number(&text()?).map_err(wrong)?),
            "binary" => self.binary = Binary::Search,
            "no-binary" | "no-text" => self.binary = Binary::Auto,
            "text" => self.binary = Binary::Text,
            "block-buffered" | "no-block-buffered" | "no-line-buffered" => {
                self.line_buffered = false;
            }
            "line-buffered" => self.line_buffered = true,
            "byte-offset" => self.offsets = true,
            "no-byte-offset" => self.offsets = false,
            "case-sensitive" => self.case = Case::Minded,
            "ignore-case" => self.case = Case::Ignored,
            "smart-case" => self.case = Case::Smart,
            "color" => {
                self.color = match &text()?[..] {
                    "never" => When::Never,
                    "auto" => When::Auto,
                    "always" => When::Always,
                    "ansi" => When::Ansi,
                    other => return Err(wrong(format!("choice '{other}' is unrecognized"))),
                }
            }
            "colors" => self.colors.change(&text()?).map_err(wrong)?,
            "column" => self.column = Some(true),
            "no-column" => self.column = Some(false),
            "context-separator" => self.separator = Some(unescape(&value)),
            "no-context-separator" => self.separator = None,
            "field-context-separator" => self.field_context = unescape(&value),
            "field-match-separator" => self.field_match = unescape(&value),
            "count" => self.mode(Mode::Count),
            "count-matches" => self.mode(Mode::CountMatches),
            "files-with-matches" => self.mode(Mode::With),
            "files-without-match" => self.mode(Mode::Without),
            "json" => self.mode(Mode::Json),
            "no-json" if self.mode == Mode::Json => self.mode = Mode::Standard,
            "no-json" => {}
            "crlf" => (self.crlf, self.null_data) = (true, false),
            "no-crlf" => self.crlf = false,
            // The search has bounds of its own.
            "dfa-size-limit" | "regex-size-limit" => {
                size(&text()?).map_err(wrong)?;
            }
            "encoding" => {
                let name = text()?;
                self.encoding = match &name.to_ascii_lowercase()[..] {
                    "auto" => Encoding::Auto,
                    "none" => Encoding::None,
                    _ if super::decode::known(&name).is_some() => Encoding::Named(name),
                    _ => {
                        let error = format!("grep config error: unknown encoding: {name}");
                        return Err(wrong(error));
                    }
                }
            }
            "no-encoding" => self.encoding = Encoding::Auto,
            "engine" => {
                self.engine = match &text()?[..] {
                    "default" => Engine::Default,
                    "pcre2" => Engine::Perl,
                    "auto" => Engine::Auto,
                    other => return Err(wrong(format!("unrecognized regex engine '{other}'"))),
                }
            }
            "pcre2" => self.engine = Engine::Perl,
            "auto-hybrid-regex" => self.engine = Engine::Auto,
            "no-pcre2" | "no-auto-hybrid-regex" => self.engine = Engine::Default,
            "files" => {
                self.mode(Mode::Standard);
                self.files = true;
            }
            "fixed-strings" => self.fixed = true,
            "no-fixed-strings" => self.fixed = false,
            "follow" => self.follow = true,
            "no-follow" => self.follow = false,
            "glob" => self.globs.push((text()?, false)),
            "iglob" => self.globs.push((text()?, true)),
            "glob-case-insensitive" => self.glob_icase = true,
            "no-glob-case-insensitive" => self.glob_icase = false,
            "heading" => self.heading = Some(true),
            "no-heading" => self.heading = Some(false),
            "help" => return Ok(Some(Special::Help)),
            "version" => return Ok(Some(Special::Version)),
            "pcre2-version" => return Ok(Some(Special::PerlVersion)),
            "hidden" => self.hidden = true,
            "no-hidden" => self.hidden = false,
            "ignore-file" => self.ignore_files.push(OsString::from_vec(value)),
            "ignore-file-case-insensitive" => self.ignore_icase = true,
            "no-ignore-file-case-insensitive" => self.ignore_icase = false,
            "include-zero" => self.zero = true,
            "no-include-zero" => self.zero = false,
            "invert-match" => self.invert = true,
            "no-invert-match" => self.invert = false,
            "line-number" => self.numbers = Some(true),
            "no-line-number" => self.numbers = Some(false),
            "line-regexp" => (self.line, self.word) = (true, false),
            "word-regexp" => (self.line, self.word) = (false, true),
            "max-columns" => {
                let most: usize = number(&text()?).map_err(wrong)?;
                self.width = Some(most).filter(|&most| most > 0);
            }
            "max-columns-preview" => self.preview = true,
            "no-max-columns-preview" => self.preview = false,
            "max-count" => self.most = Some(number(&text()?).map_err(wrong)?),
            "max-depth" => self.depth = Some(number(&text()?).map_err(wrong)?),
            "max-filesize" => self.size = Some(size(&text()?).map_err(wrong)?),
            "mmap" | "no-mmap" | "no-config" => {}
            "multiline" => (self.multiline, self.stop) = (true, false),
            "no-multiline" => self.multiline = false,
            "stop-on-nonmatch" => (self.multiline, self.stop) = (false, true),
            "multiline-dotall" => self.dotall = true,
            "no-multiline-dotall" => self.dotall = false,
            "no-ignore" | "ignore" => self.ignore(name == "no-ignore"),
            "no-ignore-dot" => self.no_dot = true,
            "ignore-dot" => self.no_dot = false,
            "no-ignore-exclude" => self.no_exclude = true,
            "ignore-exclude" => self.no_exclude = false,
            "no-ignore-files" => self.no_files = true,
            "ignore-files" => self.no_files = false,
            "no-ignore-global" => self.no_global = true,
            "ignore-global" => self.no_global = false,
            "no-ignore-messages" => self.no_ignore_messages = true,
            "ignore-messages" => self.no_ignore_messages = false,
            "no-ignore-parent" => self.no_parent = true,
            "ignore-parent" => self.no_parent = false,
            "no-ignore-vcs" => self.no_vcs = true,
            "ignore-vcs" => self.no_vcs = false,
            "no-messages" => self.no_messages = true,
            "messages" => self.no_messages = false,
            "no-require-git" => self.no_require_git = true,
            "require-git" => self.no_require_git = false,
            "no-unicode" => self.unicode = false,
            "unicode" => self.unicode = true,
            "null" => self.null = true,
            "null-data" => (self.crlf, self.null_data) = (false, true),
            "one-file-system" => self.one_system = true,
            "no-one-file-system" => self.one_system = false,
            "only-matching" => self.only = true,
            "path-separator" => {
                self.path_separator = match unescape(&value)[..] {
                    [] => None,
                    [one] => Some(one),
                    ref many => {
                        return Err(wrong(format!(
                            "A path separator must be exactly one byte, but the given separator \
                             is {} bytes: {}\nIn some shells on Windows '/' is automatically expanded. Use \
                             '//' instead.",
                            many.len(),
                            String::from_utf8_lossy(&value)
                        )))
                    }
                }
            }
            "passthru" => {
                self.passthru = true;
                (self.before, self.after) = (0, 0);
                self.own = (None, None);
            }
            "pre" => {
                self.pre = Some(OsString::from_vec(value)).filter(|pre| !pre.is_empty());
                self.zip &= self.pre.is_none();
            }
            "no-pre" => self.pre = None,
            "pre-glob" => self.pre_globs.push(text()?),
            "pretty" => {
                self.color = When::Always;
                (self.heading, self.numbers) = (Some(true), Some(true));
            }
            "quiet" => self.quiet = true,
            "replace" => self.replace = Some(value),
            "search-zip" => (self.zip, self.pre) = (true, None),
            "no-search-zip" => self.zip = false,
            "sort" | "sortr" => {
                let order = match &text()?[..] {
                    "none" => None,
                    "path" => Some(Order::Path),
                    "modified" => Some(Order::Modified),
                    "accessed" => Some(Order::Accessed),
                    "created" => Some(Order::Created),
                    other => return Err(wrong(format!("choice '{other}' is unrecognized"))),
                };
                self.sort = order.map(|order| (order, name == "sortr"));
            }
            "sort-files" => self.sort = Some((Order::Path, false)),
            "no-sort-files" => self.sort = None,
            "stats" => self.stats = true,
            "no-stats" => self.stats = false,
            "threads" => self.threads = number(&text()?).map_err(wrong)?,
            "trim" => self.trim = true,
            "no-trim" => self.trim = false,
            "type" => self.types.push(TypeChange::Take(text()?)),
            "type-not" => self.types.push(TypeChange::Leave(text()?)),
            "type-add" => self.types.push(TypeChange::Add(text()?)),
            "type-clear" => self.types.push(TypeChange::Clear(text()?)),
            "type-list" => {
                self.mode(Mode::Standard);
                self.type_list = true;
            }
            "unrestricted" => {
                self.unrestricted += 1;
                match self.unrestricted {
                    1 => self.ignore(true),
                    2 => self.hidden = true,
                    3 => self.binary = Binary::Search,
                    _ => {
                        let error = "flag can only be repeated up to 3 times";
                        return Err(wrong(error.into()));
                    }
                }
            }
            "vimgrep" => self.vimgrep = true,
            "with-filename" => self.names = Some(true),
            "no-filename" => self.names = Some(false),
            _ => return Err(format!("the option {shown} is not supported")),
        }
        Ok(None)
    }

    fn context(&mut self, lines: usize) {
        (self.before, self.after) = (lines, lines);
        self.passthru = false;
    }

    fn ignore(&mut self, no: bool) {
        self.no_dot = no;
        self.no_exclude = no;
        self.no_global = no;
        self.no_parent = no;
        self.no_vcs = no;
    }
}

/// The arguments in the file that RIPGREP_CONFIG_PATH names, one on each line.
pub fn settings(path: &OsStr) -> Result<Vec<OsString>, std::io::Error> {
    let text = std::fs::read(path)?;
    let lines = text.split(|&b| b == b'\n').map(<[u8]>::trim_ascii);
    let lines = lines.filter(|line| !line.is_empty() && !line.starts_with(b"#"));
    Ok(lines.map(|line| OsStr::from_bytes(line).to_owned()).collect())
}
