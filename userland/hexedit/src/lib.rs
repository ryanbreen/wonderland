//! hexedit(1). Keep edits in memory until an explicit save.
#![forbid(unsafe_code)]
use std::{
    ffi::OsString,
    io::{self, Write},
    os::unix::ffi::OsStringExt,
    process::ExitCode,
};

mod changes;
mod editor;
mod region;
mod session;
mod view;
use session::{Display, Options, Session};

fn run(argv: impl Iterator<Item = OsString>) -> io::Result<()> {
    let mut args = argv.skip(1);
    let mut file = args.next();
    let mut options = Options {
        length: None,
        sector: false,
        color: false,
    };
    while let Some(word) = &file {
        let value = match word.as_encoded_bytes() {
            // As many bytes as fit are in a row in any case.
            b"-m" | b"--maximize" => None,
            b"-s" | b"--sector" => {
                options.sector = true;
                None
            }
            b"--color" => {
                options.color = true;
                None
            }
            b"-l" | b"--linelength" => Some(args.next()),
            [b'-', b'l', digits @ ..] => {
                Some(Some(OsString::from(&*String::from_utf8_lossy(digits))))
            }
            _ => break,
        };
        if let Some(value) = value {
            let number = value.and_then(|v| v.to_str()?.parse().ok());
            let number = number.ok_or_else(|| io::Error::other(Usage))?;
            options.length = Some(number).filter(|&n: &usize| n > 0);
        }
        file = args.next();
    }
    match file.as_deref().map(|s| s.as_encoded_bytes()) {
        Some(b"--help" | b"-h") => {
            writeln!(bu_sys::stdout(), "{HELP}")?;
            return Ok(());
        }
        Some(b"--version" | b"-V") => {
            writeln!(
                bu_sys::stdout(),
                "{}",
                bu_diag::version_line("hexedit", env!("CARGO_PKG_VERSION"))
            )?;
            return Ok(());
        }
        Some(b"--") => file = args.next(),
        Some([b'-', _, ..]) => return Err(io::Error::other(Usage)),
        _ => (),
    }
    if args.next().is_some() {
        return Err(io::Error::other(Usage));
    }
    let open = |path: OsString| {
        let (file, readonly) =
            session::open(&path).map_err(|e| io::Error::other(Unopened(path.clone(), e)))?;
        Session::new(options, file, &path, readonly)
    };
    let (session, screen) = match file {
        Some(path) => (open(path)?, Display::new()?),
        None => {
            let mut screen = Display::new()?;
            let Some(name) = screen.name()? else {
                return Err(io::Error::other("expected one file"));
            };
            (open(OsString::from_vec(name))?, screen)
        }
    };
    session.run(screen)
}
const HELP: &str = "\
Usage: hexedit [-s] [-m] [-l N] [--color] [FILE]
-s        show a sector of 512 bytes, or a part of one, at a time
-m        show as many bytes in a row as fit, as without an option
-l N      show N bytes in a row
--color   show bytes that are not text in color
F1 shows the keys. F2 saves, Ctrl-X quits, and Ctrl-C quits without saving.";
const USAGE: &str = "usage: hexedit [-s | --sector] [-m | --maximize] [-l<n> | --linelength <n>] [--color] [-h | --help] filename";
#[derive(Debug)]
struct Usage;
impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(USAGE)
    }
}
impl std::error::Error for Usage {}
/// A file that could not be opened, named in its own bytes.
#[derive(Debug)]
struct Unopened(OsString, io::Error);
impl std::fmt::Display for Unopened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // main writes the name's bytes before this reason.
        f.write_str(&self.reason())
    }
}
impl std::error::Error for Unopened {}
impl Unopened {
    fn reason(&self) -> String {
        // The reference reports a name that does not exist as "Not a file.".
        if self.1.kind() == io::ErrorKind::NotFound || self.1.raw_os_error() == Some(2) {
            "Not a file.".into()
        } else {
            bu_diag::file_error(&self.1)
        }
    }
}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    match run(argv) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let mut err = bu_sys::messages().lock();
            let inner = e.get_ref();
            let _ = if inner.is_some_and(|i| i.is::<Usage>()) {
                writeln!(err, "{USAGE}")
            } else if let Some(file) = inner.and_then(|i| i.downcast_ref::<Unopened>()) {
                err.write_all(b"hexedit: ")
                    .and_then(|_| err.write_all(file.0.as_encoded_bytes()))
                    .and_then(|_| writeln!(err, ": {}", file.reason()))
            } else {
                writeln!(err, "hexedit: {}", bu_diag::file_error(&e))
            };
            ExitCode::FAILURE
        }
    }
}
#[cfg(test)]
mod tests;
