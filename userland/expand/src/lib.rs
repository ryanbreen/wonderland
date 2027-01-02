#![forbid(unsafe_code)]
use bu_bytes::find_byte;
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::{io::Write, process::ExitCode};
const HELP: &str = r#"Usage: expand [OPTION]... [FILE]...
Replace tabs with spaces.
  -i, --initial  Stop at the first nonblank
  -t, --tabs=LIST  Set spacing or ascending stops. End with /N for
                   multiples of N or +N to repeat from the last stop.
  --help  Show usage    --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("tabs", Some('t'), Arg::Required),
    Spec::new("initial", Some('i'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
    // A list right after the dash.
    Spec::short_optional("0", '0'),
    Spec::short_optional("1", '1'),
    Spec::short_optional("2", '2'),
    Spec::short_optional("3", '3'),
    Spec::short_optional("4", '4'),
    Spec::short_optional("5", '5'),
    Spec::short_optional("6", '6'),
    Spec::short_optional("7", '7'),
    Spec::short_optional("8", '8'),
    Spec::short_optional("9", '9'),
];
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("expand");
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

    let mut tabs = Vec::new();
    let mut initial = false;

    for o in parsed.options {
        match o.name {
            "initial" => initial = true,
            // An empty name for the list of -t.
            name => {
                let digit = if name == "tabs" { "" } else { name };
                let rest = o.value.unwrap_or_default().as_encoded_bytes();
                tabs.push([digit.as_bytes(), rest].concat());
            }
        }
    }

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
    let mut failed = false;
    let result = bu_diag::stdout(|out| {
        for file in files {
            let Some(input) = diag.input_result(file, bu_io::input(file), &mut failed) else {
                continue;
            };
            let mut input = bu_io::ToEnd::new(input);

            let mut line = Vec::new();
            loop {
                let read = bu_io::read_piece(&mut input, &mut line, b"");
                let Some(ready @ 1..) = diag.input_result(file, read, &mut failed) else {
                    break;
                };
                let printable = |b: &u8| matches!(b, b' '..=b'~');
                let mut rest = &line[..ready];
                // In most lines nothing but the tabs is out of the ordinary.
                let plain = |ok, b: &u8| ok & (printable(b) | (*b == b'\t'));
                let text = rest.strip_suffix(b"\n").unwrap_or(rest);
                if !initial && text.iter().fold(true, plain) {
                    while let Some(at) = find_byte(rest, b'\t') {
                        out.write_all(&rest[..at])?;
                        col += at;
                        let next = stops.next(col).unwrap_or(col + 1);
                        bu_io::pad(out, b' ', next - col)?;
                        col = next;
                        rest = &rest[at + 1..];
                    }
                    out.write_all(rest)?;
                    col = if rest.ends_with(b"\n") {
                        0
                    } else {
                        col + rest.len()
                    };
                    line.drain(..ready);
                    continue;
                }
                while !rest.is_empty() {
                    // Printable ASCII takes one column each.
                    let end = rest.iter().position(|b| !printable(b));
                    let (run, after) = rest.split_at(end.unwrap_or(rest.len()));
                    out.write_all(run)?;
                    col += run.len();
                    leading &= run.iter().all(|&b| b == b' ');
                    let end = after.iter().position(printable);
                    let (others, after) = after.split_at(end.unwrap_or(after.len()));
                    rest = after;
                    for (c, bytes) in bu_locale::units(others) {
                        if c == '\n' {
                            writeln!(out)?;
                            col = 0;
                            leading = true;
                            continue;
                        }
                        if initial && !leading {
                            out.write_all(bytes)?;
                            continue;
                        }
                        if c == '\t' {
                            let next = stops.next(col).unwrap_or(col + 1);
                            bu_io::pad(out, b' ', next - col)?;
                            col = next;
                            continue;
                        }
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

        Ok(())
    });
    diag.finish(result, u8::from(failed))
}
