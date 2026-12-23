//! runsv: keep a service, and its log service, running. Written from runsv(8)
//! and the capture image's runit, run as a black box.
#![forbid(unsafe_code)]
mod service;

use bu_service::{complain, event::Signals, reason, Stop, TROUBLE};
use bu_sys::signal::{SIGCHLD, SIGTERM};
use service::{Goal, Service};
use std::{
    ffi::OsString,
    fs,
    io::{self, PipeReader, PipeWriter},
    os::unix::ffi::OsStrExt,
    path::Path,
    process::ExitCode,
};

const USAGE: &str = "runsv dir";
const HELP: &str =
    "Start ./run in dir, and start it again whenever it ends. Run ./finish after it,\n\
    and send its output to the service in ./log, when they exist. Control it with sv.";

/// The service directory's name, which every message starts with.
struct Name(Vec<u8>);

impl Name {
    fn say(&self, level: &str, what: &str, why: Option<&io::Error>) {
        let why = why.map(|e| format!(": {}", reason(e))).unwrap_or_default();
        complain(&[
            b"runsv ",
            &self.0,
            b": ",
            level.as_bytes(),
            b": ",
            what.as_bytes(),
            why.as_bytes(),
        ]);
    }
    fn warning(&self, what: &str, why: &io::Error) {
        self.say("warning", what, Some(why));
    }
    fn fatal(&self, what: &str, why: &io::Error) {
        self.say("fatal", what, Some(why));
    }
}

/// The pipe between a service and its log service. runsv keeps both ends, so
/// either side can start again without losing a line.
struct Log {
    service: Service,
    input: PipeReader,
    output: Option<PipeWriter>,
}

/// What stopped runsv before it could supervise.
struct Fatal(String, io::Error);

fn open_log(name: &Name) -> Result<Option<Log>, Fatal> {
    match fs::metadata("log") {
        Ok(found) if found.is_dir() => (),
        Ok(_) => {
            name.say("warning", "./log: not a directory.", None);
            return Ok(None);
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Fatal("unable to stat ./log".into(), e)),
    }
    let (input, output) = io::pipe().map_err(|e| Fatal("unable to create log pipe".into(), e))?;
    Ok(Some(Log {
        service: Service::open(Path::new("log"))?,
        input,
        output: Some(output),
    }))
}

fn supervise(name: &Name, dir: &OsString) -> Result<(), Fatal> {
    std::env::set_current_dir(dir).map_err(|e| Fatal("unable to change to directory".into(), e))?;
    // Catch signals before the first child can end.
    let mut signals = Signals::catch(&[SIGCHLD, SIGTERM])
        .map_err(|e| Fatal("unable to catch signals".into(), e))?;
    let mut main = Service::open(Path::new("."))?;
    let mut log = open_log(name)?;
    loop {
        for signal in signals.take() {
            if signal == SIGTERM {
                main.command(b'x', name);
            }
        }
        for command in main.commands() {
            main.command(command, name);
        }
        if let Some(log) = &mut log {
            // A log service ends with its service, never on its own.
            for command in log.service.commands() {
                if command != b'x' {
                    log.service.command(command, name);
                }
            }
            log.service.advance(name, Some(&log.input), None);
        }
        let output = log.as_ref().and_then(|log| log.output.as_ref());
        main.advance(name, None, output);
        if main.ended() {
            let Some(log) = &mut log else {
                return Ok(());
            };
            if log.output.take().is_some() {
                // End of input tells the log service to finish.
                log.service.goal = Goal::Exit;
                log.service.record(name);
                log.service.advance(name, Some(&log.input), None);
            }
            if log.service.ended() {
                return Ok(());
            }
        }
        let due = [Some(&main), log.as_ref().map(|log| &log.service)];
        let until = due.into_iter().flatten().filter_map(Service::due).min();
        let mut inputs = vec![main.control()];
        inputs.extend(log.as_ref().map(|log| log.service.control()));
        signals
            .wait(&inputs, until)
            .map_err(|e| Fatal("unable to wait".into(), e))?;
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let args: Vec<_> = argv.skip(1).collect();
    if let [word] = args.as_slice() {
        let stop = match word.as_bytes() {
            b"--help" => Some(Stop::Help),
            b"--version" => Some(Stop::Version),
            _ => None,
        };
        if let Some(stop) = stop {
            return bu_service::stop("runsv", env!("CARGO_PKG_VERSION"), USAGE, HELP, stop, 1);
        }
    }
    let [dir] = args.as_slice() else {
        return bu_service::wrong_use(USAGE, 1);
    };
    let name = Name(dir.as_bytes().to_vec());
    match supervise(&name, dir) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Fatal(what, why)) => {
            name.fatal(&what, &why);
            TROUBLE.into()
        }
    }
}
