//! The reader of descriptions in source form, terminfo's and termcap's.
//!
//! A description starts in the first column and goes on over the lines that
//! start with white space. What is wrong in it is reported with its line and
//! column, and the rest is still read.
use super::source::termcap_text;
use super::*;

/// Descriptions with the comments and empty lines that stand between them.
#[derive(Default)]
pub(super) struct Source {
    pub entries: Vec<Entry>,
    /// The comments before each description.
    pub before: Vec<Vec<u8>>,
    /// The comments after the last one.
    pub after: Vec<u8>,
    /// The lines of the names in each description's use= or tc=.
    pub uses: Vec<Vec<usize>>,
    /// How many lines the file has.
    pub lines: usize,
}

struct Scanner<'a> {
    data: &'a [u8],
    file: &'a [u8],
    /// Where each line starts.
    starts: Vec<usize>,
    at: usize,
    end: usize,
    sep: u8,
    terminal: Vec<u8>,
    /// The lines of the names that the description uses.
    uses: Vec<usize>,
    silent: bool,
    /// Keep a capability that a period comments out (-a).
    dotted: bool,
    /// Keep a capability that no table names (-x).
    unknown: bool,
}

/// The longest string that raises no doubt about a missing separator.
const LONG: usize = 600;
/// The longest name that every file system took.
const ALIAS: usize = 32;

/// A character as the diagnostics show it.
fn shown(c: u8) -> String {
    match c {
        127 => "^?".into(),
        0..=31 => format!("^{}", char::from(c + 64)),
        128.. => format!("\\{c:03o}"),
        _ => char::from(c).into(),
    }
}

/// A description with the separators of both kinds.
const MIXED: &[u8] = b"Separator inconsistent with syntax";

fn fair_name(n: &[u8]) -> bool {
    !n.is_empty()
        && !n
            .iter()
            .any(|c| c.is_ascii_whitespace() || b"/$[]!*?".contains(c))
}

impl Scanner<'_> {
    /// The line and the column of a character, counted from 1; a tab ends at
    /// a multiple of 8.
    fn place(&self, at: usize) -> (usize, usize) {
        let line = self.starts.partition_point(|&s| s <= at);
        let first = self.starts[line - 1];
        let mut col = 0;
        for i in first..=at {
            col = match self.data.get(i) {
                Some(b'\t') => (col / 8 + 1) * 8,
                _ => col + 1,
            }
        }
        (line, col)
    }

    fn warn(&self, at: usize, parts: &[&[u8]]) {
        if self.silent {
            return;
        }
        let (line, col) = self.place(at);
        let mut text = format!(", line {line}, col {col}").into_bytes();
        self.report(&mut text, parts);
    }

    fn report(&self, place: &mut Vec<u8>, parts: &[&[u8]]) {
        let mut text = [b"\"", self.file, b"\""].concat();
        text.append(place);
        if !self.terminal.is_empty() {
            text.extend(b", terminal '");
            text.extend(&self.terminal);
            text.push(b'\'');
        }
        text.extend(b": ");
        text.extend(parts.concat());
        text.push(b'\n');
        let _ = io::stderr().lock().write_all(&text);
    }

    fn fatal(&self, at: usize, what: &[u8]) -> io::Error {
        self.warn(at, &[what]);
        tools::reported()
    }

    /// The file is none that this can read.
    fn unfit(&self, place: &mut Vec<u8>, what: &[u8]) -> io::Error {
        if !self.silent {
            self.report(place, &[what]);
        }
        tools::reported()
    }

    fn peek(&self) -> Option<u8> {
        (self.at < self.end).then(|| self.data[self.at])
    }

    fn next(&mut self) -> Option<u8> {
        let c = self.peek()?;
        self.at += 1;
        Some(c)
    }

    /// The names: up to the first separator. A terminfo description may hold
    /// commas, so there the names end where a capability follows.
    fn names(&mut self) -> Vec<u8> {
        let line = self.at
            + self.data[self.at..self.end]
                .iter()
                .position(|&c| c == b'\n')
                .unwrap_or(self.end - self.at);
        let text = &self.data[self.at..line];
        // Only a description may hold a comma, and it stands after a bar.
        let ends = |i: &usize| {
            self.sep == b':' || !text[..*i].contains(&b'|') || starts_capability(&text[i + 1..])
        };
        let mut separators = (0..text.len()).filter(|&i| text[i] == self.sep);
        let stop = separators.find(ends).unwrap_or(text.len());
        let names = text[..stop].trim_ascii_end().to_vec();
        self.at = (self.at + stop + 1).min(self.end);
        names
    }

    fn check_names(&mut self, names: &[u8]) {
        let mut parts: Vec<_> = names.split(|&c| c == b'|').collect();
        let mut at = self.at - 1;
        if self.sep == b',' && self.peek() == Some(b'\n') && parts.len() > 1 {
            at += 1;
        }
        let first = parts[0];
        self.terminal = if first.contains(&b' ') {
            vec![]
        } else {
            first.to_vec()
        };
        if parts.len() > 1 {
            let long = parts[parts.len() - 1];
            // The two-letter name that version 6 wanted first is no name.
            if self.sep == b':' && !self.dotted && first.len() == 2 {
                parts.remove(0);
            }
            if parts.len() > 1 {
                parts.pop();
            }
            if long.is_empty() {
                self.warn(at, &[b"empty longname field"]);
            } else if !long.iter().any(u8::is_ascii_whitespace) {
                self.warn(
                    at,
                    &[b"older tic versions may treat the description field as an alias"],
                );
            }
        }
        for name in &parts {
            if name.len() > ALIAS {
                self.warn(at, &[b"alias `", name, b"' may be too long"]);
            }
            if name.iter().any(u8::is_ascii_whitespace) {
                if parts.len() > 1 || name == &first {
                    self.warn(at, &[b"whitespace in name or alias field"]);
                }
            } else if name.contains(&b'/') {
                self.warn(at, &[b"slashes aren't allowed in names or aliases"]);
            } else if let Some(c) = name.iter().find(|c| b"$[]!*?".contains(c)) {
                self.warn(
                    at,
                    &[b"dubious character `", &[*c], b"' in name or alias field"],
                );
            }
        }
        if !fair_name(parts[0]) {
            self.warn(at, &[b"invalid entry name \"", parts[0], b"\""]);
            self.terminal = b"invalid".to_vec();
        } else {
            self.terminal = parts[0].to_vec();
        }
    }

    fn capabilities(&mut self, e: &mut Entry) -> io::Result<()> {
        loop {
            while matches!(self.peek(), Some(c) if c.is_ascii_whitespace())
                || (self.sep == b':'
                    && (self.peek() == Some(b':')
                        || self.data[self.at..self.end].starts_with(b"\\\n")
                        || self.data[self.at..self.end].starts_with(b"\\\r\n")))
            {
                self.at += 1;
            }
            let Some(c) = self.peek() else {
                return Ok(());
            };
            let line = self.data[self.at - 1] == b'\n';
            let before = self.data[..self.at].trim_ascii_end();
            if self.sep == b':'
                && c != b'#'
                && before.ends_with(b":")
                && self.data[before.len()..self.at].contains(&b'\n')
            {
                self.warn(self.at, &[b"Missing backslash before newline"]);
            }
            if c == b'#' && line {
                while !matches!(self.next(), Some(b'\n') | None) {}
                continue;
            }
            if c == b'.' && !self.dotted {
                self.skip();
                continue;
            }
            if !(c.is_ascii_alphanumeric() || b"@%&*!#".contains(&c) || (c == b'.' && self.dotted))
            {
                self.at += 1;
                self.illegal(self.at - 1, c);
                continue;
            }
            self.capability(e)?;
        }
    }

    fn illegal(&self, at: usize, c: u8) {
        let what = b"Illegal character (expected alphanumeric or @%&*!#) - '";
        self.warn(at, &[what, shown(c).as_bytes(), b"'"]);
    }

    /// Pass a capability that a period comments out.
    fn skip(&mut self) {
        while let Some(c) = self.next() {
            if c == b'\\' {
                self.at = (self.at + 1).min(self.end);
            } else if c == self.sep {
                return;
            }
        }
    }

    fn capability(&mut self, e: &mut Entry) -> io::Result<()> {
        let from = self.at;
        let tc = self.sep == b':';
        while self.peek() == Some(b'.') {
            self.at += 1;
        }
        let dotted = self.at > from;
        self.at += 1;
        if tc {
            // Termcap's names have two characters, whatever they are.
            if matches!(self.peek(), Some(c) if !c.is_ascii_whitespace() && !b":=@".contains(&c)) {
                self.at += 1;
            }
        }
        while matches!(self.peek(), Some(c) if c.is_ascii_alphanumeric() || c == b'_') {
            self.at += 1;
        }
        let key = &self.data[from..self.at];
        let spec = catalog()
            .iter()
            .filter(|k| {
                if tc {
                    k.termcap() == key
                } else {
                    k.short == key || k.long == key
                }
            })
            .collect::<Vec<_>>();
        let after = self.next();
        let value = match after {
            Some(c) if c == self.sep => Value::Flag,
            Some(b'@') => {
                match self.peek() {
                    Some(c) if c == self.sep => self.at += 1,
                    Some(c) => {
                        self.warn(
                            self.at,
                            &[
                                b"Missing separator after `",
                                key,
                                b"', have ",
                                shown(c).as_bytes(),
                            ],
                        );
                        self.skip();
                    }
                    None => (),
                }
                if self.known(key, !spec.is_empty(), dotted) {
                    let name = spec.first().map_or(key, |k| k.short);
                    e.caps.remove(name);
                    e.cancel.push(name.to_vec());
                }
                return Ok(());
            }
            Some(b'#') => Value::Number(self.number(key)),
            Some(b'=') => {
                let (text, plain) = self.string(tc);
                if key == b"tc" || key == b"use" && !tc {
                    self.target(e, &text);
                    return Ok(());
                }
                Value::Text(if tc { termcap_text(&text, plain) } else { text })
            }
            c => {
                let c = c.unwrap_or(b'\n');
                if c == if tc { b',' } else { b':' } {
                    return Err(self.fatal(self.at - 1, MIXED));
                }
                self.warn(
                    self.at - 1,
                    &[b"Illegal character - '", shown(c).as_bytes(), b"'"],
                );
                if let Some(k) = spec.first() {
                    self.mistyped(k.kind, key);
                } else if !dotted {
                    self.unnamed(key);
                }
                return Ok(());
            }
        };
        // A termcap name can stand for capabilities of two kinds, and ML for
        // two strings: the later one sets both margins, as termcap's did.
        let fits = spec.iter().rfind(|k| k.kind == value.kind());
        if let Some(k) = fits.or(spec.first()) {
            // A string without a value is empty.
            let value = match value {
                Value::Flag if k.kind == 2 => Value::Text(vec![]),
                v => v,
            };
            if value.kind() != k.kind {
                self.mistyped(k.kind, key);
            } else {
                let name = k.short.to_vec();
                e.cancel.retain(|c| *c != name);
                e.caps.insert(name, value);
            }
        } else if self.known(key, false, dotted) {
            e.cancel.retain(|c| c != key);
            e.caps.insert(key.to_vec(), value);
        }
        Ok(())
    }

    /// Whether to keep a name; one that no table has is reported unless -x
    /// makes it the user's own.
    fn known(&self, key: &[u8], found: bool, dotted: bool) -> bool {
        if found || self.unknown || dotted {
            return true;
        }
        self.unnamed(key);
        false
    }

    fn unnamed(&self, key: &[u8]) {
        self.warn(self.at - 1, &[b"unknown capability '", key, b"'"]);
    }

    fn mistyped(&self, kind: usize, key: &[u8]) {
        let kind = [b"boolean".as_slice(), b"numeric", b"string"][kind];
        self.warn(
            self.at - 1,
            &[b"wrong type used for ", kind, b" capability '", key, b"'"],
        );
    }

    fn target(&mut self, e: &mut Entry, name: &[u8]) {
        if name.is_empty() {
            self.warn(self.at - 1, &[b"missing name for use-clause"]);
        } else if !fair_name(name) {
            self.warn(
                self.at - 1,
                &[b"invalid name for use-clause \"", name, b"\""],
            );
        } else {
            e.uses.push(name.to_vec());
            self.uses.push(self.place(self.at - 1).0);
        }
    }

    /// A number in C's notation, with its separator.
    fn number(&mut self, key: &[u8]) -> i32 {
        let from = self.at;
        while matches!(self.peek(), Some(c) if c.is_ascii_alphanumeric()) {
            self.at += 1;
        }
        let word = &self.data[from..self.at];
        let after = self.next();
        let (digits, base) = match word {
            [b'0', b'x' | b'X', hex @ ..] if hex.first().is_some_and(u8::is_ascii_hexdigit) => {
                (hex, 16)
            }
            [b'0', ..] => (word, 8),
            _ => (word, 10),
        };
        let mut value = 0i64;
        let mut used = 0;
        for &c in digits {
            let Some(d) = char::from(c).to_digit(base) else {
                break;
            };
            value = value.saturating_mul(base.into()).saturating_add(d.into());
            used += 1;
        }
        if used == 0 {
            self.warn(self.at - 1, &[b"no value given for `", key, b"'"]);
        }
        if used < digits.len() || after != Some(self.sep) {
            self.warn(self.at - 1, &[b"Missing separator for `", key, b"'"]);
            if after != Some(self.sep) && after != Some(b'\n') {
                // The next word is no capability.
                while matches!(self.peek(), Some(b' ')) {
                    self.at += 1;
                }
                if self.peek() == Some(self.sep) {
                    self.at += 1;
                }
            }
        }
        i32::try_from(value).unwrap_or_else(|_| {
            self.warn(
                self.at - 1,
                &[
                    b"limiting value of `",
                    key,
                    format!("' from {value:#x} to 0x7fffffff").as_bytes(),
                ],
            );
            i32::MAX
        })
    }

    /// A string up to its separator, its escapes read, and how many bytes come
    /// before what the first escape stands for. A new line ends it unless the
    /// next one goes on with white space.
    fn string(&mut self, tc: bool) -> (Vec<u8>, usize) {
        let mut v = Vec::new();
        let mut plain = None;
        let mut long = false;
        // The caret of the operator "%^" stands for itself.
        let mut operator = false;
        while let Some(c) = self.next() {
            let after = operator;
            operator = c == b'%' && !after;
            let before = v.len();
            match c {
                _ if c == self.sep => {
                    let plain = plain.unwrap_or(v.len());
                    return (v, plain);
                }
                b'^' if after => v.push(c),
                b'^' => {
                    let Some(x) = self.next() else { break };
                    if !(x == b' ' || x.is_ascii_graphic()) {
                        self.warn(
                            self.at - 1,
                            &[b"Illegal ^ character - '", shown(x).as_bytes(), b"'"],
                        );
                    }
                    v.push(match x {
                        b'?' => 127,
                        _ if x & 31 == 0 => 128,
                        _ => x & 31,
                    });
                }
                b'\\' => self.escape(&mut v),
                b'\n' | b'\r' => {
                    while matches!(self.peek(), Some(c) if c.is_ascii_whitespace()) {
                        self.at += 1;
                    }
                }
                _ => v.push(c),
            }
            if matches!(c, b'\\' | b'^') && v.len() > before {
                plain.get_or_insert(before);
            }
            if v.len() > LONG && !long {
                long = true;
                self.warn(
                    self.at - 1,
                    &[b"Very long string found.  Missing separator?"],
                );
            }
        }
        // A termcap description may end without its colon.
        if !tc && !self.silent {
            let line = self.data[..self.end].trim_ascii_end().len();
            self.warn(line, &[b"Missing separator"]);
        }
        let plain = plain.unwrap_or(v.len());
        (v, plain)
    }

    fn escape(&mut self, v: &mut Vec<u8>) {
        let Some(x) = self.next() else { return };
        v.push(match x {
            b'E' | b'e' => 27,
            b'n' | b'l' => 10,
            b'r' => 13,
            b't' => 9,
            b'b' => 8,
            b'f' => 12,
            b's' => 32,
            b'a' => 7,
            b'0'..=b'7' => {
                let mut n = u32::from(x - b'0');
                for _ in 0..2 {
                    let Some(d) = self.peek().filter(u8::is_ascii_digit) else {
                        break;
                    };
                    if d > b'7' {
                        self.warn(self.at, &[b"Non-octal digit `", &[d], b"' in \\ sequence"]);
                    }
                    n = n * 8 + u32::from(d - b'0');
                    self.at += 1;
                }
                // A zero byte would end the string, so 128 stands for it.
                match n as u8 {
                    0 => 128,
                    n => n,
                }
            }
            b'\r' | b'\n' => {
                while matches!(self.peek(), Some(c) if c.is_ascii_whitespace()) {
                    self.at += 1;
                }
                return;
            }
            b'\\' | b'^' | b',' | b':' | b'|' => x,
            _ => {
                self.warn(
                    self.at - 1,
                    &[
                        b"Illegal character '",
                        shown(x).as_bytes(),
                        b"' in \\ sequence",
                    ],
                );
                x
            }
        });
    }
}

/// Whether the text after a comma in the first line of a terminfo
/// description starts its capabilities: a name in lower case with a value, or
/// a flag that the table knows. Another comma belongs to the description, as
/// in ncurses, where "demo|Demo terminal,AX," is a description to its end.
fn starts_capability(rest: &[u8]) -> bool {
    let rest = rest.trim_ascii_start();
    let n = rest
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric())
        .count();
    let Some(first) = rest.first() else {
        return true;
    };
    first.is_ascii_lowercase()
        && match rest.get(n) {
            Some(b'=' | b'#' | b'@') => true,
            Some(b',') => catalog()
                .iter()
                .any(|k| k.kind == 0 && k.short == &rest[..n]),
            _ => false,
        }
}

/// The characters of a VT100's line drawing, each one its own name.
const VT100_LINES: &[u8] = b"`afgijklmnopqrstuvwxyz{|}~";

/// Hardware tabs (pt) stop at each 8 columns. This holds beside a tc= too.
fn hardware_tabs(e: &mut Entry) {
    if e.caps.contains_key(b"OTpt".as_slice()) {
        for (name, value) in [
            ("it", Value::Number(8)),
            ("ht", Value::Text(b"\t".to_vec())),
        ] {
            if !e.cancel.iter().any(|c| c == name.as_bytes()) {
                e.caps.entry(name.into()).or_insert(value);
            }
        }
    }
}

/// The capabilities that a termcap description takes for granted, but for
/// those that it cancels.
fn defaults(e: &mut Entry) {
    let canceled = &e.cancel;
    let add = |caps: &mut BTreeMap<Vec<u8>, Value>, name: &[u8], text: &[u8]| {
        if !canceled.iter().any(|c| c == name) {
            let text = || Value::Text(text.to_vec());
            caps.entry(name.to_vec()).or_insert_with(text);
        }
    };
    if e.caps.contains_key(b"OTbs".as_slice()) {
        add(&mut e.caps, b"cub1", b"\x08");
    }
    // A terminal whose carriage return does not work (nc) has none.
    let no_return = e.caps.contains_key(b"OTnc".as_slice());
    let line = match e.caps.get(b"OTnl".as_slice()) {
        Some(Value::Text(t)) => Some(t.clone()),
        _ => None,
    };
    let down = line.as_deref().unwrap_or(b"\n");
    let next = [b"\r".as_slice(), down].concat();
    for (k, v) in [
        ("bel", b"\x07".as_slice()),
        ("cr", b"\r"),
        ("cud1", down),
        ("ht", b"\t"),
        ("ind", b"\n"),
        ("kbs", b"\x08"),
        ("kcub1", b"\x08"),
        ("kcud1", b"\n"),
        ("nel", &next),
    ] {
        if !(k == "ind" && line.is_some() || k == "cr" && no_return) {
            add(&mut e.caps, k.as_bytes(), v);
        }
    }
    for (k, old) in [("rs2", "OTrs"), ("is3", "OTi2")] {
        if let Some(Value::Text(v)) = e.caps.get(old.as_bytes()).cloned() {
            add(&mut e.caps, k.as_bytes(), &v);
        }
    }
}

/// A terminal with line drawing, and no map of its characters, is a VT100.
fn line_characters(e: &mut Entry) {
    let has = |k: &str| e.text(k).is_some();
    if has("smacs") && has("rmacs") && !has("acsc") && !e.cancel.iter().any(|c| c == b"acsc") {
        let pairs = VT100_LINES.iter().flat_map(|&c| [c, c]).collect();
        e.caps.insert(b"acsc".to_vec(), Value::Text(pairs));
    }
}

/// Read a whole source. `file` is its name in the diagnostics.
pub(super) fn read(
    data: &[u8],
    file: &[u8],
    opts: &tools::Options,
    silent: bool,
) -> io::Result<Source> {
    // No text has a zero byte. The lines before it are read for what else is wrong.
    let zero = data.iter().position(|&c| c == 0);
    let whole = data;
    let data = match zero {
        Some(at) => {
            &data[..data[..at]
                .iter()
                .rposition(|&c| c == b'\n')
                .map_or(0, |i| i + 1)]
        }
        None => data,
    };
    let mut starts = vec![0];
    starts.extend(
        data.iter()
            .enumerate()
            .filter(|(_, &c)| c == b'\n')
            .map(|(i, _)| i + 1),
    );
    let mut s = Scanner {
        data,
        file,
        at: 0,
        end: 0,
        sep: b',',
        terminal: vec![],
        uses: vec![],
        silent,
        dotted: opts.has(b'a'),
        unknown: opts.extended(),
        starts,
    };
    if whole.starts_with(b"\x1a\x01") || whole.starts_with(b"\x1e\x02") {
        let what = b"This is a compiled terminal description, not a source";
        return Err(s.unfit(&mut vec![], what));
    }
    let mut last = vec![];
    let mut source = Source {
        lines: data.split_inclusive(|&c| c == b'\n').count(),
        ..Source::default()
    };
    // The comments since the last line of the description before.
    let mut comments = 0;
    // The comments to print before the next description, and those inside the
    // last one, which are printed only at the end.
    let (mut before, mut inside) = (Vec::new(), Vec::new());
    while s.end < data.len() {
        let from = s.end;
        let line = data[from..]
            .split_inclusive(|&c| c == b'\n')
            .next()
            .unwrap_or_default();
        if line.trim_ascii().is_empty() || line[0] == b'#' {
            s.end += line.len();
            continue;
        }
        if line[0].is_ascii_whitespace() {
            let at = from + line.len() - line.trim_ascii_start().len();
            return Err(s.fatal(
                at,
                b"Entry does not start with terminal names in column one",
            ));
        }
        let bad = !(line[0].is_ascii_alphanumeric() || b"@%&*!#".contains(&line[0]));
        if bad {
            s.illegal(from, line[0]);
        }
        before.extend(&data[comments..from]);
        inside.clear();
        // Lines that go on, and what stands between them.
        let mut end = from + line.len();
        let mut next = end;
        for more in data[end..].split_inclusive(|&c| c == b'\n') {
            let so_far = data[..next].trim_ascii_end();
            next += more.len();
            let whole = more.trim_ascii();
            let goes_on = so_far.ends_with(b"\\") && next - more.len() == end;
            if !whole.is_empty() && (goes_on || more[0].is_ascii_whitespace()) {
                inside.extend(&data[end..next - more.len()]);
                end = next;
            } else if !(whole.is_empty() || more[0] == b'#') {
                break;
            }
        }
        comments = end;
        s.at = from;
        s.end = end;
        if bad {
            continue;
        }
        source.before.push(std::mem::take(&mut before));
        let head = line.trim_ascii_end();
        let first = head.iter().find(|c| b":,".contains(c));
        s.sep = match first {
            Some(b',') => b',',
            Some(_) if head.ends_with(b",") => b',',
            _ => b':',
        };
        if first.is_none() {
            // A terminfo description has a comma after its names.
            if let Some(i) = data[from..end].iter().position(|&c| c == b',') {
                s.terminal = head.split(|&c| c == b'|').next().unwrap_or(head).to_vec();
                return Err(s.fatal(from + i, MIXED));
            }
        }
        let mut names = s.names();
        s.check_names(&names);
        if s.sep == b':' && !s.dotted && names.get(2) == Some(&b'|') {
            names.drain(..3);
        }
        let mut e = Entry {
            names,
            ..Entry::default()
        };
        s.capabilities(&mut e)?;
        // Not without the defaults of termcap, and not where two files are compared.
        if s.sep == b':' && !b"NUF".iter().any(|f| opts.has(*f)) {
            if e.uses.is_empty() {
                defaults(&mut e);
            }
            hardware_tabs(&mut e);
            line_characters(&mut e);
        }
        last = std::mem::take(&mut s.terminal);
        source.entries.push(e);
        source.uses.push(std::mem::take(&mut s.uses));
    }
    if zero.is_some() {
        s.terminal = last;
        let mut place = vec![];
        if let Some(end) = data.len().checked_sub(1) {
            let (line, col) = s.place(end);
            place = format!(", line {line}").into_bytes();
            if data[s.starts[line - 1]] != b'#' {
                place.extend(format!(", col {col}").as_bytes());
            }
        }
        return Err(s.unfit(&mut place, b"This is not a text-file"));
    }
    source.after = [before, inside, data[comments..].to_vec()].concat();
    let empty = source.after.iter().take_while(|&&c| c == b'\n').count();
    source.after.drain(..empty);
    Ok(source)
}

#[test]
fn a_file_that_is_no_text_is_refused() {
    let o = tools::Options::read("tic", std::iter::empty()).unwrap();
    let all = |text: &[u8]| read(text, b"f", &o, true).ok().map(|s| s.entries.len());
    assert_eq!(all(b"aa|b b, am,\nbb|c c, am,\n"), Some(2));
    assert_eq!(all(b"aa|b b, am,\nbb|c c, \0am,\n"), None);
    assert_eq!(all(b"# \0\naa|b b, am,\n"), None);
    assert_eq!(all(b"\x1a\x01\x02\x03"), None);
}
