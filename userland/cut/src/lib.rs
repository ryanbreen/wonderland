#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::{io::Write, process::ExitCode};
const HELP: &str = r#"Usage: cut [OPTION]... [FILE]...
Select positions in input order. LIST accepts N, N-M, -M, and N-.
  -b, --bytes=LIST       -c, --characters=LIST   -f, --fields=LIST
  -d, --delimiter=CHAR       --output-delimiter=TEXT
  -s, --only-delimited   Skip rows without a separator
  -n                     Accepted for compatibility, with no effect
  --complement  Invert LIST    -z, --zero-terminated  Read NUL records
  --help  Show usage    --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("bytes", Some('b'), Arg::Required),
    Spec::new("characters", Some('c'), Arg::Required),
    Spec::new("fields", Some('f'), Arg::Required),
    Spec::new("delimiter", Some('d'), Arg::Required),
    Spec::new("complement", None, Arg::Flag),
    Spec::short_only("n", 'n'),
    Spec::new("output-delimiter", None, Arg::Required),
    Spec::new("only-delimited", Some('s'), Arg::Flag),
    Spec::new("zero-terminated", Some('z'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
use std::io::{BufRead, Read};
/// Read LIST: positions and ranges between commas and blanks. An error names the text from the byte that cannot be read.
fn parse_ranges(list: &str, fields: bool) -> Result<Vec<(usize, usize)>, String> {
    let (value, range, number) = if fields {
        ("field value", "invalid field range", "field number")
    } else {
        (
            "byte/character position",
            "invalid byte or character range",
            "byte/character offset",
        )
    };
    let zero = if fields {
        "fields are numbered from 1"
    } else {
        "byte/character positions are numbered from 1"
    };
    // The largest number is kept for a range without an end.
    let read = |digits: &str| match digits.parse::<usize>() {
        Ok(n) if n < usize::MAX => Ok(n),
        _ => Err(format!("{number} ‘{digits}’ is too large")),
    };
    let mut ranges = Vec::new();
    let mut start = 0;
    for part in list.split([',', ' ', '\t']) {
        let (mut low, mut dash, mut from) = (None, false, 0);
        for (at, byte) in part.bytes().enumerate() {
            match byte {
                b'0'..=b'9' => {}
                b'-' if dash => return Err(range.into()),
                b'-' => {
                    low = (at > 0).then(|| read(&part[..at])).transpose()?;
                    if low == Some(0) {
                        return Err(zero.into());
                    }
                    (dash, from) = (true, at + 1);
                }
                _ => {
                    return Err(format!(
                        "invalid {value} {}",
                        bu_quote::locale(&list[start + at..])
                    ))
                }
            }
        }
        start += part.len() + 1;
        let last = &part[from..];
        ranges.push(match (dash, last.is_empty()) {
            (true, true) => match low {
                Some(low) => (low, usize::MAX),
                None => return Err("invalid range with no endpoint: -".into()),
            },
            (true, false) => match (low.unwrap_or(1), read(last)?) {
                (low, high) if high < low => return Err("invalid decreasing range".into()),
                found => found,
            },
            (false, _) => match if last.is_empty() { 0 } else { read(last)? } {
                0 => return Err(zero.into()),
                n => (n, n),
            },
        });
    }
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (lo, hi) in ranges {
        if let Some(last) = merged.last_mut().filter(|last| lo <= last.1) {
            last.1 = last.1.max(hi)
        } else {
            merged.push((lo, hi))
        }
    }
    Ok(merged)
}
/// The positions that sorted ranges leave out.
fn complement(ranges: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut gaps = Vec::new();
    let mut next = 1;
    for &(low, high) in ranges {
        if low > next {
            gaps.push((next, low - 1));
        }
        if high == usize::MAX {
            return gaps;
        }
        next = high + 1;
    }
    gaps.push((next, usize::MAX));
    gaps
}
/// Write the fields of a row that holds at least one delimiter.
fn fields(
    out: &mut impl Write,
    row: &[u8],
    ranges: &[(usize, usize)],
    delim: u8,
    sep: &[u8],
) -> std::io::Result<()> {
    let mut rest = row;
    let mut number = 1;
    let mut printed = false;
    for &(low, high) in ranges {
        loop {
            // The last range often runs to the end and changes nothing.
            if number >= low && high == usize::MAX && sep == [delim] {
                if printed {
                    out.write_all(sep)?
                }
                return out.write_all(rest);
            }
            let end = rest.iter().position(|&b| b == delim);
            if number >= low {
                if printed {
                    out.write_all(sep)?
                }
                out.write_all(&rest[..end.unwrap_or(rest.len())])?;
                printed = true;
            }
            let Some(end) = end else { return Ok(()) };
            rest = &rest[end + 1..];
            number += 1;
            if number > high {
                break;
            }
        }
    }
    Ok(())
}
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("cut");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();

    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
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

    let (mut mode, mut delim, mut outsep, mut term) = ("", None, None, b'\n');
    let (mut invert, mut only) = (false, false);
    let mut list = String::new();
    for o in parsed.options {
        match o.name {
            "fields" | "characters" | "bytes" => {
                if !mode.is_empty() {
                    return diag.usage("only one list may be specified", 1);
                }
                mode = o.name;
                list = o.value.unwrap().to_string_lossy().into_owned();
            }
            "delimiter" => {
                if o.value.unwrap().len() > 1 {
                    return diag.usage("the delimiter must be a single character", 1);
                }
                delim = Some(if o.value.unwrap().is_empty() {
                    b"\0"
                } else {
                    o.value.unwrap().as_encoded_bytes()
                })
            }
            "output-delimiter" => {
                outsep = Some(if o.value.unwrap().is_empty() {
                    b"\0"
                } else {
                    o.value.unwrap().as_encoded_bytes()
                })
            }
            "complement" => invert = true,
            "only-delimited" => only = true,
            "zero-terminated" => term = 0,
            _ => {}
        }
    }
    if mode.is_empty() {
        return diag.usage("you must specify a list of bytes, characters, or fields", 1);
    }
    if mode != "fields" && delim.is_some() {
        return diag.usage(
            "an input delimiter may be specified only when operating on fields",
            1,
        );
    }
    if mode != "fields" && only {
        return diag.usage(
            "suppressing non-delimited lines makes sense\n\tonly when operating on fields",
            1,
        );
    }
    let ranges = match parse_ranges(&list, mode == "fields") {
        Ok(ranges) => ranges,
        Err(e) => return diag.usage(e, 1),
    };
    let delim = delim.unwrap_or(b"\t");
    let sep = outsep.unwrap_or(if mode == "fields" { delim } else { b"" });
    let ranges = if invert { complement(&ranges) } else { ranges };
    let mut failed = false;
    let result = bu_diag::stdout(|out| {
        for file in files {
            let Some(mut input) = diag.input_result(file, bu_io::input(file), &mut failed) else {
                continue;
            };

            let combined = mode == "fields" && delim == [term];
            let mut row = Vec::new();
            loop {
                row.clear();
                let read = if combined {
                    input.read_to_end(&mut row)
                } else {
                    input.read_until(term, &mut row)
                };
                if !matches!(diag.input_result(file, read, &mut failed), Some(1..)) {
                    break;
                }
                let ended = row.last() == Some(&term);
                if ended {
                    row.pop();
                }
                if mode == "fields" {
                    // A newline that separates fields does so also after the only line.
                    if !(row.contains(&delim[0])
                        || combined && ended && (!only || ranges.first().is_some_and(|r| r.0 == 1)))
                    {
                        if only {
                            continue;
                        }
                        out.write_all(&row)?
                    } else {
                        fields(out, &row, &ranges, delim[0], sep)?
                    }
                } else {
                    for (i, &(low, high)) in ranges.iter().enumerate() {
                        if low > row.len() {
                            break;
                        }
                        if i != 0 {
                            out.write_all(sep)?
                        }
                        out.write_all(&row[low - 1..high.min(row.len())])?
                    }
                }
                out.write_all(&[term])?
            }
        }

        Ok(())
    });
    diag.finish(result, u8::from(failed))
}
