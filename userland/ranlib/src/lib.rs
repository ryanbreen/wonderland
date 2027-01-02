#![forbid(unsafe_code)]
use std::{
    ffi::{OsStr, OsString},
    io::Write,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::Path,
    process::ExitCode,
};

const USAGE: &str = "Usage: ranlib [-D|-U] [-t] [@FILE] ARCHIVE ...
Rebuild the indexes of archives.
  -D             write no date, owner, or mode into the index (the default)
  -U             write the current ones
  -t             only update the date of the index
  @FILE          stands for the words in FILE
  --plugin FILE  accepted, without effect
";

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let mut args = Vec::new();
    for arg in argv.skip(1) {
        if let Err(e) = bu_elf::cli::expand(arg.into_vec(), 0, &mut args) {
            complain(e.to_string().as_bytes());
            return ExitCode::FAILURE;
        }
    }
    let diag = bu_diag::Diagnostics("ranlib");
    let version = || diag.version(env!("CARGO_PKG_VERSION"), 0);
    let mut files = vec![];
    let mut actual = false;
    let mut options = true;
    let mut touch = false;
    // The original names an option that it does not have, and goes on.
    let mut unknown = false;
    let mut plugin = false;
    let mut wrong = |text: &[&[u8]]| {
        complain(&text.concat());
        unknown = true;
    };
    for arg in &args {
        if std::mem::take(&mut plugin) {
            continue;
        }
        match &arg[..] {
            b"--" if options => options = false,
            b"--version" if options => return version(),
            b"--help" if options => return diag.help(USAGE, 0),
            // The names for link-time optimization are found without the compiler's plugin.
            b"--plugin" if options => plugin = true,
            s if options && s.starts_with(b"--plugin=") => {}
            s if options && s.starts_with(b"--") => {
                wrong(&[b"unrecognized option '", s, b"'"]);
            }
            s if options && s.len() > 1 && s.starts_with(b"-") => {
                for f in &s[1..] {
                    match f {
                        b'D' => actual = false,
                        b'U' => actual = true,
                        b't' => touch = true,
                        b'h' | b'H' => return diag.help(USAGE, 0),
                        b'v' | b'V' => return version(),
                        _ => wrong(&[b"invalid option -- '", &[*f], b"'"]),
                    }
                }
            }
            _ => files.push(Path::new(OsStr::from_bytes(arg))),
        }
    }
    if plugin {
        wrong(&[b"option '--plugin' requires an argument"]);
    }
    if files.is_empty() && !unknown {
        let _ = std::io::stderr().lock().write_all(USAGE.as_bytes());
        return ExitCode::FAILURE;
    }
    let mut result = ExitCode::SUCCESS;
    for path in files {
        let done = if touch {
            bu_ar::touch_index(path, actual)
        } else {
            bu_ar::reindex(path, actual)
        };
        if let Err(text) = done {
            complain(&text);
            result = ExitCode::FAILURE;
        }
    }
    result
}
fn complain(text: &[u8]) {
    let _ = bu_ar::tell(&[b"ranlib: ", text].concat());
}
