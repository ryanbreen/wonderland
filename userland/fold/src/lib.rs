#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::{ffi::OsString, io::Write, process::ExitCode};
const HELP: &str = r#"Usage: fold [OPTION]... [FILE]...
Wrap lines at 80 screen columns.
  -b, --bytes  Count bytes    -c, --characters  Count characters
  -w, --width=N  Set the limit    -s, --spaces  Prefer breaks after blanks
  --help  Show usage    --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("bytes", Some('b'), Arg::Flag),
    Spec::new("characters", Some('c'), Arg::Flag),
    Spec::new("spaces", Some('s'), Arg::Flag),
    Spec::new("width", Some('w'), Arg::Required),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
    // A width right after the dash.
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
/// The original adds the width of a tab to a width without a check.
const WIDEST: usize = usize::MAX - 9;
use std::io::BufRead;
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("fold");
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

    let mut width = 80;
    let mut mode = "columns";
    let mut spaces = false;
    for o in parsed.options {
        match o.name {
            "bytes" | "characters" => mode = o.name,
            "spaces" => spaces = true,
            name => {
                let mut value = OsString::from(if name == "width" { "" } else { name });
                value.push(o.value.unwrap_or_default());
                let s = value.to_str().unwrap_or_default();
                let s = s.trim_start_matches(|c: char| c.is_ascii_whitespace());
                width = match s.parse::<usize>() {
                    Ok(n @ 1..=WIDEST) => n,
                    _ => {
                        let digits = !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
                        let range = ": Numerical result out of range";
                        return diag.error(
                            format!(
                                "invalid number of columns: {}{}",
                                bu_quote::locale(&value),
                                if digits { range } else { "" }
                            ),
                            1,
                        );
                    }
                }
            }
        }
    }
    let mut failed = false;
    let result = bu_diag::stdout(|out| {
        for file in files {
            let Some(input) = diag.input_result(file, bu_io::input(file), &mut failed) else {
                continue;
            };
            // A line can be longer than the memory, or have no end. So what came goes out as soon
            // as it is clear where it ends, and only the last piece waits for more.
            let mut input = bu_io::ToEnd::new(input);
            let mut buf: Vec<u8> = Vec::new();
            let (mut start, mut ended) = (0, false);
            // Where the piece is read up to, with its columns, and behind its last blank.
            let (mut pos, mut col, mut blank) = (0, 0usize, 0);
            // Whether the start of the piece is written already, and a blank in it.
            let (mut begun, mut parted) = (false, false);
            loop {
                let rest = &buf[start..];
                // What ends the piece, and whether that is a newline of its own.
                let mut end = None;
                while pos < rest.len() {
                    // Printable ASCII takes one column in every mode.
                    let room = width.saturating_sub(col).min(rest.len() - pos);
                    let run = &rest[pos..pos + room];
                    let plain = run
                        .iter()
                        .position(|b| !matches!(b, b' '..=b'~'))
                        .unwrap_or(room);
                    if plain != 0 {
                        if spaces {
                            let last = run[..plain].iter().rposition(|&b| b == b' ');
                            blank = last.map_or(blank, |i| pos + i + 1);
                        }
                        pos += plain;
                        col += plain;
                        continue;
                    }
                    let n = match rest[pos] {
                        _ if mode == "bytes" => 1,
                        0xc2..=0xdf => 2,
                        0xe0..=0xef => 3,
                        0xf0..=0xf4 => 4,
                        _ => 1,
                    };
                    if pos + n > rest.len() && !ended {
                        break;
                    }
                    let (ch, n) = rest
                        .get(pos..pos + n)
                        .and_then(|b| std::str::from_utf8(b).ok())
                        .and_then(|s| s.chars().next())
                        .map_or(('\u{fffd}', 1), |c| (c, n));
                    if ch == '\n' {
                        end = Some((pos + 1, true));
                        break;
                    }
                    col = if mode == "bytes" {
                        col + 1
                    } else {
                        match ch {
                            '\t' => col + 8 - col % 8,
                            '\r' => 0,
                            '\x08' => col.saturating_sub(1),
                            _ if mode == "characters" || ch.is_control() => col + 1,
                            _ => col + bu_locale::wcwidth(ch).max(0) as usize,
                        }
                    };
                    if col > width && (pos > 0 || begun) {
                        end = Some((
                            if parted || spaces && blank > 0 {
                                blank
                            } else {
                                pos
                            },
                            false,
                        ));
                        break;
                    }
                    pos += n;
                    if matches!(ch, ' ' | '\t') {
                        blank = pos
                    }
                }
                if let Some((end, own)) = end {
                    out.write_all(&rest[..end])?;
                    if !own {
                        out.write_all(b"\n")?
                    }
                    start += end;
                    (pos, col, blank) = (0, 0, 0);
                    (begun, parted) = (false, false);
                    continue;
                }
                if ended {
                    out.write_all(rest)?;
                    break;
                }
                // Without a blank, the piece ends where it is full, and never before this place.
                parted |= spaces && blank > 0;
                let settled = if parted { blank } else { pos };
                if settled != 0 {
                    out.write_all(&rest[..settled])?;
                    start += settled;
                    (pos, blank, begun) = (pos - settled, 0, true);
                }
                buf.drain(..start);
                start = 0;
                let more = input.fill_buf().map(|more| {
                    buf.extend_from_slice(more);
                    more.len()
                });
                let count = diag.input_result(file, more, &mut failed).unwrap_or(0);
                input.consume(count);
                ended = count == 0;
            }
        }

        Ok(())
    });
    diag.finish(result, u8::from(failed))
}
