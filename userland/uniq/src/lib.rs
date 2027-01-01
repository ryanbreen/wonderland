#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::ffi::OsStr;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::process::ExitCode;

const HELP: &str = r#"Usage: uniq [OPTION]... [INPUT [OUTPUT]]
  -NUM skips fields. +NUM skips characters in traditional mode.
Compare neighboring records. Print the first of each run by default.
  -c count records   -d repeated runs only   -u singletons only
  -D print every duplicate   --all-repeated[=none|prepend|separate]
  --group[=separate|prepend|append|both] delimit all runs
  -f N skip fields   -s N skip characters   -w N compare at most N characters
  -i fold case       -z end records with NUL
  --help  Show usage     --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("count", Some('c'), Arg::Flag),
    Spec::new("repeated", Some('d'), Arg::Flag),
    Spec::new("duplicates", Some('D'), Arg::Flag),
    Spec::new("all-repeated", None, Arg::Optional),
    Spec::new("group", None, Arg::Optional),
    Spec::new("skip-fields", Some('f'), Arg::Required),
    Spec::new("skip-chars", Some('s'), Arg::Required),
    Spec::new("check-chars", Some('w'), Arg::Required),
    Spec::new("ignore-case", Some('i'), Arg::Flag),
    Spec::new("unique", Some('u'), Arg::Flag),
    Spec::new("zero-terminated", Some('z'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
    // The digits of -NUM stand alone or among other letters.
    Spec::short_only("0", '0'),
    Spec::short_only("1", '1'),
    Spec::short_only("2", '2'),
    Spec::short_only("3", '3'),
    Spec::short_only("4", '4'),
    Spec::short_only("5", '5'),
    Spec::short_only("6", '6'),
    Spec::short_only("7", '7'),
    Spec::short_only("8", '8'),
    Spec::short_only("9", '9'),
];

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("uniq");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let mut args: Vec<_> = argv.skip(1).collect();

    let plus = bu_sys::configuration::posix2_version() != 200112;
    let mut value = false;
    for word in &mut args {
        if value {
            value = false;
            continue;
        }
        if word == "--" {
            break;
        }
        let raw = word.as_encoded_bytes();
        match raw {
            [b'+', digits @ ..]
                if plus && !digits.is_empty() && digits.iter().all(u8::is_ascii_digit) =>
            {
                *word = format!("-s{}", &word.to_str().unwrap()[1..]).into();
            }
            [b'-', b'-', long @ ..] => {
                value = !long.contains(&b'=')
                    && matches!(bu_opt::long_option(OPTIONS, long), Ok((_, Arg::Required)))
            }
            [b'-', short @ ..] if !short.is_empty() => {
                value = short.iter().position(|b| b"fsw".contains(b)) == Some(short.len() - 1)
            }
            _ => {
                if std::env::var_os("POSIXLY_CORRECT").is_some() {
                    break;
                }
            }
        }
    }
    let parsed = match bu_opt::getopt_long(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage(e, 1),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    match run(parsed) {
        Ok(status) => status.into(),
        Err(e) => diag.error(e, 1),
    }
}

use bu_bytes::{find_byte, Charset};
use bu_locale::Class;
use bu_nls::Letters;
use std::fs::File;
use std::io::BufRead;

/// The end of LINE after its first COUNT characters, or of all of it.
fn after(line: &[u8], count: usize, charset: Charset) -> usize {
    if count >= line.len() {
        return line.len();
    }
    // In a few ASCII bytes each is a character.
    if charset == Charset::Bytes || line[..count].is_ascii() {
        return count;
    }
    let widths = charset.units(line).take(count).map(|unit| unit.width());
    widths.sum()
}

#[derive(Default)]
struct Compare {
    charset: Charset,
    fields: usize,
    skip: usize,
    width: Option<usize>,
    /// The letters whose case does not count, for --ignore-case.
    fold: Option<Letters>,
}
impl Compare {
    /// The width of the character at the start of LINE, and whether it is blank.
    fn first(&self, line: &[u8]) -> Option<(usize, bool)> {
        let &byte = line.first()?;
        if byte.is_ascii() || self.charset == Charset::Bytes {
            return Some((1, matches!(byte, b' ' | b'\t' | b'\n')));
        }
        let unit = self.charset.units(line).next()?;
        let blank = unit.scalar().is_some_and(|c| Class::Blank.matches(c));
        Some((unit.width(), blank))
    }
    /// The part of LINE that decides.
    fn key(&self, line: &[u8]) -> (usize, usize) {
        let mut start = 0;
        for _ in 0..self.fields {
            if start == line.len() {
                break;
            }
            for blank in [true, false] {
                while let Some((width, _)) =
                    self.first(&line[start..]).filter(|first| first.1 == blank)
                {
                    start += width;
                }
            }
        }
        start += after(&line[start..], self.skip, self.charset);
        let end = match self.width {
            Some(width) => start + after(&line[start..], width, self.charset),
            None => line.len(),
        };
        (start, end)
    }
    fn same(&self, a: &[u8], b: &[u8]) -> bool {
        match &self.fold {
            Some(letters) => {
                let upper = |b: u8| letters.upper[usize::from(b)];
                let same = |(&a, &b)| a == b || upper(a) == upper(b);
                a.len() == b.len() && a.iter().zip(b).all(same)
            }
            None => {
                // Neighbors in a sorted text start alike. The last bytes take no call to compare.
                let last = |a: &[u8]| a.last_chunk::<4>().map(|a| u32::from_ne_bytes(*a));
                last(a) == last(b) && a == b
            }
        }
    }
}

/// Where a line with its end is in the text, and in it the part that decides.
#[derive(Clone, Copy, Default)]
struct Line {
    start: usize,
    len: usize,
    key: (usize, usize),
}

/// The text of the last lines, and what is read after them.
struct Text<R> {
    input: R,
    held: Vec<u8>,
    /// Where the next line starts.
    next: usize,
}
impl<R: BufRead> Text<R> {
    /// Take the next line, if there is one. This moves the text of `kept`.
    fn line(&mut self, kept: &mut Line, end: u8, compare: &Compare) -> io::Result<Option<Line>> {
        let mut seen = self.next;
        let after = loop {
            if let Some(at) = find_byte(&self.held[seen..], end) {
                break seen + at + 1;
            }
            // What is around the kept line goes when it is more than what has to move.
            if self.next - kept.len > self.held.len() / 2 {
                self.held.drain(kept.start + kept.len..self.next);
                self.held.drain(..std::mem::take(&mut kept.start));
                self.next = kept.len;
            }
            seen = self.held.len();
            let ready = match self.input.fill_buf() {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                ready => ready?,
            };
            let count = ready.len();
            self.held.extend_from_slice(ready);
            self.input.consume(count);
            if count == 0 {
                if seen == self.next {
                    return Ok(None);
                }
                self.held.push(end);
            }
        };
        let start = std::mem::replace(&mut self.next, after);
        Ok(Some(Line {
            start,
            len: after - start,
            key: compare.key(&self.held[start..after - 1]),
        }))
    }
    fn of(&self, line: &Line) -> &[u8] {
        &self.held[line.start..line.start + line.len]
    }
    fn key(&self, line: &Line) -> &[u8] {
        &self.held[line.start + line.key.0..line.start + line.key.1]
    }
}

/// Write a count in seven columns or more.
fn write_count(out: &mut impl Write, mut count: u64) -> io::Result<()> {
    let mut text = [b' '; 21];
    let mut at = text.len() - 1;
    loop {
        at -= 1;
        text[at] = b'0' + (count % 10) as u8;
        count /= 10;
        if count == 0 {
            break;
        }
    }
    out.write_all(&text[at.min(text.len() - 8)..])
}

/// An error whose message ends with a hint at --help.
fn misuse(text: String) -> io::Error {
    io::Error::other(text + "\nTry 'uniq --help' for more information.")
}

/// The METHOD of --all-repeated or --group: the start of its name is enough.
fn choose(option: &str, value: Option<&OsStr>, default: &'static str) -> io::Result<&'static str> {
    let known: &[&str] = match option {
        "group" => &["prepend", "append", "separate", "both"],
        _ => &["none", "prepend", "separate"],
    };
    let Some(value) = value else {
        return Ok(default);
    };
    // An empty one is the start of them all.
    let fault = match known
        .iter()
        .find(|name| name.as_bytes().starts_with(value.as_bytes()))
    {
        Some(name) if !value.is_empty() => return Ok(name),
        Some(_) => "ambiguous",
        None => "invalid",
    };
    Err(misuse(format!(
        "{fault} argument {} for ‘--{option}’\nValid arguments are:\n  - ‘{}’",
        bu_quote::locale(value),
        known.join("’\n  - ‘")
    )))
}

fn run(p: bu_opt::Parsed) -> io::Result<u8> {
    let mut cmp = Compare {
        charset: Charset::of_locale(),
        ..Compare::default()
    };
    let (mut count, mut repeated, mut single, mut all, mut group) =
        (false, false, false, false, false);
    let mut method = "none";
    let mut end = b'\n';
    // Whether the number of fields comes from digits, which the next one goes on with.
    let mut digits = false;
    for o in p.options {
        let val = o.value.map(|x| x.to_str().unwrap_or_default());
        // A number that is too large stands for the largest.
        let number = |what: &str| {
            let s = val.unwrap_or_default().trim_start();
            let digits = s.strip_prefix('+').unwrap_or(s);
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                let value = bu_diag::option_value(o.value.unwrap());
                let text = format!("{value}: invalid number of {what}");
                return Err(io::Error::other(text));
            }
            Ok(digits.parse().unwrap_or(usize::MAX))
        };
        match o.name {
            "count" => count = true,
            "unique" => single = true,
            "repeated" => repeated = true,
            "duplicates" | "all-repeated" => {
                all = true;
                method = choose("all-repeated", o.value, "none")?
            }
            "group" => {
                group = true;
                method = choose("group", o.value, "separate")?
            }
            "ignore-case" => cmp.fold = Some(Letters::current()),
            "skip-fields" => {
                cmp.fields = number("fields to skip")?;
                digits = false
            }
            "skip-chars" => cmp.skip = number("bytes to skip")?,
            "check-chars" => cmp.width = Some(number("bytes to compare")?),
            "zero-terminated" => end = 0,
            name => {
                if let Ok(digit) = name.parse::<usize>() {
                    let before = if digits { cmp.fields } else { 0 };
                    cmp.fields = before.saturating_mul(10).saturating_add(digit);
                    digits = true
                }
            }
        }
    }
    if let Some(extra) = p.operands.get(2) {
        let extra = bu_quote::locale(extra);
        return Err(misuse(format!("extra operand {extra}")));
    }
    if group && (count || repeated || single || all) {
        return Err(misuse(
            "--group is mutually exclusive with -c/-d/-D/-u".into(),
        ));
    }
    if all && count {
        return Err(misuse(
            "printing all duplicated lines and repeat counts is meaningless".into(),
        ));
    }
    let path = p.operands.first().copied().unwrap_or(OsStr::new("-"));
    let reading = format!("error reading {}", bu_quote::diagnostic(path));
    let input = match bu_io::input(path) {
        Ok(input) => bu_diag::Labeled::new(reading, input),
        Err(e) if path == "-" => return Err(bu_diag::labeled(reading, e)),
        Err(e) => return Err(bu_diag::labeled(bu_diag::input_name(path), e)),
    };
    let job = Job {
        cmp,
        end,
        count,
        repeated,
        single,
        all,
        group,
        method,
    };
    if let Some(&path) = p.operands.get(1).filter(|s| **s != "-") {
        let file = File::create(path);
        let file = file.map_err(|e| bu_diag::labeled(bu_diag::input_name(path), e))?;
        let file = bu_diag::Labeled::new("write error", file);
        bu_io::buffered(file, |w| job.run(input, w))?
    } else {
        bu_diag::stdout(|w| job.run(input, w))?
    }
    Ok(0)
}

/// What to write for each run of equal lines.
struct Job {
    cmp: Compare,
    end: u8,
    count: bool,
    repeated: bool,
    single: bool,
    all: bool,
    group: bool,
    method: &'static str,
}
impl Job {
    fn run(&self, input: impl BufRead, out: &mut impl Write) -> io::Result<()> {
        let Self {
            count,
            repeated,
            single,
            all,
            group,
            method,
            ..
        } = *self;
        let empty = [self.end];
        // Plain uniq can publish the first record without waiting for a duplicate.
        let immediate = !(count || repeated || single || all || group);
        // The first line of the run, or the last one with -D and -u together.
        let mut prev = Line::default();
        let mut text = Text {
            input: bu_io::ToEnd::new(input),
            held: Vec::new(),
            next: 0,
        };
        // How many lines the run has so far.
        let mut n = 0u64;
        let mut printed = false;
        loop {
            let next = text.line(&mut prev, self.end, &self.cmp)?;
            if n != 0 {
                let same = |next: &Line| self.cmp.same(text.key(&prev), text.key(next));
                if let Some(next) = next.filter(same) {
                    n += 1;
                    if all && n == 2 {
                        if method == "prepend" || method == "separate" && printed {
                            out.write_all(&empty)?
                        }
                        printed = true;
                    }
                    if all && (single || n == 2) {
                        out.write_all(text.of(&prev))?;
                    }
                    if all && single {
                        prev = next;
                    } else if group || all {
                        out.write_all(text.of(&next))?
                    }
                    continue;
                }
                if !(immediate || all || group || repeated && n == 1 || single && n > 1) {
                    if count {
                        write_count(out, n)?
                    }
                    out.write_all(text.of(&prev))?
                }
                if matches!(method, "append" | "both") {
                    out.write_all(&empty)?
                }
            }
            let Some(next) = next else {
                return Ok(());
            };
            if immediate {
                out.write_all(text.of(&next))?;
            } else if group {
                if method == "prepend"
                    || method == "both" && !printed
                    || method == "separate" && printed
                {
                    out.write_all(&empty)?
                }
                out.write_all(text.of(&next))?;
                printed = true;
            }
            prev = next;
            n = 1;
        }
    }
}
