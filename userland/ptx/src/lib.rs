//! Keyword-in-context indexes, following GNU coreutils §7.5.
#![forbid(unsafe_code)]
use bu_bytes::ByteSlice;
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use bu_regex::Regex;
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    io::{self, Read, Write},
    ops::Range,
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};
const DIAG: Diagnostics<'_> = Diagnostics("ptx");
const HELP: &str = "\
Usage: ptx [OPTION]... [FILE]...
       ptx -G [OPTION]... [INPUT [OUTPUT]]
Sort keywords and display each in its original context. Read - for stdin.
  -A, --auto-reference       show file and line number
  -r, --references           reserve the first field for a reference
  -G, --traditional          index whitespace fields by line and emit roff
  -W, --word-regexp=RE       select keywords with a regular expression
  -S, --sentence-regexp=RE   set the context boundary
  -f, --ignore-case          sort without case distinctions
  -w, --width=N              set the output width (72)
  -g, --gap-size=N           leave N spaces between fields (3)
  -F, --flag-truncation=STR  mark missing context with STR (default /)
  -R, --right-side-refs      put references after the context
  -O, --format=roff          generate roff macro calls
  -T, --format=tex           generate TeX macro calls
  -M, --macro-name=NAME      call NAME instead of xx
  -b, --break-file=FILE      end keywords at the characters in FILE
  -i, --ignore-file=FILE     leave out the keywords listed in FILE
  -o, --only-file=FILE       keep only the keywords listed in FILE
  -t, --typeset-mode         use a default width of 100
      --help                 show this guide
      --version              show the release
";
const OPTIONS: &[Spec] = &[
    Spec::new("auto-reference", Some('A'), Arg::Flag),
    Spec::new("references", Some('r'), Arg::Flag),
    Spec::new("traditional", Some('G'), Arg::Flag),
    Spec::new("word-regexp", Some('W'), Arg::Required),
    Spec::new("sentence-regexp", Some('S'), Arg::Required),
    Spec::new("ignore-case", Some('f'), Arg::Flag),
    Spec::new("width", Some('w'), Arg::Required),
    Spec::new("gap-size", Some('g'), Arg::Required),
    Spec::new("flag-truncation", Some('F'), Arg::Required),
    Spec::new("right-side-refs", Some('R'), Arg::Flag),
    Spec::short_only("roff", 'O'),
    Spec::short_only("tex", 'T'),
    Spec::new("break-file", Some('b'), Arg::Required),
    Spec::new("ignore-file", Some('i'), Arg::Required),
    Spec::new("only-file", Some('o'), Arg::Required),
    Spec::new("format", None, Arg::Required),
    Spec::new("macro-name", Some('M'), Arg::Required),
    Spec::new("typeset-mode", Some('t'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
#[derive(Clone, Copy, PartialEq)]
enum Format {
    Text,
    Roff,
    Tex,
}
struct Style<'a> {
    auto: bool,
    references: bool,
    right: bool,
    traditional: bool,
    format: Format,
    fold: bool,
    width: usize,
    gap: usize,
    flag: Vec<u8>,
    name: &'a [u8],
}

// Translate the grouping and repetition syntax of Emacs patterns to ERE.
// Escaped controls also apply to the truncation mark.
fn decode(bytes: &[u8], regexp: bool) -> Vec<u8> {
    let mut result = Vec::new();
    let mut bytes = bytes.iter().copied();
    let mut bracket = false;
    while let Some(c) = bytes.next() {
        if c == b'\\' {
            let Some(code) = bytes.next() else {
                result.push(c);
                break;
            };
            let escaped = match code {
                b'n' => b'\n',
                b't' => b'\t',
                b'r' => b'\r',
                b'f' => 12,
                b'v' => 11,
                b'a' => 7,
                b'(' | b')' | b'|' if regexp && !bracket => code,
                _ => {
                    result.push(c);
                    code
                }
            };
            result.push(escaped);
        } else {
            if regexp {
                match c {
                    // In Emacs syntax an inner '[' is a member, even before
                    // a colon. Spell it as one ERE collating element.
                    b'[' if bracket => {
                        result.extend_from_slice(b"[.[.]");
                        continue;
                    }
                    b'[' => bracket = true,
                    b']' => bracket = false,
                    b'(' | b')' | b'|' | b'{' | b'}' if !bracket => result.push(b'\\'),
                    _ => {}
                }
            }
            result.push(c);
        }
    }
    result
}

fn compile(pattern: &[u8], icase: bool) -> Result<Regex, ExitCode> {
    let options = bu_regex::Options {
        icase,
        ..Default::default()
    };
    Regex::new_bytes(pattern, options).map_err(|e| DIAG.error(e.to_string(), 1))
}
fn next_match(re: &Regex, text: &[u8], mut start: usize) -> io::Result<Option<Range<usize>>> {
    while start < text.len() {
        let Some(hit) = re
            .find_at_bytes(text, start)
            .map_err(|e| io::Error::other(e.to_string()))?
        else {
            break;
        };
        if !hit.is_empty() {
            return Ok(Some(hit));
        }
        let Some(unit) = text[hit.start..].units().next() else {
            break;
        };
        start = hit.start + unit.width();
    }
    Ok(None)
}

/// What makes a keyword.
enum Words {
    Matches(Regex),
    /// Every run of bytes that are not marked.
    Between([bool; 256]),
}
impl Words {
    fn next(&self, text: &[u8], start: usize) -> io::Result<Option<Range<usize>>> {
        let breaks = match self {
            Self::Matches(re) => return next_match(re, text, start),
            Self::Between(breaks) => breaks,
        };
        let part = |b: &u8| !breaks[usize::from(*b)];
        let Some(from) = text[start..].iter().position(part) else {
            return Ok(None);
        };
        let from = start + from;
        let end = text[from..].iter().position(|b| !part(b));
        Ok(Some(from..end.map_or(text.len(), |n| from + n)))
    }
}

/// The whole of a file, or the exit status after a message.
fn contents(file: &OsStr) -> Result<Vec<u8>, ExitCode> {
    let mut bytes = Vec::new();
    bu_io::input(file)
        .and_then(|mut f| f.read_to_end(&mut bytes))
        .map_err(|e| {
            DIAG.error(
                format_args!("{}: {}", bu_diag::input_name(file), bu_diag::file_error(&e)),
                1,
            )
        })?;
    Ok(bytes)
}

/// The words of an ignore file or an only file, which has one on each line.
struct List {
    words: BTreeSet<Vec<u8>>,
    fold: bool,
}
impl List {
    /// A list without words is no list.
    fn read(file: Option<&OsStr>, fold: bool) -> Result<Option<Self>, ExitCode> {
        let Some(file) = file else {
            return Ok(None);
        };
        let mut bytes = contents(file)?;
        if fold {
            bytes.make_ascii_uppercase();
        }
        let words = bytes.split(|&b| b == b'\n');
        let words: BTreeSet<_> = words
            .filter(|w| !w.is_empty())
            .map(<[u8]>::to_vec)
            .collect();
        Ok((!words.is_empty()).then_some(Self { words, fold }))
    }
    fn holds(&self, word: &[u8]) -> bool {
        if self.fold {
            self.words.contains(&word.to_ascii_uppercase())
        } else {
            self.words.contains(word)
        }
    }
}

struct Entry<'a> {
    sentence: &'a [u8],
    keyword: Range<usize>,
    reference: Vec<u8>,
}
impl Entry<'_> {
    fn key(&self) -> &[u8] {
        &self.sentence[self.keyword.clone()]
    }
}
impl Style<'_> {
    /// The first field of the line that begins at `from`, under -r.
    fn reference<'a>(&self, bytes: &'a [u8], from: usize) -> &'a [u8] {
        let line = &bytes[from..];
        let end = line.iter().position(u8::is_ascii_whitespace);
        &line[..if self.references {
            end.unwrap_or(line.len())
        } else {
            0
        }]
    }
    fn index<'a>(
        &self,
        file: &OsStr,
        bytes: &'a [u8],
        separator: Option<&Regex>,
        words: &Words,
        index: &mut Vec<Entry<'a>>,
    ) -> io::Result<()> {
        let mut start = 0;
        // The line of the last keyword, where it begins, and its reference.
        let mut line = 1;
        let mut from = 0;
        // How far the newlines are counted. A line can hold many keywords.
        let mut counted = 0;
        let mut reference = self.reference(bytes, 0);
        while start < bytes.len() {
            let end = match separator {
                Some(re) => next_match(re, bytes, start)?.map_or(bytes.len(), |m| m.end),
                None => bytes.len(),
            };
            let mut sentence = &bytes[start..end];
            if self.references && (start == 0 || bytes[start - 1] == b'\n') {
                sentence = sentence[self.reference(sentence, 0).len()..].trim_ascii_start();
            }
            let offset = end - sentence.len();
            let text = sentence.trim_ascii_end().len();
            let mut pos = 0;
            while let Some(keyword) = words.next(sentence, pos)? {
                let target = offset + keyword.start;
                while let Some(n) = bytes[counted..target].iter().position(|&b| b == b'\n') {
                    line += 1;
                    from = counted + n + 1;
                    counted = from;
                    reference = self.reference(bytes, from);
                }
                counted = target;
                // The references of later lines are context, not keywords.
                if target < from + reference.len() {
                    pos = (from + reference.len()).min(end) - offset;
                    continue;
                }
                let id = if self.auto {
                    let mut id = if file == "-" {
                        Vec::new()
                    } else {
                        file.as_bytes().to_vec()
                    };
                    id.extend_from_slice(format!(":{line}").as_bytes());
                    id
                } else {
                    reference.to_vec()
                };
                pos = keyword.end;
                let keyword = keyword.start..pos.min(text);
                if keyword.is_empty() {
                    continue;
                }
                index.push(Entry {
                    sentence,
                    keyword,
                    reference: id,
                });
            }
            start = end;
        }
        Ok(())
    }
}

/// A context is cut between keywords, or beside any character outside of one.
struct Cutter<'a> {
    words: &'a Words,
    text: &'a [u8],
    /// The first keyword that begins at or after a place looked at before.
    near: Option<Range<usize>>,
    from: usize,
}
impl Cutter<'_> {
    /// The end of what stands at `at`: the rest of a keyword, or a character.
    fn step(&mut self, at: usize) -> io::Result<usize> {
        let known = self.from <= at && self.near.as_ref().is_none_or(|word| at <= word.start);
        if !known || self.from == usize::MAX {
            self.near = self.words.next(self.text, at)?;
            self.from = at;
        }
        if let Some(word) = self.near.as_ref().filter(|word| word.start == at) {
            return Ok(word.end);
        }
        let unit = self.text[at..].units().next();
        Ok(at + unit.map_or(1, |unit| unit.width()))
    }
    /// The last cut that leaves at most `limit` bytes after `start`.
    fn last(&mut self, start: usize, mut end: usize, limit: usize) -> io::Result<usize> {
        while end < self.text.len() {
            let next = self.step(end)?;
            if next > start + limit {
                break;
            }
            end = next;
        }
        Ok(end)
    }
    /// The first cut from `start` that leaves at most `limit` bytes before `end`.
    fn first(&mut self, mut start: usize, end: usize, limit: usize) -> io::Result<usize> {
        while start + limit < end {
            start = self.step(start)?;
        }
        Ok(start.min(end))
    }
    /// The range without the blanks around it.
    fn trim(&self, range: Range<usize>) -> Range<usize> {
        let text = &self.text[range.clone()];
        let start = range.start + (text.len() - text.trim_ascii_start().len());
        start..start.max(range.start + text.trim_ascii_end().len())
    }
}
fn emit(out: &mut impl Write, text: &[u8], format: Format) -> io::Result<()> {
    for &c in text {
        match (format, c) {
            (Format::Roff, b'"') => out.write_all(b"\"")?,
            (Format::Tex, b'$' | b'%' | b'&' | b'#' | b'_') => out.write_all(b"\\")?,
            (Format::Tex, b'{' | b'}') => {
                out.write_all(&[b'$', b'\\', c, b'$'])?;
                continue;
            }
            (Format::Tex, b'\\') => {
                out.write_all(b"\\backslash{}")?;
                continue;
            }
            _ => {}
        }
        out.write_all(&[if c.is_ascii_whitespace() || c == 11 {
            b' '
        } else {
            c
        }])?;
    }
    Ok(())
}

impl Style<'_> {
    fn write(
        &self,
        index: &[Entry<'_>],
        words: &Words,
        longest: usize,
        out: &mut impl Write,
    ) -> io::Result<()> {
        let refs = self.references || self.auto;
        let margin = if refs && !self.right {
            index
                .iter()
                .map(|e| {
                    // Room for the number of the next line, as GNU leaves it.
                    let line = e.reference.rsplit(|&b| b == b':').next();
                    let wider = self.auto && line.is_some_and(|n| n.iter().all(|&b| b == b'9'));
                    e.reference.len() + usize::from(wider)
                })
                .max()
                .unwrap_or_default()
                + self.gap
        } else {
            0
        };
        let half = self.width.saturating_sub(margin) / 2;
        let gap = if refs || self.right { 0 } else { self.gap };
        let right = half.saturating_sub(2 * self.flag.len() + usize::from(self.traditional));
        // Only the right side leaves room for the marks in traditional output.
        let left = if self.traditional { half } else { right }.saturating_sub(self.gap);
        for e in index {
            // Nothing before `first` is looked at.
            let text = e.sentence;
            let whole = text.trim_ascii_end().len().max(e.keyword.start);
            let mut cutter = Cutter {
                words,
                text: &text[..whole],
                near: None,
                from: usize::MAX,
            };
            let first = match e.keyword.start.checked_sub(half + longest) {
                Some(mut far) if far > 0 => {
                    while !text.is_boundary(far) {
                        far -= 1;
                    }
                    cutter.step(far)?
                }
                _ => 0,
            };
            let edge = text[..e.keyword.start].trim_ascii_end().len();
            let start = cutter.first(first, edge, left)?;
            let before = cutter.trim(start..edge);
            // GNU counts the blanks between a side that shows nothing and the
            // keyword as less than nothing, so the rest of the row moves.
            let blanks = if before.is_empty() {
                e.keyword.start - edge
            } else {
                0
            };
            let end = cutter.last(e.keyword.start, e.keyword.end, right)?;
            let after = cutter.trim(e.keyword.start..end);
            let after = e.keyword.start..after.end.max(e.keyword.start);
            let room = (left + blanks).saturating_sub(before.len() + self.gap + 1);
            let rest = cutter.trim(end..whole).start;
            let tail = rest..cutter.last(rest, rest, room)?;
            let room = right.saturating_sub(after.len() + self.gap);
            let edge = text[..start].trim_ascii_end().len();
            let head = cutter.first(first, edge, room)?..edge;
            let missing = [head.start, whole - tail.end.max(end)];
            let [tail, before, after, head] =
                [cutter.trim(tail), before, after, cutter.trim(head)].map(|range| &text[range]);
            let [start, end] = missing.map(|n| if n == 0 { &[][..] } else { &self.flag[..] });
            if self.format == Format::Tex {
                out.write_all(b"\\")?;
                out.write_all(self.name)?;
                out.write_all(b" ")?;
                // TeX sets the marks of what is missing, if it wants any.
                let (key, after) = after.split_at(e.key().len().min(after.len()));
                let fields = [tail, before, key, after, head];
                for field in fields.into_iter().chain(refs.then_some(&e.reference[..])) {
                    out.write_all(b"{")?;
                    emit(out, field, Format::Tex)?;
                    out.write_all(b"}")?;
                }
                writeln!(out)?;
                continue;
            }
            let mut fields = [tail, before, after, head].map(<[u8]>::to_vec);
            let front = if head.is_empty() { 1 } else { 3 };
            let back = if tail.is_empty() { 2 } else { 0 };
            fields[front].splice(0..0, start.iter().copied());
            fields[back].extend_from_slice(end);
            if self.format == Format::Roff {
                out.write_all(b".")?;
                out.write_all(self.name)?;
                for field in fields.iter().chain(refs.then_some(&e.reference)) {
                    out.write_all(b" \"")?;
                    emit(out, field, Format::Roff)?;
                    out.write_all(b"\"")?;
                }
            } else {
                let mut pos = 0;
                if refs && !self.right {
                    emit(out, &e.reference, Format::Text)?;
                    pos = e.reference.len();
                    if self.auto {
                        out.write_all(b":")?;
                        pos += 1
                    }
                }
                let [tail, before, after, head] = fields;
                let mut field = |column: usize, value: &[u8]| -> io::Result<()> {
                    if !value.is_empty() {
                        bu_io::pad(out, b' ', column.saturating_sub(pos))?;
                        emit(out, value, Format::Text)?;
                        pos = pos.max(column) + value.len();
                    }
                    Ok(())
                };
                let start = margin + gap;
                field(start, &tail)?;
                let side = (half + blanks).saturating_sub(self.gap);
                let edge = start + side.max(tail.len() + before.len());
                field(edge - before.len(), &before)?;
                let key = edge + self.gap;
                field(key, &after)?;
                let end = key + half.max(after.len() + head.len());
                field(end - head.len(), &head)?;
                if refs && self.right {
                    field(end + self.gap, &e.reference)?
                }
            }
            writeln!(out)?;
        }
        Ok(())
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    if let Err(e) = bu_sys::default_sigpipe() {
        return DIAG.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    run(&args).unwrap_or_else(|e| e)
}
fn run(args: &[OsString]) -> Result<ExitCode, ExitCode> {
    let mut p = bu_opt::getopt_native(OPTIONS, args).map_err(|e| DIAG.usage_os(&e, 1))?;
    let mut style = Style {
        auto: false,
        references: false,
        right: false,
        traditional: false,
        format: Format::Text,
        fold: false,
        width: 72,
        gap: 3,
        flag: vec![b'/'],
        name: b"xx",
    };
    let mut word = None;
    let mut sep = None;
    let mut format = None;
    let mut breaks = None;
    let mut ignored = None;
    let mut only = None;
    let mut width = None;
    for opt in &p.options {
        let val = opt.value.unwrap_or_default().as_bytes();
        match opt.name {
            "help" => return Ok(DIAG.help(HELP, 0)),
            "version" => return Ok(DIAG.version(env!("CARGO_PKG_VERSION"), 0)),
            "auto-reference" => style.auto = true,
            "references" => style.references = true,
            "right-side-refs" => style.right = true,
            "traditional" => style.traditional = true,
            "roff" => format = Some(Format::Roff),
            "tex" => format = Some(Format::Tex),
            "format" => {
                let value = opt.value.unwrap_or_default();
                let word = bu_choice::choose("--format", value, &[&["roff"], &["tex"]])
                    .map_err(|e| DIAG.usage(e, 1))?;
                format = Some(if word == "tex" {
                    Format::Tex
                } else {
                    Format::Roff
                })
            }
            "break-file" => breaks = opt.value,
            "ignore-file" => ignored = opt.value,
            "only-file" => only = opt.value,
            "macro-name" => style.name = val,
            "ignore-case" => style.fold = true,
            "typeset-mode" => style.width = 100,
            "flag-truncation" => style.flag = decode(val, false),
            "word-regexp" => word = Some(val),
            "sentence-regexp" => sep = Some(val),
            "gap-size" | "width" => {
                let text = std::str::from_utf8(val).unwrap_or_default();
                let (digits, radix) = match text.strip_prefix("0x") {
                    Some(digits) => (digits, 16),
                    None if text.starts_with('0') => (text, 8),
                    None => (text, 10),
                };
                let n = match u32::from_str_radix(digits, radix) {
                    Ok(n) if n != 0 => n as usize,
                    _ => {
                        let what = if opt.name == "width" { "line" } else { "gap" };
                        let shown = bu_quote::locale(opt.value.unwrap_or_default());
                        return Err(DIAG.error(format!("invalid {what} width: {shown}"), 1));
                    }
                };
                if opt.name == "width" {
                    width = Some(n)
                } else {
                    style.gap = n
                }
            }
            _ => unreachable!(),
        }
    }
    if let Some(w) = width {
        style.width = w
    }
    style.format = match format {
        Some(format) => format,
        None if style.traditional => Format::Roff,
        None => Format::Text,
    };
    // The files are read even when -W makes the first one useless.
    let breaks = breaks.map(contents).transpose()?;
    let ignored = List::read(ignored, style.fold)?;
    let only = List::read(only, style.fold)?;
    let words = match (word, breaks) {
        (Some(w), _) if !w.is_empty() => Words::Matches(compile(&decode(w, true), style.fold)?),
        (_, Some(bytes)) => {
            let mut set = [false; 256];
            let always: &[u8] = if style.traditional { b" \t\n" } else { b"" };
            for &b in bytes.iter().chain(always) {
                set[usize::from(b)] = true;
            }
            Words::Between(set)
        }
        _ if style.traditional => Words::Matches(compile(b"[^ \t\n]+", false)?),
        _ => Words::Matches(compile(b"[[:alpha:]]+", false)?),
    };
    let separator = match sep {
        Some(b"") => None,
        Some(re) => Some(compile(&decode(re, true), style.fold)?),
        None if style.references || style.traditional => Some(compile(b"\n", false)?),
        None => Some(compile(b"[.?!][]\"')}]*(\n|\t|  )[ \t\n]*", false)?),
    };
    if p.operands.is_empty() {
        p.operands.push(OsStr::new("-"))
    }
    if style.traditional && p.operands.len() > 2 {
        let extra = bu_quote::locale(p.operands[2]);
        return Err(DIAG.usage(format!("extra operand {extra}"), 1));
    }
    let output = if style.traditional && p.operands.len() == 2 {
        p.operands.pop()
    } else {
        None
    };
    let mut data = Vec::new();
    for &file in &p.operands {
        data.push(contents(file)?);
    }
    let mut index = Vec::new();
    for (&file, bytes) in p.operands.iter().zip(&data) {
        style
            .index(file, bytes, separator.as_ref(), &words, &mut index)
            .map_err(|e| DIAG.error(e, 1))?;
    }
    // A keyword may cross the edge of the context that is looked at.
    let longest = index.iter().map(|e| e.key().len()).max().unwrap_or(0);
    index.retain(|e| {
        !ignored.as_ref().is_some_and(|list| list.holds(e.key()))
            && only.as_ref().is_none_or(|list| list.holds(e.key()))
    });
    index.sort_by(|a, b| {
        if style.fold {
            a.key()
                .iter()
                .map(u8::to_ascii_uppercase)
                .cmp(b.key().iter().map(u8::to_ascii_uppercase))
        } else {
            a.key().cmp(b.key())
        }
    });
    let result = if let Some(path) = output.filter(|f| *f != "-") {
        let file =
            std::fs::File::create(path).map_err(|e| DIAG.operand(path, bu_diag::file_error(&e)))?;
        bu_io::buffered(file, |out| style.write(&index, &words, longest, out))
    } else {
        bu_diag::stdout(|out| style.write(&index, &words, longest, out))
    };
    Ok(DIAG.finish(result, 0))
}
