//! procps-ng kill(1), signal(7).
#![forbid(unsafe_code)]
use bu_sys::{process::kill, real_time, signal::*};
use std::{
    io::{self, Write},
    process::ExitCode,
};
fn name(n: i32) -> &'static str {
    if !cfg!(any(target_os = "macos", target_os = "freebsd")) && n == SIGIO {
        return "POLL";
    }
    signame(n).strip_prefix("SIG").unwrap_or("UNKNOWN")
}
/// The number of a signal, by its name or its number.
pub fn parse(raw: &[u8]) -> Option<i32> {
    if let Ok(n) = std::str::from_utf8(raw).ok()?.parse::<i32>() {
        return (n == 0 || Signal::from_number(n).is_some()).then_some(n);
    }
    let upper = raw.to_ascii_uppercase();
    let s = upper.strip_prefix(b"SIG").unwrap_or(&upper);
    match s {
        b"IOT" => Some(SIGABRT),
        b"IO" | b"POLL" => Some(SIGIO),
        b"CLD" => Some(SIGCHLD),
        _ => (SIGHUP..=LAST_NAMED)
            .find(|&n| name(n).as_bytes() == s)
            .or_else(|| {
                let name = std::str::from_utf8(s).ok()?;
                // The original knows them by RTMIN alone.
                name.starts_with("RTMIN")
                    .then(|| real_time::number(name))
                    .flatten()
            }),
    }
}
fn diagnostic(msg: &str, value: &[u8]) {
    let _ = io::stderr()
        .lock()
        .write_all(&[b"kill: ", msg.as_bytes(), value, b"\n"].concat());
}
/// Print what a name or a number stands for.
fn translate(word: &[u8]) -> io::Result<()> {
    let mut out = bu_sys::stdout();
    match parse(word) {
        Some(n @ SIGHUP..=LAST_NAMED) if word.first().is_some_and(u8::is_ascii_digit) => {
            writeln!(out, "{}", name(n))?
        }
        Some(n @ SIGHUP..=LAST_NAMED) => writeln!(out, "{n}")?,
        _ => diagnostic("unknown signal name ", word),
    }
    Ok(())
}
/// Print the names of the signals, or a table of them with their numbers.
pub fn list(table: bool) -> io::Result<()> {
    let mut out = bu_sys::stdout();
    for n in SIGHUP..=LAST_NAMED {
        if table {
            if n % 7 == 0 {
                writeln!(out, "{n:2} {}", name(n))?
            } else {
                write!(out, "{n:2} {:8}", name(n))?
            }
        } else {
            write!(out, "{}", name(n))?;
            if n != LAST_NAMED {
                write!(out, "{}", if n % 16 == 0 { "\n" } else { " " })?
            }
        }
    }
    writeln!(out)
}
/// The long name of an option, whole or cut short, and a value joined to it.
/// A signal such as -SEGV or -quit is no option.
fn split(word: &[u8]) -> (&[u8], Option<&[u8]>) {
    if let Some(long) = word.strip_prefix(b"--") {
        let end = long.iter().position(|&b| b == b'=').unwrap_or(long.len());
        let (name, value) = (&long[..end], long.get(end + 1..));
        let known = [
            "--list",
            "--signal",
            "--table",
            "--queue",
            "--help",
            "--version",
        ];
        let found = known
            .iter()
            .find(|k| !name.is_empty() && k.as_bytes()[2..].starts_with(name));
        return (found.map_or(word, |k| k.as_bytes()), value);
    }
    if parse(&word[1..]).is_some() {
        return (word, None);
    }
    let option: &[u8] = match word[1..].first() {
        Some(b'l') => b"--list",
        Some(b'L') => b"--table",
        Some(b'q') => b"--queue",
        Some(b's') => b"--signal",
        Some(b'h') if word.len() == 2 => b"--help",
        Some(b'V') if word.len() == 2 => b"--version",
        _ => word,
    };
    (option, word.get(2..).filter(|v| !v.is_empty()))
}
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let mut words = args.iter().map(|a| a.as_encoded_bytes());
    let mut signal = None;
    let mut queued = None;
    let mut targets = Vec::new();
    // Resolve the signal before sending anything, even for PID -SIGNAL.
    while let Some(a) = words.next() {
        if a == b"--" {
            targets.extend(words);
            break;
        }
        if !a.starts_with(b"-") || (signal.is_some() && a.get(1).is_some_and(u8::is_ascii_digit)) {
            targets.push(a);
            continue;
        }
        // The value of an option is joined to it, or is the next word.
        let (option, joined) = split(a);
        let v = match option {
            b"--list" | b"--table" => {
                let table = option == b"--table";
                let name = joined.or_else(|| words.next()).filter(|_| !table);
                return match name.map_or_else(|| list(table), translate) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(_) => ExitCode::FAILURE,
                };
            }
            b"--queue" => {
                let Some(v) = joined.or_else(|| words.next()) else {
                    diagnostic("option needs a value: ", a);
                    return ExitCode::FAILURE;
                };
                let number = std::str::from_utf8(v)
                    .ok()
                    .and_then(|v| v.trim_start().parse().ok());
                let Some(n) = number else {
                    let quoted = [b"'", v, b"'"].concat();
                    diagnostic(
                        "must be an integer value to be passed with the signal.: ",
                        &quoted,
                    );
                    return ExitCode::FAILURE;
                };
                queued = Some(n);
                continue;
            }
            b"--help" => {
                let mut out = bu_diag::Reports::default();
                out.line(format_args!("Usage: kill [-SIGNAL | -s SIGNAL | --signal SIGNAL] [-q NUMBER | --queue NUMBER] [--] PID...\nSend TERM by default, and with -q the NUMBER along with it.\nUse -l [SIGNAL] to list or translate names and -L for a table."));
                return out.finish(&bu_diag::Diagnostics("kill"), ExitCode::SUCCESS);
            }
            b"--version" => {
                let mut out = bu_diag::Reports::default();
                out.line(format_args!(
                    "{}",
                    bu_diag::version_line("kill", env!("CARGO_PKG_VERSION"))
                ));
                return out.finish(&bu_diag::Diagnostics("kill"), ExitCode::SUCCESS);
            }
            b"--signal" => joined.or_else(|| words.next()).unwrap_or_default(),
            _ => &a[1..],
        };
        let Some(n) = parse(v) else {
            diagnostic("unknown signal name ", v);
            return ExitCode::FAILURE;
        };
        signal = Some(n);
    }
    let signal = signal.unwrap_or(SIGTERM);
    if targets.is_empty() {
        let _ = writeln!(io::stderr(), "kill: missing process ID");
        return ExitCode::FAILURE;
    }
    let mut failed = false;
    for arg in targets {
        let Ok(pid) = std::str::from_utf8(arg).unwrap_or("").parse::<i32>() else {
            let _ = io::stderr()
                .lock()
                .write_all(&[b"kill: failed to parse argument: '", arg, b"'\n"].concat());
            failed = true;
            continue;
        };
        let sent = match queued {
            Some(number) => bu_sys::procinfo::sigqueue(pid, signal, number),
            None => kill(pid, signal),
        };
        if let Err(e) = sent {
            let _ = writeln!(io::stderr(), "kill: ({pid}): {}", bu_diag::file_error(&e));
            failed = true
        }
    }
    ExitCode::from(u8::from(failed))
}
