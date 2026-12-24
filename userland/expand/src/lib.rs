#![forbid(unsafe_code)]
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
];
use std::io::BufRead;
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("expand");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let mut args: Vec<_> = argv.skip(1).collect();
    let mut value = false;
    for arg in args.iter_mut().take_while(|a| *a != "--") {
        // The list of -t can begin with a dash, too.
        if std::mem::take(&mut value) {
            continue;
        }
        value = arg.to_str().is_some_and(|s| match s.strip_prefix("--") {
            Some(word) => {
                !word.contains('=')
                    && matches!(
                        bu_opt::long_option(OPTIONS, word.as_bytes()),
                        Ok(("tabs", _))
                    )
            }
            None => s
                .strip_prefix('-')
                .is_some_and(|w| w.trim_start_matches('i') == "t"),
        });
        if let Some(t) = arg
            .to_str()
            .and_then(|s| s.strip_prefix('-'))
            .filter(|t| t.starts_with(|c: char| c.is_ascii_digit()))
        {
            *arg = format!("-t{t}").into();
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
    let mut files = parsed.operands;
    if files.is_empty() {
        files.push(std::ffi::OsStr::new("-"))
    }

    let mut tabs = Vec::new();
    let mut initial = false;

    for o in parsed.options {
        match o.name {
            "tabs" => tabs.push(o.value.unwrap().as_encoded_bytes()),
            "initial" => initial = true,
            _ => {}
        }
    }

    let quote = |text: &[u8]| {
        String::from_utf8(bu_quote::Style::Locale.quote_bytes(text))
            .expect("locale quoting escapes malformed bytes")
    };
    let stops = match bu_fmt::tabs::Stops::parse(tabs, quote) {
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
            let Some(mut input) = diag.input_result(file, bu_io::input(file), &mut failed) else {
                continue;
            };

            let mut line = Vec::new();
            while let Some(1..) =
                diag.input_result(file, input.read_until(b'\n', &mut line), &mut failed)
            {
                let printable = |b: &u8| matches!(b, b' '..=b'~');
                let mut rest = line.as_slice();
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
                        if c == '\x08' {
                            col = col.saturating_sub(1)
                        } else {
                            col += bu_locale::wcwidth(c).max(0) as usize
                        }
                        out.write_all(bytes)?
                    }
                }
                line.clear()
            }
        }

        Ok(())
    });
    diag.finish(result, u8::from(failed))
}
