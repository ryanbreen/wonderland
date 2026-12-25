#![forbid(unsafe_code)]
use std::{ffi::OsString, io::Write, os::unix::ffi::OsStrExt, path::Path, process::ExitCode};
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let mut files = vec![];
    let mut actual = false;
    let mut options = true;
    let mut touch = false;
    for arg in argv.skip(1) {
        match arg.as_bytes() {
            b"--" if options => options = false,
            b"--version" | b"-V" | b"-v" if options => {
                return bu_diag::Diagnostics("ranlib").version(env!("CARGO_PKG_VERSION"), 0);
            }
            b"--help" | b"-h" | b"-H" if options => {
                bu_sys::println!("Usage: ranlib [-D|-U] [-t] ARCHIVE ...\nRebuild archive indexes with deterministic (-D) or current (-U) metadata.\nUse -t to update the index date.");
                return ExitCode::SUCCESS;
            }
            s if options && s.starts_with(b"--") => {
                complain(&[b"unrecognized option '", s, b"'"].concat());
                return ExitCode::FAILURE;
            }
            s if options && s.starts_with(b"-") => {
                for f in &s[1..] {
                    match f {
                        b'D' => actual = false,
                        b'U' => actual = true,
                        b't' => touch = true,
                        _ => {
                            complain(&[b"invalid option -- '".as_slice(), &[*f], b"'"].concat());
                            return ExitCode::FAILURE;
                        }
                    }
                }
            }
            _ => files.push(arg),
        }
    }
    if files.is_empty() {
        complain(b"missing archive");
        return ExitCode::FAILURE;
    }
    let mut result = ExitCode::SUCCESS;
    for file in files {
        let path = Path::new(&file);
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
    let _ = std::io::stderr()
        .lock()
        .write_all(&[b"ranlib: ", text, b"\n"].concat());
}
