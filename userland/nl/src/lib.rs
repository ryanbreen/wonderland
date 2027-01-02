#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::{
    io::{self, Write},
    process::ExitCode,
};
const HELP: &str = r#"Usage: nl [OPTION]... [FILE]...
Number lines by page section. Styles are a (all), t (nonempty),
n (none) and pBRE (matching a basic regular expression).
  -b, --body-numbering=STYLE    -h, --header-numbering=STYLE
  -f, --footer-numbering=STYLE  -d, --section-delimiter=TEXT
  -i, --line-increment=N        -l, --join-blank-lines=N
  -n, --number-format=ln|rn|rz  -p, --no-renumber
  -s, --number-separator=TEXT   -v, --starting-line-number=N
  -w, --number-width=N
  --help  Show usage    --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("body-numbering", Some('b'), Arg::Required),
    Spec::new("section-delimiter", Some('d'), Arg::Required),
    Spec::new("footer-numbering", Some('f'), Arg::Required),
    Spec::new("header-numbering", Some('h'), Arg::Required),
    Spec::new("line-increment", Some('i'), Arg::Required),
    Spec::new("join-blank-lines", Some('l'), Arg::Required),
    Spec::new("number-format", Some('n'), Arg::Required),
    Spec::new("no-renumber", Some('p'), Arg::Flag),
    Spec::new("number-separator", Some('s'), Arg::Required),
    Spec::new("starting-line-number", Some('v'), Arg::Required),
    Spec::new("number-width", Some('w'), Arg::Required),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
use std::io::BufRead;
enum Style {
    None,
    All,
    Text,
    Pattern(bu_regex::Regex),
}
const LARGE: &str = ": Value too large for defined data type";

/// The number that an option has, from LEAST on. The error is what a message says after the
/// value.
fn number(text: &str, least: i64) -> Result<i64, &'static str> {
    use std::num::IntErrorKind::{NegOverflow, PosOverflow};
    match text.parse::<i64>() {
        Ok(n) if n < least => Err(": Numerical result out of range"),
        Ok(n) => Ok(n),
        Err(e) if matches!(e.kind(), PosOverflow | NegOverflow) => Err(LARGE),
        Err(_) => Err(""),
    }
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("nl");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();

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
    let mut files = parsed.operands;
    if files.is_empty() {
        files.push(std::ffi::OsStr::new("-"))
    }

    let mut styles = [Style::None, Style::Text, Style::None];
    let (mut width, mut group, mut step, mut first) = (6usize, 1u64, 1i64, 1i64);
    let (mut format, mut sep, mut delim, mut reset) =
        ("rn", b"\t".as_slice(), b"\\:".to_vec(), true);
    for o in parsed.options {
        let value = o.value.unwrap_or_default();
        let s = value.to_str().unwrap_or_default();
        let quoted = || bu_quote::locale(value);
        match o.name {
            "body-numbering" | "header-numbering" | "footer-numbering" => {
                let i = match o.name {
                    "body-numbering" => 1,
                    "header-numbering" => 2,
                    _ => 0,
                };
                // Only p goes on after its letter.
                styles[i] = match s.as_bytes().first() {
                    Some(b'a') => Style::All,
                    Some(b'n') => Style::None,
                    Some(b't') => Style::Text,
                    _ => {
                        if let Some(p) = o.value.unwrap().as_encoded_bytes().strip_prefix(b"p") {
                            match bu_regex::Regex::new_bytes(
                                p,
                                bu_regex::Options {
                                    extended: false,
                                    ..Default::default()
                                },
                            ) {
                                Ok(re) => Style::Pattern(re),
                                Err(e) => return diag.error(e.regcomp(p), 1),
                            }
                        } else {
                            return diag.usage(
                                format!("invalid {} style: {}", o.name.replace('-', " "), quoted()),
                                1,
                            );
                        }
                    }
                }
            }
            "section-delimiter" => {
                delim = o.value.unwrap().as_encoded_bytes().to_vec();
                if delim.len() == 1 || s.chars().count() == 1 {
                    delim.push(b':')
                }
            }
            "number-format" => {
                if matches!(s, "ln" | "rn" | "rz") {
                    format = s
                } else {
                    let text = format!("invalid line numbering format: {}", quoted());
                    return diag.usage(text, 1);
                }
            }
            "number-separator" => sep = o.value.unwrap().as_encoded_bytes(),
            "no-renumber" => reset = false,
            "line-increment" => match number(s, i64::MIN) {
                Ok(n) => step = n,
                Err(why) => {
                    let text = format!("invalid line number increment: {}{why}", quoted());
                    return diag.error(text, 1);
                }
            },
            "starting-line-number" => match number(s, i64::MIN) {
                Ok(n) => first = n,
                Err(why) => {
                    let text = format!("invalid starting line number: {}{why}", quoted());
                    return diag.error(text, 1);
                }
            },
            "number-width" => {
                let wide = |n: i64| usize::try_from(n).ok().filter(|_| n <= i64::from(i32::MAX));
                match number(s, 1).and_then(|n| wide(n).ok_or(LARGE)) {
                    Ok(n) => width = n,
                    Err(why) => {
                        let text = format!("invalid line number field width: {}{why}", quoted());
                        return diag.error(text, 1);
                    }
                }
            }
            "join-blank-lines" => match number(s, 0) {
                Ok(n) => group = n as u64,
                // Any count that large is one that no input reaches.
                Err(LARGE) => group = u64::MAX,
                Err(why) => {
                    let text = format!("invalid line number of blank lines: {}{why}", quoted());
                    return diag.error(text, 1);
                }
            },
            _ => {}
        }
    }
    let sections = [delim.clone(), delim.repeat(2), delim.repeat(3)];
    let (mut section, mut number, mut blanks) = (1, Some(first), 0u64);
    let mut failed = false;
    let result = bu_diag::stdout(|out| {
        for file in files {
            let Some(input) = diag.input_result(file, bu_io::input(file), &mut failed) else {
                continue;
            };
            for line in input.split(b'\n') {
                let Some(line) = diag.input_result(file, line, &mut failed) else {
                    break;
                };
                if !delim.is_empty() {
                    if let Some(i) = sections.iter().position(|s| *s == line) {
                        section = i;
                        if reset {
                            number = Some(first)
                        }
                        blanks = 0;
                        writeln!(out)?;
                        continue;
                    }
                }
                blanks = if line.is_empty() { blanks + 1 } else { 0 };
                let print = match &styles[section] {
                    Style::None => false,
                    Style::Text => !line.is_empty(),
                    Style::All => blanks == 0 || group == 0 || blanks % group == 0,
                    Style::Pattern(re) => re.is_match_bytes(&line).map_err(io::Error::other)?,
                };
                if print {
                    let n = number.ok_or_else(|| io::Error::other("line number overflow"))?;
                    let digits = n.unsigned_abs();
                    let len =
                        digits.checked_ilog10().unwrap_or(0) as usize + 1 + usize::from(n < 0);
                    let pad = width.saturating_sub(len);
                    match format {
                        "ln" => {
                            write!(out, "{n}")?;
                            bu_io::pad(out, b' ', pad)?;
                        }
                        "rz" => {
                            if n < 0 {
                                out.write_all(b"-")?;
                            }
                            bu_io::pad(out, b'0', pad)?;
                            write!(out, "{digits}")?;
                        }
                        _ => {
                            bu_io::pad(out, b' ', pad)?;
                            write!(out, "{n}")?;
                        }
                    }
                    out.write_all(sep)?;
                    number = n.checked_add(step)
                } else {
                    bu_io::pad(out, b' ', width.saturating_add(sep.len()))?
                }
                out.write_all(&line)?;
                writeln!(out)?
            }
        }

        Ok(())
    });
    diag.finish(result, u8::from(failed))
}
