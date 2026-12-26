//! mapscrn(8): load the console's screen map, the table that turns the bytes
//! a program writes into the characters the console shows; -o saves the map in
//! use first. The console is looked up before anything else, as the reference
//! does. bu-confont reads and loads the maps.
#![forbid(unsafe_code)]
use bu_confont::{screen, Report};
use bu_opt::{Arg, Spec};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};

const USAGE: u8 = 64;
const HELP: &str = "Usage: mapscrn [-o FILE] [-C DEVICE] [MAP-FILE]
Load the console's screen map from MAP-FILE, the table that turns each byte
written to the console into the character shown: 256 bytes, 512 bytes of
Unicode values, or lines of two columns, the byte and its character. It is a
file, or the name of one in /usr/share/consoletrans, with or without its
ending, and may be compressed.

  -o, --output=FILE     save the map in use to FILE first
  -C, --console=DEVICE  use this console
  -h, --help            show this help
  -V, --version         show the version";

const OPTIONS: &[Spec] = &[
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("console", Some('C'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

/// Save the map in use to `output`, then load `map`.
fn run(
    screen: &impl screen::Screen,
    output: Option<&OsStr>,
    map: Option<&OsStr>,
    err: &mut impl Write,
) -> Result<(), u8> {
    let mut report = Report {
        name: "mapscrn",
        verbose: false,
        out: err,
    };
    if let Some(output) = output {
        screen::save(screen, output, &mut report)?;
    }
    map.map_or(Ok(()), |map| screen::load(screen, map, &mut report))
}

enum Parsed {
    Run {
        console: Option<OsString>,
        output: Option<OsString>,
        map: Option<OsString>,
    },
    Help,
    Version,
    Usage(OsString),
}

fn parse_args(args: &[OsString]) -> Parsed {
    let (parsed, result) = bu_opt::getopt_partial(OPTIONS, args);
    let (mut console, mut output) = (None, None);
    for option in &parsed.options {
        match option.name {
            "help" => return Parsed::Help,
            "version" => return Parsed::Version,
            "output" => output = option.value.map(OsStr::to_owned),
            _ => console = option.value.map(OsStr::to_owned),
        }
    }
    if let Err(message) = result {
        return Parsed::Usage(message);
    }
    // Operands after the first are ignored, as the reference ignores them.
    let map = parsed.operands.first().map(|o| o.to_os_string());
    Parsed::Run {
        console,
        output,
        map,
    }
}

fn printed(result: io::Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let _ = writeln!(io::stderr(), "mapscrn: {}", bu_diag::file_error(&e));
            ExitCode::FAILURE
        }
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<OsString> = argv.skip(1).collect();
    let mut err = bu_sys::messages().lock();
    match parse_args(&args) {
        Parsed::Help => printed(bu_diag::stdout(|out| writeln!(out, "{HELP}"))),
        Parsed::Version => printed(bu_diag::print_version("mapscrn", env!("CARGO_PKG_VERSION"))),
        Parsed::Usage(message) => {
            let _ = err.write_all(b"mapscrn: ");
            let _ = err.write_all(message.as_bytes());
            let _ = writeln!(err, "\n{HELP}");
            ExitCode::from(USAGE)
        }
        Parsed::Run {
            console,
            output,
            map,
        } => match bu_keyboard::keyboard(console.as_deref()) {
            Ok(screen) => {
                let done = run(&screen.0, output.as_deref(), map.as_deref(), &mut err);
                ExitCode::from(done.err().unwrap_or(0))
            }
            // The console lookup's own words carry no command name.
            Err(e) => {
                let _ = writeln!(err, "{}", bu_diag::file_error(&e));
                ExitCode::FAILURE
            }
        },
    }
}
