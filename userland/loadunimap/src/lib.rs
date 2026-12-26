//! loadunimap(8): load the console's Unicode map, the table from characters to
//! the positions of their glyphs in the font, with PIO_UNIMAP
//! (ioctl_console(2)); -o saves the map in use first, read with GIO_UNIMAP.
//! The console is looked up before any file. bu-confont reads and loads the
//! maps.
#![forbid(unsafe_code)]
use bu_confont::{unimap, Report};
use bu_keyboard::front::{last, Front, CONSOLE, HELP, VERSION};
use bu_opt::{Arg, Spec};
use std::{
    ffi::{OsStr, OsString},
    io::Write,
    process::ExitCode,
};

const FRONT: Front = Front {
    name: "loadunimap",
    version: env!("CARGO_PKG_VERSION"),
    help: "Usage: loadunimap [-C DEVICE] [-o FILE] [MAP]
Load the console's Unicode map, the table from characters to the glyphs of
its font, from MAP: a file, or the name of one in /usr/share/unimaps, with
or without its ending, and compressed or not.

  -o, --output=FILE     save the map in use to FILE first
  -C, --console=DEVICE  use this console
  -h, --help            show this help
  -V, --version         show the version",
};
const OPTIONS: &[Spec] = &[
    Spec::new("output", Some('o'), Arg::Required),
    CONSOLE,
    HELP,
    VERSION,
];

/// Save the map in use to `output`, then load `map`. Messages go to `err`
/// after "loadunimap: "; the result is the exit status.
fn run(
    screen: &impl unimap::Screen,
    output: Option<&OsStr>,
    map: Option<&OsStr>,
    err: &mut impl Write,
) -> u8 {
    let mut report = Report {
        name: "loadunimap",
        verbose: false,
        out: err,
    };
    let saved = output.map_or(Ok(()), |path| unimap::save(screen, path, &mut report));
    let done =
        saved.and_then(|()| map.map_or(Ok(()), |m| unimap::load(screen, m, false, &mut report)));
    done.err().unwrap_or(0)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<OsString> = argv.skip(1).collect();
    let start = || {
        let parsed = FRONT.options(OPTIONS, &args)?;
        let output = last(&parsed, "output");
        if parsed.operands.len() > 1 || (output.is_none() && parsed.operands.is_empty()) {
            return Err(FRONT.usage());
        }
        let console = FRONT.console(last(&parsed, "console"))?;
        let map = parsed.operands.first().copied();
        let status = run(&console.0, output, map, &mut bu_sys::messages().lock());
        Ok(ExitCode::from(status))
    };
    start().unwrap_or_else(|status| status)
}

#[cfg(test)]
mod tests;
