//! renice(1), getpriority(2).
#![forbid(unsafe_code)]
use bu_sys::process::{getpriority, setpriority, Scope};
use bu_sys::accounts::Table;
use std::{io::Write, process::ExitCode};
// Other hosts weight CPU time by nice.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
const CPU_TIME: &str = "";
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")))]
const CPU_TIME: &str = " Breenix does not yet weight CPU time by nice.";

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    bu_sys::restore_sigpipe();
    let mut out = bu_diag::Reports::default();
    let status = run(argv, &mut out);
    out.finish(&bu_diag::Diagnostics("renice"), status)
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
        eprintln!("renice: not enough arguments\nTry 'renice --help' for more information.");
        return ExitCode::FAILURE;
    }
    let Some(n) = priority
        .as_ref()
        .and_then(|s| s.to_str()?.parse::<i32>().ok())
    else {
        let value = priority.as_ref().map(|v| v.as_encoded_bytes()).unwrap_or_default();
        let line = [b"renice: invalid priority '", value, b"'\n"].concat();
        let _ = std::io::stderr().lock().write_all(&line);
        eprintln!("Try 'renice --help' for more information.");
        return ExitCode::FAILURE;
    };
    let mut scope = Scope::Process;
    let mut failed = false;
    let mut pending = true;
    for arg in args {
        scope = match arg.as_encoded_bytes() {
            b"-g" | b"--pgrp" => Scope::Group,
            b"-p" | b"--pid" => Scope::Process,
            b"-u" | b"--user" => Scope::User,
            _ => {
                pending = false;
                let id = arg
                    .to_str()
                    .and_then(|v| v.parse::<u32>().ok())
                    .filter(|&id| id <= i32::MAX as u32)
                    .or_else(|| {
                        if matches!(scope, Scope::User) {
                            Table::Users.id_of(arg.as_encoded_bytes())
                        } else {
                            None
                        }
                    });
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
                    let line = [b"renice: ", what.as_bytes(), arg.as_encoded_bytes(), b"\n"].concat();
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
                    eprintln!("renice: failed to {verb} priority for {id} ({kind}): {reason}")
                }
                continue;
            }
        };
        pending = true
    }
    if pending {
        eprintln!("renice: missing target")
    }
    ExitCode::from(u8::from(failed || pending))
}
