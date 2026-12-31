//! traceroute, as Debian's package of that name has it: many probes at once, and a line for each
//! router that answers them.
#![forbid(unsafe_code)]
mod extensions;
mod options;
mod packets;
mod systems;
#[cfg(test)]
mod tests;
mod trace;

use options::Request;
use std::{ffi::OsString, io, process::ExitCode};

/// Why there is no trace, or no more of one.
pub enum Stop {
    /// The command line does not work, status 2.
    Usage(OsString),
    /// The system does not let the trace go on, status 1.
    Failed(OsString),
    Output(io::Error),
}
impl Stop {
    fn usage(text: &str) -> Self {
        Self::Usage(text.into())
    }
}
impl From<OsString> for Stop {
    fn from(text: OsString) -> Self {
        Self::Usage(text)
    }
}
impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        Self::Output(error)
    }
}

fn run(args: &[OsString]) -> Result<(), Stop> {
    let mut out = bu_sys::stdout();
    match options::parse(args)? {
        Request::Help => bu_sys::println!("{}", options::HELP),
        Request::Details(text) => bu_sys::println!("{text}"),
        Request::Version => {
            bu_sys::println!("{}", bu_diag::version_line("traceroute", env!("CARGO_PKG_VERSION")))
        }
        Request::Trace(o) => {
            let mut trace = trace::Trace::new(&o)?;
            trace.heading(&mut out)?;
            trace.run(&mut out)?;
        }
    }
    Ok(())
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let (status, text) = match run(&args) {
        Ok(()) => return ExitCode::SUCCESS,
        Err(Stop::Usage(text)) => (2, text),
        Err(Stop::Failed(text)) => (1, text),
        Err(Stop::Output(error)) => (1, bu_diag::write_error(&error).into()),
    };
    let mut line = OsString::from("traceroute: ");
    line.push(text);
    line.push("\n");
    let _ = io::Write::write_all(&mut io::stderr().lock(), line.as_encoded_bytes());
    ExitCode::from(status)
}
