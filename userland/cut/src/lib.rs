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
                _ => return Err(format!("invalid {value} ‘{}’", &list[start + at..])),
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
    let selected = |n: usize| {
        let i = ranges.partition_point(|&(_, end)| end < n);
        (ranges.get(i).is_some_and(|&(start, _)| start <= n)) ^ invert
    };
    let mut failed = false;
    let result = bu_io::stdout(|out| {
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
                if row.last() == Some(&term) {
                    row.pop();
                }
                let mut printed = false;
                if mode == "fields" {
                    if !row.contains(&delim[0]) {
                        if only {
                            continue;
                        }
                        out.write_all(&row)?
                    } else {
                        let fields = row.split(|&b| b == delim[0]);
                        for (i, field) in fields.enumerate() {
                            if selected(i + 1) {
                                if printed {
                                    out.write_all(sep)?
                                }
                                out.write_all(field)?;
                                printed = true
                            }
                        }
                    }
                } else {
                    let mut previous = false;
                    for (pos, byte) in row.iter().enumerate() {
                        let index = pos + 1;
                        let take = selected(index);
                        if take {
                            if printed
                                && (!previous
                                    || (!invert
                                        && ranges
                                            .binary_search_by_key(&index, |&(start, _)| start)
                                            .is_ok()))
                            {
                                out.write_all(sep)?
                            }
                            out.write_all(std::slice::from_ref(byte))?;
                            printed = true
                        }
                        previous = take;
                    }
                }
                out.write_all(&[term])?
            }
        }

        Ok(())
    });
    diag.finish(result, u8::from(failed))
}
