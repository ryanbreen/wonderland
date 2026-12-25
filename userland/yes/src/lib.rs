#![forbid(unsafe_code)]
use bu_diag::{Diagnostics, FAILURE};
use bu_opt::{Arg, Spec};
use std::{
    convert::Infallible,
    ffi::{OsStr, OsString},
    io::{self, Write},
    process::ExitCode,
};

const HELP: &str = "Usage: yes [STRING]...
Repeat the STRINGs as one line. With no STRING, repeat y.
  --help     Show this help and exit
  --version  Show the version and exit
  --         End option processing
";

const OPTIONS: &[Spec] = &[
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

/// How much to write at a time. Into a pipe on Linux 8 KiB gave 6 GB/s, 4 KiB and 16 KiB
/// gave 4, and 64 KiB, which fills the pipe, gave 2, because then the two ends take turns.
const BLOCK: usize = 8 * 1024;

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("yes");
    if let Err(error) = bu_sys::default_sigpipe() {
        return diag.error(error, FAILURE);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(parsed) => parsed,
        Err(reason) => return diag.usage_os(&reason, FAILURE),
    };
    let written = match parsed.options.first() {
        Some(option) if option.name == "help" => bu_sys::Stdout.write_all(HELP.as_bytes()),
        Some(_) => {
            let version = bu_diag::version_line("yes", env!("CARGO_PKG_VERSION"));
            bu_sys::Stdout.write_all(format!("{version}\n").as_bytes())
        }
        None => {
            let Err(error) = repeat(&line(&parsed.operands));
            Err(error)
        }
    };
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let reason = bu_diag::file_error(&error);
            diag.error(format_args!("standard output: {reason}"), FAILURE)
        }
    }
}

fn line(operands: &[&OsStr]) -> Vec<u8> {
    let mut line = if operands.is_empty() {
        b"y".to_vec()
    } else {
        operands.join(OsStr::new(" ")).into_encoded_bytes()
    };
    line.push(b'\n');
    line
}

/// Write the line until that fails, as many whole ones at a time as a block has room for.
fn repeat(line: &[u8]) -> io::Result<Infallible> {
    let lines = line.repeat((BLOCK / line.len()).max(1));
    loop {
        bu_sys::Stdout.write_all(&lines)?;
    }
}
