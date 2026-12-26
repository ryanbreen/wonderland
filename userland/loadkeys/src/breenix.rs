//! Load a keymap of Breenix's own, whose actions are not Linux's.
use crate::{Failure, Request, FRONT};
use bu_keyboard::map::{builtin, Map};
use bu_keymap::parse::Builtin;
use std::{
    io::{self, Read},
    path::Path,
    process::ExitCode,
};

pub const BUILTIN: Builtin = crate::builtin::text;

pub const HELP: &str = "Usage: loadkeys [OPTION]... [MAP]...
Load the keymap of each MAP: us, uk, de, fr, dvorak, or a file in the form of
keymaps(5). With no MAP, or with -, read standard input.

  -b, --bkeymap         write a binary keymap for BusyBox, and load nothing
  -c, --clearcompose    clear the compose table first
  -C, --console=DEVICE  use this console
  -d, --default         load the PC US keymap
  -m, --mktable         write the keymap as C source, and load nothing
  -p, --parse           check the keymap, and load nothing
  -q, --quiet           undo an earlier -v
  -s, --clearstrings    clear the function key strings first
  -t, --tkeymap         write the keymap as text, and load nothing
  -u, --unicode         with -b and -m, read the keymap for Unicode mode
  -h, --help            show this help
  -V, --version         show the version

-a and -v are not done here.";

/// The outer error is a console that cannot be reached, already reported.
pub fn run(request: &Request<'_>) -> Result<Result<(), Failure>, ExitCode> {
    let failed = |e: io::Error| Ok(Err(bu_diag::file_error(&e).into_bytes()));
    if request.has("ascii") || request.verbose() {
        return Ok(Err(
            b"Breenix's consoles have no 8-bit mode, and -v is not done".to_vec(),
        ));
    }
    let map = match text(request) {
        Ok(map) => map,
        Err(e) => return failed(e),
    };
    if request.has("parse") {
        return Ok(Ok(()));
    }
    let done = match request.has("tkeymap") {
        true => map.write(&mut bu_sys::stdout(), false, false),
        false => map.install(&FRONT.console(request.device)?),
    };
    match done {
        Ok(()) => Ok(Ok(())),
        Err(e) => failed(e),
    }
}

fn text(request: &Request<'_>) -> io::Result<Map> {
    let mut map = Map::default();
    if request.has("clearcompose") {
        map.accents = Some(Vec::new())
    }
    if request.has("clearstrings") {
        map.strings.extend((0..=255).map(|i| (i, Vec::new())))
    }
    let mut names: Vec<_> = request.maps.clone();
    if request.has("default") {
        if !names.is_empty() {
            return Err(io::Error::other("unexpected map with -d"));
        }
        names.push("us".as_ref());
    } else if names.is_empty() {
        names.push("-".as_ref());
    }
    for name in names {
        if name == "-" {
            let mut bytes = Vec::new();
            io::stdin().read_to_end(&mut bytes)?;
            map.parse(&bytes)?;
        } else if let Some(bytes) = builtin(name.as_encoded_bytes()) {
            map.parse(bytes)?;
        } else {
            let path = Path::new(name);
            let bytes = std::fs::read(path).map_err(|e| {
                io::Error::other(format!("{}: {}", path.display(), bu_diag::file_error(&e)))
            })?;
            map.read(&bytes, path.parent().unwrap_or(Path::new(".")))?;
        }
    }
    Ok(map)
}
