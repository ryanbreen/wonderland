//! renice(1), getpriority(2).
#![forbid(unsafe_code)]
use bu_sys::accounts::Table;
use bu_sys::process::{getpriority, setpriority, Scope};
use std::{io::Write, process::ExitCode};
// Other hosts weight CPU time by nice.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
const CPU_TIME: &str = "";
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")))]
const CPU_TIME: &str = " Breenix does not yet weight CPU time by nice.";

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let mut out = bu_diag::Reports::default();
    let status = run(argv, &mut out);
    out.finish(&bu_diag::Diagnostics("renice"), status)
}
/// A number as strtol(3) reads it, which takes blanks before it. One that is too large is as
/// large as it can be.
fn number(text: &[u8]) -> Option<i64> {
    let text = std::str::from_utf8(text).ok()?;
    let blank = |c: char| c.is_ascii_whitespace() || c == '\x0b';
    let text = text.trim_start_matches(blank);
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let most = if text.starts_with('-') {
        i64::MIN
    } else {
        i64::MAX
    };
    Some(text.parse().unwrap_or(most))
}
fn run(argv: impl Iterator<Item = std::ffi::OsString>, out: &mut bu_diag::Reports) -> ExitCode {
    let mut args = argv.skip(1).peekable();
    let mut relative = false;
    match args.peek().map(|a| a.as_encoded_bytes()) {
        Some(b"-h" | b"--help") => {
            out.line(format_args!("Usage: renice [-n | --priority | --relative] N [-p PID | -g GROUP | -u USER]...\nReport and set nice values.{CPU_TIME}\nWith POSIXLY_CORRECT, -n adds N to the old value."));
            return ExitCode::SUCCESS;
        }
        Some(b"-V" | b"--version") => {
            out.line(format_args!(
                "{}",
                bu_diag::version_line("renice", env!("CARGO_PKG_VERSION"))
            ));
            return ExitCode::SUCCESS;
        }
        Some(b"-n" | b"--relative" | b"--priority") => {
            let opt = args.next().unwrap();
            relative =
                opt == "--relative" || opt == "-n" && std::env::var_os("POSIXLY_CORRECT").is_some()
        }
        _ => (),
    }
    let priority = args.next();
    if args.peek().is_none() {
        bu_sys::eprintln!(
            "renice: not enough arguments\nTry 'renice --help' for more information."
        );
        return ExitCode::FAILURE;
    }
    let value = priority
        .as_ref()
        .map(|v| v.as_encoded_bytes())
        .unwrap_or_default();
    // The original takes an empty one for 0.
    let Some(n) = value.is_empty().then_some(0).or_else(|| number(value)) else {
        let line = [b"renice: invalid priority '", value, b"'\n"].concat();
        let _ = std::io::stderr().lock().write_all(&line);
        bu_sys::eprintln!("Try 'renice --help' for more information.");
        return ExitCode::FAILURE;
    };
    let n = n.clamp(i32::MIN.into(), i32::MAX.into()) as i32;
    let mut scope = Scope::Process;
    let mut failed = false;
    for arg in args {
        scope = match arg.as_encoded_bytes() {
            b"-g" | b"--pgrp" => Scope::Group,
            b"-p" | b"--pid" => Scope::Process,
            b"-u" | b"--user" => Scope::User,
            _ => {
                // A user can have a name of digits, which then means that user.
                let named = match scope {
                    Scope::User => Table::Users.named_id(arg.as_encoded_bytes()),
                    _ => Ok(None),
                };
                let number = || {
                    // The original takes the lower half of a larger one, which can be 0.
                    let id = i32::try_from(number(arg.as_encoded_bytes())?).ok()?;
                    u32::try_from(id).ok()
                };
                // One that a directory has without telling its ID is not known, and the reason says so.
                let why = named.as_ref().err().map(|why| format!(": {why}")).unwrap_or_default();
                let id = named.map_or(None, |id| id.or_else(number));
                let kind = match scope {
                    Scope::Process => "process ID",
                    Scope::Group => "process group ID",
                    Scope::User => "user ID",
                };
                let Some(id) = id else {
                    let what = match scope {
                        Scope::User => "unknown user ".into(),
                        _ => format!("bad {kind} value: "),
                    };
                    let line =
                        [b"renice: ", what.as_bytes(), arg.as_encoded_bytes(), why.as_bytes(), b"\n"].concat();
                    let _ = std::io::stderr().lock().write_all(&line);
                    failed = true;
                    continue;
                };
                let mut change = || -> Result<(), (&str, std::io::Error)> {
                    let get = || getpriority(scope, id).map_err(|e| ("get", e));
                    let old = get()?;
                    let wanted = if relative { old.saturating_add(n) } else { n };
                    setpriority(scope, id, wanted).map_err(|e| ("set", e))?;
                    let new = get()?;
                    out.line(format_args!(
                        "{id} ({kind}) old priority {old}, new priority {new}"
                    ));
                    Ok(())
                };
                if let Err((verb, e)) = change() {
                    failed = true;
                    let reason = bu_diag::file_error(&e);
                    bu_sys::eprintln!(
                        "renice: failed to {verb} priority for {id} ({kind}): {reason}"
                    )
                }
                continue;
            }
        };
    }
    // Nothing after the last option is no error, as in -p "$(pidof daemon)" without one.
    ExitCode::from(u8::from(failed))
}
