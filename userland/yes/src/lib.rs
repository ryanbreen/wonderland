#![forbid(unsafe_code)]
use bu_diag::{Diagnostics, FAILURE};
use bu_opt::{Arg, Spec};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    process::ExitCode,
};

const HELP: &str = "\
Usage: yes [OPTION] [STRING]...
Print a line again and again, until its reader has had enough. The line is
the STRINGs, with a space between two of them, or y if there is none.

      --help     print this text, and end
      --version  print the version, and end

Write -- before a STRING that begins with a dash.
";

const OPTIONS: &[Spec] = &[
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

/// A page. Each write has more than one and at most two, unless the line itself is longer. Into
/// a pipe on Linux that gave 3.8 to 5.7 GB/s, where writes of 9 and 12 KiB gave 3.4 and 3.8, and
/// those of 64 KiB gave 2.1.
const PAGE: usize = 4 * 1024;

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("yes");
    if let Err(error) = bu_sys::default_sigpipe() {
        return diag.error(error, FAILURE);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let (parsed, read) = bu_opt::getopt_partial(OPTIONS, &args);
    // The first option decides, whatever is wrong after it, as with GNU's yes.
    if let (Err(reason), []) = (read, parsed.options.as_slice()) {
        return diag.usage_os(&reason, FAILURE);
    }
    let written = match parsed.options.first() {
        Some(option) if option.name == "help" => bu_sys::Stdout.write_all(HELP.as_bytes()),
        Some(_) => {
            let version = bu_diag::version_line("yes", env!("CARGO_PKG_VERSION"));
            bu_sys::Stdout.write_all(format!("{version}\n").as_bytes())
        }
        None => Err(repeat(line(&parsed.operands))),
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

/// Write the line until that fails, and tell why it did.
fn repeat(mut lines: Vec<u8>) -> io::Error {
    // Doubling keeps the lines whole.
    while lines.len() <= PAGE {
        lines.extend_from_within(..);
    }
    loop {
        if let Err(error) = bu_sys::Stdout.write_all(&lines) {
            return error;
        }
    }
}
