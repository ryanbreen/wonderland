#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, OptionValue, Spec};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    process::ExitCode,
};
const HELP: &str = r#"Usage: join [OPTION]... FILE1 FILE2
Join sorted records with equal keys. The first field is the default key.
  -1 N, -2 N  Choose a key per input    -j N  Choose both
  -t CHAR  Set field separator    -z, --zero-terminated  Use NUL records
  -a SIDE  Include unmatched rows    -v SIDE  Show only unmatched rows
  -o LIST  Select 0 (key), 1.N or 2.N fields, or auto for fixed columns
  -e TEXT  Fill missing values    -i, --ignore-case  Fold key case
  --header  Pair first rows    --check-order  Fail on disorder
  --nocheck-order  Skip order checks
  --help  Show usage    --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::short_value("first", '1'),
    Spec::short_value("second", '2'),
    Spec::short_value("also", 'a'),
    Spec::short_value("empty", 'e'),
    Spec::new("ignore-case", Some('i'), Arg::Flag),
    Spec::short_value("field", 'j'),
    Spec::short_value("output", 'o'),
    Spec::short_value("separator", 't'),
    Spec::short_value("only", 'v'),
    Spec::new("header", None, Arg::Flag),
    Spec::new("check-order", None, Arg::Flag),
    Spec::new("nocheck-order", None, Arg::Flag),
    Spec::new("zero-terminated", Some('z'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

use bu_bytes::Charset;
use bu_collate::{bytes, find, Collation};
use bu_locale::Class;
use bu_nls::Letters;
use std::{
    cmp::Ordering,
    io::{BufRead, BufReader},
};
/// The index of a field or a file, which count from one.
fn index(s: &str) -> Option<usize> {
    let digits = s.trim_ascii_start();
    let digits = digits.strip_prefix('+').unwrap_or(digits);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // No record has a field at the end of the numbers, so a greater one is as good.
    digits.parse().unwrap_or(usize::MAX).checked_sub(1)
}
/// The fields that -o names, where none stands for the key.
fn list(s: &str) -> Result<Vec<Option<(usize, usize)>>, String> {
    // One separator can end the list.
    let s = s
        .strip_suffix([',', ' ', '\t'])
        .filter(|s| !s.is_empty())
        .unwrap_or(s);
    let field = |field: &str| match field.as_bytes().first() {
        Some(b'0') if field == "0" => Ok(None),
        Some(side @ (b'1' | b'2')) if field.as_bytes().get(1) == Some(&b'.') => index(&field[2..])
            .map(|k| Some((usize::from(side - b'1'), k)))
            .ok_or_else(|| format!("invalid field number: {}", bu_quote::locale(&field[2..]))),
        Some(b'0'..=b'2') => Err(format!(
            "invalid field specifier: {}",
            bu_quote::locale(field)
        )),
        _ => Err(format!(
            "invalid file number in field spec: {}",
            bu_quote::locale(field)
        )),
    };
    s.split([',', ' ', '\t']).map(field).collect()
}
/// Read operands that belong to an option, as in `-j1 2` and `-o 1.1 2.2`, which are the
/// forms that join had before POSIX. An operand is one of them only when there are more
/// operands than files, and the first ones that can be are taken.
fn old_forms<'a>(args: &'a [OsString], parsed: &mut bu_opt::Parsed<'a>) {
    let place = |word: &OsStr| {
        let start = word.as_encoded_bytes().as_ptr();
        args.iter()
            .position(|a| a.as_encoded_bytes().as_ptr_range().contains(&start))
    };
    let at = |o: &OptionValue| o.value.and_then(place);
    // Each operand, where it is, and the option it can belong to.
    let mut files: Vec<(&OsStr, usize, &str)> = Vec::new();
    let mut last = None;
    for word in std::mem::take(&mut parsed.operands) {
        let here = place(word).unwrap_or(usize::MAX);
        let owner = match (last, here.checked_sub(1)) {
            // Several lists can follow one -o.
            (Some((i, "list")), Some(before)) if i == before => "list",
            (_, Some(before)) => parsed
                .options
                .iter()
                .find(|&o| at(o) == Some(before))
                .map_or("", |o| match o.name {
                    "output" if o.value.is_some_and(|v| v != "auto") => "list",
                    "field" if args[before] == "-j1" => "first",
                    "field" if args[before] == "-j2" => "second",
                    _ => "",
                }),
            _ => "",
        };
        last = Some((here, owner));
        files.push((word, here, owner));
        if files.len() < 3 {
            continue;
        }
        if let Some(i) = files[..2].iter().position(|(_, _, owner)| *owner != "") {
            let (value, place, name) = files.remove(i);
            if name != "list" {
                // The digit was a part of the option's name, not its value.
                parsed.options.retain(|o| at(o) != Some(place - 1));
            }
            let next = parsed.options.iter().position(|o| at(o) > Some(here));
            let value = Some(value);
            parsed.options.insert(
                next.unwrap_or(parsed.options.len()),
                OptionValue { name, value },
            );
        }
    }
    parsed.operands = files.into_iter().map(|(word, ..)| word).collect();
    // Without an operand they are -j with a field, and count after all other options.
    for word in ["-j1", "-j2"] {
        let is_old =
            |o: &mut OptionValue| o.name == "field" && at(o).is_some_and(|i| args[i] == word);
        let old: Vec<_> = parsed.options.extract_if(.., is_old).collect();
        parsed.options.extend(old);
    }
}
/// The bytes that are read or written at a time.
const BLOCK: usize = 1 << 16;
#[derive(Default)]
struct Row {
    raw: Vec<u8>,
    /// The start and end of each field in `raw`.
    fields: Vec<(usize, usize)>,
    /// Whether the fields fill `raw`, with one space between each two.
    plain: bool,
    index: usize,
    /// The key in upper case, for --ignore-case.
    folded: Option<Vec<u8>>,
}
impl Row {
    fn field(&self, k: usize) -> Option<&[u8]> {
        self.fields.get(k).map(|&(from, to)| &self.raw[from..to])
    }
    fn key(&self) -> &[u8] {
        match &self.folded {
            Some(key) => key,
            None => self.field(self.index).unwrap_or_default(),
        }
    }
    /// Find the fields, and the key.
    fn split(&mut self, sep: Option<&[u8]>, insensitive: Option<&Letters>) {
        self.fields.clear();
        let mut start = 0;
        match sep {
            // An empty row has no fields, not an empty one.
            Some(_) if self.raw.is_empty() => {}
            Some([]) => self.fields.push((0, self.raw.len())),
            Some(&[sep]) => {
                for (at, _) in self.raw.iter().enumerate().filter(|(_, &b)| b == sep) {
                    self.fields.push((start, at));
                    start = at + 1;
                }
                self.fields.push((start, self.raw.len()));
            }
            Some(s) => {
                while let Some(i) = self.raw[start..].windows(s.len()).position(|w| w == s) {
                    self.fields.push((start, start + i));
                    start += i + s.len();
                }
                self.fields.push((start, self.raw.len()));
            }
            None => {
                let charset = Charset::of_locale();
                self.plain = true;
                let mut at = 0;
                while let Some(&b) = self.raw.get(at) {
                    let mut next = at + 1;
                    let is_blank = if b.is_ascii() || charset == Charset::Bytes {
                        matches!(b, b' ' | b'\t' | b'\n')
                    } else {
                        let unit = charset.units(&self.raw[at..]).next();
                        next = at + unit.map_or(1, |unit| unit.width());
                        let scalar = unit.and_then(|unit| unit.scalar());
                        scalar.is_some_and(|c| Class::Blank.matches(c))
                    };
                    if is_blank {
                        if at != start {
                            self.fields.push((start, at));
                        }
                        self.plain &= at != start && b == b' ';
                        start = next;
                    }
                    at = next;
                }
                if self.raw.len() != start {
                    self.fields.push((start, self.raw.len()));
                }
                self.plain &= self.raw.len() != start;
            }
        }
        if let Some(letters) = insensitive {
            let mut folded = self.folded.take().unwrap_or_default();
            folded.clear();
            // The original compares bytes: no letter of UTF-8 outside ASCII has two cases.
            let key = self.field(self.index).unwrap_or_default();
            folded.extend(key.iter().map(|&b| letters.upper[usize::from(b)]));
            self.folded = Some(folded);
        }
    }
}
/// An error of the system, with what it stopped.
fn problem(action: &str, e: io::Error) -> io::Error {
    if e.raw_os_error().is_none() || e.kind() == io::ErrorKind::BrokenPipe {
        return e;
    }
    io::Error::other(format!("{action} error: {}", bu_diag::file_error(&e)))
}
struct Source<'a> {
    input: BufReader<Box<dyn BufRead>>,
    end: u8,
    name: &'a std::ffi::OsStr,
    sep: Option<&'a [u8]>,
    insensitive: Option<&'a Letters>,
    collation: &'a Collation,
    line: usize,
    warned: bool,
    current: Row,
    /// Whether there is a current row. The input ended otherwise.
    live: bool,
    /// The row before that, whose memory the next one takes.
    last: Row,
}
impl Source<'_> {
    fn row(&self) -> Option<&Row> {
        self.live.then_some(&self.current)
    }
    fn matches(&self, key: &[u8]) -> bool {
        self.live && self.compare(self.current.key(), key).is_eq()
    }
    /// Compare two keys. Those of --ignore-case are in the order of their bytes.
    fn compare(&self, a: &[u8], b: &[u8]) -> Ordering {
        match self.insensitive {
            Some(_) => bytes(a, b),
            None => self.collation.compare(a, b),
        }
    }
    fn advance(&mut self) -> io::Result<()> {
        std::mem::swap(&mut self.current, &mut self.last);
        self.live = false;
        self.current.raw.clear();
        loop {
            let ready = match self.input.fill_buf() {
                Ok(ready) => ready,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(problem("read", e)),
            };
            if ready.is_empty() {
                break;
            }
            self.live = true;
            let found = find(ready, self.end);
            let part = &ready[..found.unwrap_or(ready.len())];
            self.current.raw.extend_from_slice(part);
            let used = part.len() + usize::from(found.is_some());
            self.input.consume(used);
            if found.is_some() {
                break;
            }
        }
        if self.live {
            self.line += 1;
            self.current.index = self.last.index;
            self.current.split(self.sep, self.insensitive);
        }
        Ok(())
    }
    /// Go to the next row, which can have to come after this one, now `last`.
    fn take(
        &mut self,
        out: &mut Lines<impl Write>,
        check: Option<bool>,
        unpaired: bool,
    ) -> io::Result<()> {
        self.advance()?;
        self.check(out, None, check, unpaired)
    }
    /// Say so if the current row should have come before this one, or else `last`.
    fn check(
        &mut self,
        out: &mut Lines<impl Write>,
        before: Option<&Row>,
        check: Option<bool>,
        unpaired: bool,
    ) -> io::Result<()> {
        let before = before.unwrap_or(&self.last).key();
        if self.live
            && !self.warned
            && check.unwrap_or(unpaired)
            && self.compare(before, self.current.key()).is_gt()
        {
            // The message comes after the rows before it, where both go to one file.
            out.flush()?;
            out.out.flush()?;
            // GNU prints the record verbatim, including malformed bytes.
            let mut err = io::stderr().lock();
            err.write_all(b"join: ")?;
            err.write_all(self.name.as_encoded_bytes())?;
            write!(err, ":{}: is not sorted: ", self.line)?;
            err.write_all(&self.current.raw)?;
            err.write_all(b"\n")?;
            self.warned = true;
            if check == Some(true) {
                return Err(io::Error::other("input is not in sorted order"));
            }
        }
        Ok(())
    }
}
#[derive(Default)]
struct Output<'a> {
    fields: Vec<Option<(usize, usize)>>,
    auto: bool,
    widths: [usize; 2],
    keys: [usize; 2],
    sep: Option<&'a [u8]>,
    empty: &'a [u8],
    term: u8,
}
impl Output<'_> {
    fn emit(&self, out: &mut Lines<impl Write>, rows: [Option<&Row>; 2]) -> io::Result<()> {
        let sep = self.sep.filter(|sep| !sep.is_empty()).unwrap_or(b" ");
        let field = |i: usize, k: usize| {
            rows[i]
                .and_then(|r| r.field(k))
                .filter(|s| !s.is_empty())
                .unwrap_or(self.empty)
        };
        let side = usize::from(rows[0].is_none());
        let key = field(side, self.keys[side]);
        let bytes = &mut out.bytes;
        let mut put = |s: &[u8]| {
            bytes.extend_from_slice(s);
            bytes.extend_from_slice(sep);
        };
        if self.fields.is_empty() {
            put(key);
            for (i, row) in rows.iter().enumerate() {
                match row {
                    // The fields after the key can go as they are.
                    Some(row) if self.whole(row, i) => {
                        let rest = &row.raw[row.fields[0].1..];
                        if let Some(rest) = rest.get(sep.len()..) {
                            put(rest)
                        }
                        continue;
                    }
                    _ => {}
                }
                let n = if self.auto {
                    self.widths[i]
                } else {
                    row.map_or(0, |r| r.fields.len())
                };
                for k in 0..n {
                    if k != self.keys[i] {
                        put(field(i, k))
                    }
                }
            }
        } else {
            for spec in &self.fields {
                put(spec.map_or(key, |(i, k)| field(i, k)))
            }
        }
        bytes.truncate(bytes.len() - sep.len());
        bytes.push(self.term);
        if bytes.len() >= out.most {
            out.flush()?;
        }
        Ok(())
    }
    /// Whether what follows the first field is what to write of this row.
    fn whole(&self, row: &Row, side: usize) -> bool {
        self.keys[side] == 0
            && !row.fields.is_empty()
            && (!self.auto || self.widths[side] == row.fields.len())
            && match self.sep {
                Some([]) | None => row.plain,
                Some(_) => self.empty.is_empty(),
            }
    }
}
/// Rows on their way out.
struct Lines<'a, W: Write> {
    bytes: Vec<u8>,
    /// How many bytes to gather before they go on.
    most: usize,
    out: &'a mut W,
}
impl<W: Write> Lines<'_, W> {
    fn flush(&mut self) -> io::Result<()> {
        self.out.write_all(&self.bytes)?;
        self.bytes.clear();
        Ok(())
    }
}
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("join");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();

    let (parsed, rest) = bu_opt::getopt_partial(OPTIONS, &args);
    for o in &parsed.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let mut parsed = parsed;
    old_forms(&args, &mut parsed);
    let mut keys = [0; 2];
    let mut assigned = [false; 2];
    let mut unmatched = [false; 2];
    let (mut paired, mut header, mut insensitive, mut term, mut check) =
        (true, false, false, b'\n', None);
    let mut cfg = Output::default();
    let mut empty = None;
    for o in parsed.options {
        let value = o.value.unwrap_or_default();
        let rendered = bu_quote::locale(value);
        let s = value.to_str().unwrap_or_default();
        match o.name {
            "first" | "second" | "field" => {
                let Some(k) = index(s) else {
                    return diag.error(format!("invalid field number: {rendered}"), 1);
                };
                for i in 0..2 {
                    if o.name == ["second", "first"][i] {
                        continue;
                    }
                    if assigned[i] && keys[i] != k {
                        return diag.error(format!("incompatible join fields {}, {k}", keys[i]), 1);
                    }
                    keys[i] = k;
                    assigned[i] = true;
                }
            }
            "also" | "only" => {
                let Some(i) = index(s).filter(|&n| n < 2) else {
                    return diag.error(format!("invalid file number: {rendered}"), 1);
                };
                unmatched[i] = true;
                paired &= o.name != "only"
            }
            "empty" => {
                let text = o.value.unwrap_or_default().as_encoded_bytes();
                if empty.is_some_and(|old| old != text) {
                    return diag.error("conflicting empty-field replacement strings", 1);
                }
                empty = Some(text);
                cfg.empty = text;
            }
            "output" | "list" => {
                if value.to_str().is_none() {
                    return diag.error(format!("invalid file number in field spec: {rendered}"), 1);
                }
                if s == "auto" && o.name == "output" {
                    cfg.auto = true
                } else {
                    match list(s) {
                        Ok(fields) => cfg.fields.extend(fields),
                        Err(e) => return diag.error(e, 1),
                    }
                }
            }
            "separator" => {
                if value.len() > 1 && s.chars().count() != 1 && s != "\\0" {
                    return diag.error(format!("multi-character tab {rendered}"), 1);
                }
                let sep = if s == "\\0" {
                    b"\0".as_slice()
                } else {
                    o.value.unwrap().as_encoded_bytes()
                };
                if cfg.sep.is_some_and(|old| old != sep) {
                    return diag.error("incompatible tabs", 1);
                }
                cfg.sep = Some(sep)
            }
            "ignore-case" => insensitive = true,
            "header" => header = true,
            "zero-terminated" => term = 0,
            "check-order" | "nocheck-order" => check = Some(o.name == "check-order"),
            _ => {}
        }
    }
    if let Err(e) = rest {
        return diag.usage(e.to_string_lossy(), 1);
    }
    let [left, right] = parsed.operands.as_slice() else {
        return diag.usage(
            match parsed.operands.as_slice() {
                [] => "missing operand".to_owned(),
                [a] => format!("missing operand after {}", bu_quote::locale(a)),
                [_, _, extra, ..] => format!("extra operand {}", bu_quote::diagnostic(extra)),
                _ => unreachable!(),
            },
            1,
        );
    };
    if *left == "-" && *right == "-" {
        return diag.error("both files cannot be standard input", 1);
    }
    cfg.term = term;
    cfg.keys = keys;
    let letters = insensitive.then(Letters::current);
    let collation = match insensitive {
        true => Collation::default(),
        false => Collation::current(),
    };
    let mut sources = Vec::new();
    for (i, f) in [left, right].into_iter().enumerate() {
        let input = match bu_io::input(f) {
            Ok(r) => r,
            Err(e) if *f == "-" => return diag.error(problem("read", e), 1),
            Err(e) => {
                return diag.error(
                    format!("{}: {}", bu_diag::input_name(f), bu_diag::file_error(&e)),
                    1,
                )
            }
        };
        sources.push(Source {
            input: BufReader::with_capacity(BLOCK, input),
            end: term,
            name: f,
            sep: cfg.sep,
            insensitive: letters.as_ref(),
            collation: &collation,
            line: 0,
            warned: false,
            current: Row {
                index: keys[i],
                ..Row::default()
            },
            live: false,
            last: Row {
                index: keys[i],
                ..Row::default()
            },
        })
    }
    let result = bu_io::stdout(|out| {
        let mut out = Lines {
            bytes: Vec::with_capacity(BLOCK * 2),
            // With stdbuf(1), the stream below decides how long a row waits.
            most: match std::env::var_os("_STDBUF_O") {
                Some(_) => 0,
                None => BLOCK,
            },
            out,
        };
        let result = pair(
            &mut sources,
            &mut cfg,
            &mut out,
            header,
            unmatched,
            paired,
            check,
        );
        out.flush().and(result)
    });
    // A strict check stops at the first warning without a second summary.
    if check == Some(true) && sources.iter().any(|s| s.warned) {
        return ExitCode::FAILURE;
    }
    diag.finish(result.map_err(|e| problem("write", e)), 0)
}
/// Put a row after so many in a group, and take one there whose memory is free.
fn keep(group: &mut Vec<Row>, count: &mut usize, row: &mut Row) {
    if *count == group.len() {
        group.push(Row {
            index: row.index,
            ..Row::default()
        });
    }
    std::mem::swap(&mut group[*count], row);
    *count += 1;
}
/// How many bytes of the rows on the left with one key are written together.
const WAITING: usize = 1 << 20;
/// Join the rows of both files.
fn pair(
    sources: &mut [Source],
    cfg: &mut Output,
    out: &mut Lines<impl Write>,
    header: bool,
    unmatched: [bool; 2],
    paired: bool,
    check: Option<bool>,
) -> io::Result<()> {
    let [left, right] = sources else {
        return Ok(());
    };
    for (i, src) in [&mut *left, &mut *right].into_iter().enumerate() {
        src.advance()?;
        cfg.widths[i] = src.row().map_or(0, |row| row.fields.len())
    }
    if header {
        if left.live || right.live {
            cfg.emit(out, [left.row(), right.row()])?
        }
        left.advance()?;
        right.advance()?;
    }
    // The rows of each file with one key, and memory for more of them.
    let mut groups: [Vec<Row>; 2] = Default::default();
    let mut unpaired = false;
    loop {
        let order = match (left.row(), right.row()) {
            (None, None) => break,
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some(a), Some(b)) => left.compare(a.key(), b.key()),
        };
        if order.is_eq() {
            let [mine, others] = &mut groups;
            let (mut count, mut is_more) = (0, true);
            while is_more {
                right.advance()?;
                is_more = right.matches(right.last.key());
                keep(others, &mut count, &mut right.last);
            }
            let others = &others[..count];
            // With --check-order, nothing is written of a key whose rows end out of
            // order. So all of those on the left wait, and otherwise a part of them.
            let (mut count, mut size, mut is_more) = (0, 0, true);
            while is_more {
                left.advance()?;
                is_more = left.matches(left.last.key());
                size += size_of::<Row>() + left.last.raw.len();
                size += size_of_val(&left.last.fields[..]);
                keep(mine, &mut count, &mut left.last);
                if !is_more {
                    // The original reads the left first, so its message is the first.
                    left.check(out, mine[..count].last(), check, unpaired)?;
                    right.check(out, others.last(), check, unpaired)?;
                } else if size < WAITING || check == Some(true) {
                    continue;
                }
                if paired {
                    for row in &mine[..count] {
                        for other in others {
                            cfg.emit(out, [Some(row), Some(other)])?
                        }
                    }
                }
                count = 0;
            }
            continue;
        }
        let side = usize::from(order.is_gt());
        let (mine, other) = if side == 0 {
            (&mut *left, &*right)
        } else {
            (&mut *right, &*left)
        };
        if unmatched[side] {
            let mut pair = [None, None];
            pair[side] = mine.row();
            cfg.emit(out, pair)?
        }
        mine.take(out, check, unpaired)?;
        unpaired |= other.live;
    }
    if left.warned || right.warned {
        return Err(io::Error::other("input is not in sorted order"));
    }
    Ok(())
}
