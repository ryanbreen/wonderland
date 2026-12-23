//! svok: tell whether a service directory is supervised, by exit status only.
#![forbid(unsafe_code)]
use bu_service::{complain, reason, Stop, TROUBLE};
use std::{ffi::OsString, os::unix::ffi::OsStrExt, path::Path, process::ExitCode};

const USAGE: &str = "svok dir";
const HELP: &str = "Exit with 0 if runsv or supervise runs in dir, and with 100 if not.";
const NOT_RUNNING: u8 = 100;

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let args: Vec<_> = argv.skip(1).collect();
    let Some(dir) = args.first() else {
        complain(&[b"svok: usage: svok dir"]);
        return NOT_RUNNING.into();
    };
    let stop = match dir.as_bytes() {
        b"--help" => Some(Stop::Help),
        b"--version" => Some(Stop::Version),
        _ => None,
    };
    if let Some(stop) = stop {
        return bu_service::stop(
            "svok",
            env!("CARGO_PKG_VERSION"),
            USAGE,
            HELP,
            stop,
            NOT_RUNNING,
        );
    }
    if let Err(e) = sv::enter(Path::new(dir)) {
        complain(&[
            b"svok: fatal: unable to chdir to ",
            dir.as_bytes(),
            b": ",
            reason(&e).as_bytes(),
        ]);
        return TROUBLE.into();
    }
    match sv::running(Path::new(dir)) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => NOT_RUNNING.into(),
        // Never supervised.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => NOT_RUNNING.into(),
        Err(e) => {
            complain(&[
                b"svok: fatal: unable to open ",
                dir.as_bytes(),
                b"/supervise/ok: ",
                reason(&e).as_bytes(),
            ]);
            TROUBLE.into()
        }
    }
}
