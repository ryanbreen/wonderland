#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::{
    io::{self, Write},
    process::ExitCode,
};
const HELP: &str = r#"Usage: unexpand [OPTION]... [FILE]...
  -LIST sets comma-separated stops without enabling interior conversion.
Compress leading blanks into tabs.
  -a, --all  Include interior blanks
  --first-only  Restrict conversion to indentation
  -t, --tabs=LIST  Set spacing or ascending stops. End with /N for
                   multiples of N or +N to repeat from the last stop.
  --help  Show usage    --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("tabs", Some('t'), Arg::Required),
    Spec::new("all", Some('a'), Arg::Flag),
    Spec::new("first-only", None, Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
    // The digits and commas of -LIST, which can stand in several words.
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
    Spec::short_only(",", ','),
];

/// Write the blanks that did not reach a stop.
fn settle(out: &mut impl Write, blanks: &mut Option<(usize, bool)>, col: usize) -> io::Result<()> {
    match blanks.take() {
        Some((pos, _)) => bu_io::pad(out, b' ', col - pos),
        None => Ok(()),
    }
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("unexpand");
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
            "help" => return diag.report_help(HELP, 0),
            "version" => return diag.report_version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let mut files = parsed.operands;
    if files.is_empty() {
        files.push(std::ffi::OsStr::new("-"))
    }

    let mut tabs = Vec::new();
    // The number of -LIST so far. It is a stop of its own at a comma and at the end.
    let mut number = None;
    let mut first_only = false;
    let mut all = false;
    for o in parsed.options {
        match o.name {
            "tabs" => {
                all = true;
                tabs.push(o.value.unwrap_or_default().as_encoded_bytes().to_vec());
            }
            "all" => all = true,
            "first-only" => first_only = true,
            "," => tabs.extend(number.take().map(|n: u64| n.to_string().into_bytes())),
            digit => {
                let more = |n: u64| n.checked_mul(10)?.checked_add(digit.parse().ok()?);
                number = more(number.unwrap_or(0));
                if number.is_none() {
                    return diag.error("tab stop value is too large", 1);
                }
            }
        }
    }
    tabs.extend(number.map(|n| n.to_string().into_bytes()));
    let initial = !all || first_only;
    let quote = |text: &[u8]| {
        String::from_utf8(bu_quote::Style::Locale.quote_bytes(text))
            .expect("locale quoting escapes malformed bytes")
    };
    let stops = match bu_fmt::tabs::Stops::parse(tabs.iter().map(Vec::as_slice), quote) {
        Ok(v) => v,
        Err(errors) => {
            for e in errors {
                diag.error(e, 1);
            }
            return ExitCode::FAILURE;
        }
    };
    let mut col = 0usize;
    let mut leading = true;
    // Where the blanks begin that are read but not written, and whether they can be tabs: there is
    // more than one, or a tab among them. They are never more than up to the next stop.
    let mut blanks: Option<(usize, bool)> = None;
    let mut failed = false;
    let result = bu_diag::stdout(|out| {
        for file in files {
            let Some(input) = diag.input_result(file, bu_io::input(file), &mut failed) else {
                continue;
            };
            let mut input = bu_io::ToEnd::new(input);

            let mut line = Vec::new();
            loop {
                let read = bu_io::read_piece(&mut input, &mut line);
                let Some(ready @ 1..) = diag.input_result(file, read, &mut failed) else {
                    break;
                };
                let graphic = |b: &u8| matches!(b, b'!'..=b'~');
                let mut rest = &line[..ready];
                while let Some(first) = rest.first() {
                    if graphic(first) {
                        settle(out, &mut blanks, col)?;
                    }
                    // After the blanks at its start, such a line stays as it is.
                    if initial && (!leading || graphic(first)) {
                        out.write_all(rest)?;
                        leading = rest.last() == Some(&b'\n');
                        col = 0;
                        break;
                    }
                    // Graphic ASCII takes one column each and stays as it
                    // is, and so does a single space between two words.
                    let mut end = 0;
                    while rest.get(end).is_some_and(graphic)
                        || end > 0
                            && rest[end..].first() == Some(&b' ')
                            && rest[end - 1] != b' '
                            && rest.get(end + 1).is_some_and(graphic)
                    {
                        end += 1
                    }
                    let (run, after) = rest.split_at(end);
                    out.write_all(run)?;
                    col += run.len();
                    leading &= run.is_empty();
                    let end = after.iter().position(graphic);
                    let (mut others, after) = after.split_at(end.unwrap_or(after.len()));
                    rest = after;
                    while let Some((c, bytes)) = match others {
                        [b, ..] if b.is_ascii() => Some((char::from(*b), &others[..1])),
                        // A character has at most four bytes.
                        _ => bu_locale::units(&others[..others.len().min(4)]).next(),
                    } {
                        others = &others[bytes.len()..];
                        if c == '\n' {
                            settle(out, &mut blanks, col)?;
                            out.write_all(b"\n")?;
                            col = 0;
                            leading = true;
                            continue;
                        }
                        if initial && !leading {
                            out.write_all(bytes)?;
                            continue;
                        }
                        if matches!(c, ' ' | '\t') {
                            let Some(stop) = stops.next(col) else {
                                settle(out, &mut blanks, col)?;
                                out.write_all(bytes)?;
                                col += 1;
                                continue;
                            };
                            // All blanks up to the stop, or the tab.
                            let near = others.len().min(stop - col - 1);
                            let more = match c {
                                ' ' => others[..near].iter().take_while(|&&b| b == b' ').count(),
                                _ => 0,
                            };
                            others = &others[more..];
                            let (mut pos, long) =
                                blanks.map_or((col, more > 0 || c == '\t'), |(pos, _)| (pos, true));
                            col = if c == '\t' { stop } else { col + 1 + more };
                            if leading || long {
                                while let Some(next) = stops.next(pos).filter(|&n| n <= col) {
                                    out.write_all(b"\t")?;
                                    pos = next
                                }
                            }
                            blanks = Some((pos, long));
                            continue;
                        }
                        settle(out, &mut blanks, col)?;
                        leading = false;
                        col = match c {
                            '\x08' => col.saturating_sub(1),
                            // As in the original, though a terminal shows none of them.
                            _ if c.is_control() => col + 1,
                            _ => col + bu_locale::wcwidth(c).max(0) as usize,
                        };
                        out.write_all(bytes)?
                    }
                }
                line.drain(..ready);
            }
        }
        settle(out, &mut blanks, col)
    });
    diag.finish(result, u8::from(failed))
}
