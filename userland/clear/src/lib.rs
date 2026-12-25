//! Clear the display and, unless -x is given, scrollback.
#![forbid(unsafe_code)]

use bu_opt::{Arg::Flag, Spec};
use std::{
    env,
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};

const USAGE: &str = "Usage: clear [-x] [-T TERM]
Erase the terminal's display and, without -x, its scrollback.
  -T TERM  use TERM's description instead of $TERM's
  -x       leave the scrollback in place
  -V       show the version";

const OPTIONS: &[Spec] = &[
    Spec::short_value("term", 'T'),
    Spec::short_only("keep", 'x'),
    Spec::new("version", Some('V'), Flag),
    Spec::new("help", None, Flag),
];

fn complain(text: &[u8]) -> ExitCode {
    let _ = io::stderr().lock().write_all(text);
    ExitCode::FAILURE
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = bu_diag::Diagnostics("clear");
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => {
            return complain(&[b"clear: ", e.as_bytes(), b"\n", USAGE.as_bytes(), b"\n"].concat())
        }
    };
    // The reference takes no operands and answers one with its usage alone.
    if !parsed.operands.is_empty() {
        return complain(&[USAGE.as_bytes(), b"\n"].concat());
    }
    let mut keep_scrollback = false;
    let mut term = None;
    for option in parsed.options {
        match option.name {
            "help" => return diag.help(&format!("{USAGE}\n"), 0),
            "version" => {
                return diag.version(env!("CARGO_PKG_VERSION"), 0)
            }
            "keep" => keep_scrollback = true,
            _ => term = option.value.map(OsStr::to_owned),
        }
    }
    let Some(term) = term.or_else(|| env::var_os("TERM")) else {
        return complain(b"TERM environment variable not set.\n");
    };
    let entry = match bu_terminfo::Entry::load(&term) {
        Ok(entry) => entry,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return complain(&[b"'", term.as_bytes(), b"': unknown terminal type.\n"].concat())
        }
        Err(e) => return complain(format!("clear: {}\n", bu_diag::file_error(&e)).as_bytes()),
    };
    let Some(sequence) = entry.clear(keep_scrollback) else {
        // The reference says nothing of a terminal that cannot be cleared.
        return ExitCode::FAILURE;
    };
    diag.finish(bu_diag::stdout(|out| out.write_all(&sequence)), 0)
}
