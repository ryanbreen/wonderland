//! strace(1): run a program, or follow one that runs, and show each system call that it makes, with its arguments and
//! its result, and each signal that it gets.
//!
//! The kernel tells of the calls through ptrace(2), which only Linux has in this form.
#![forbid(unsafe_code)]
mod decode;
mod fds;
mod filter;
mod follow;
mod inject;
mod names;
mod options;
mod output;
mod sets;
mod show;
mod signatures;
mod stack;
mod start;
mod summary;
mod tips;

use bu_diag::Diagnostics;
use bu_sys::signal::{sigaction, Sigaction};
use bu_sys::tracer::Event;
use options::{Config, Refusal, Request};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::ExitStatusExt;
use std::process::{ExitCode, ExitStatus};

const NAME: &str = "strace";
const HELP: &str = include_str!("help.txt");

fn warn(message: &str) {
    bu_sys::eprintln!("{NAME}: {message}");
}

/// Say why strace can't go on. A refusal without words has been explained already.
fn refused(refusal: &Refusal, name: &OsStr) -> ExitCode {
    let message = &refusal.message;
    if !message.is_empty() {
        let hint = [b"\nTry '", name.as_bytes(), b" -h' for more information."].concat();
        let hint = if refusal.hint { &hint[..] } else { b"" };
        let line = [NAME.as_bytes(), b": ", message.as_bytes(), hint, b"\n"].concat();
        // There is nowhere to say that this failed.
        let _ = std::io::Write::write_all(&mut std::io::stderr(), &line);
    }
    ExitCode::FAILURE
}

pub fn main(mut args: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let name = args.next().unwrap_or_else(|| NAME.into());
    let args: Vec<OsString> = args.collect();
    let (request, operands) = match options::read(&args, warn) {
        Ok(read) => read,
        Err(refusal) => return refused(&refusal, &name),
    };
    match request {
        Request::Help => Diagnostics(NAME).help(HELP, 0),
        Request::Version => Diagnostics(NAME).version(env!("CARGO_PKG_VERSION"), 0),
        Request::Trace(config) if operands.is_empty() && config.attach.is_empty() => {
            show_tip(&config);
            ExitCode::SUCCESS
        }
        Request::Trace(config) => match trace(&config, &operands) {
            Ok(status) => status,
            Err(refusal) => refused(&refusal, &name),
        },
    }
}

fn show_tip(config: &Config) {
    if let Some(tip) = config.tip {
        // Any will do, and the clock is another one each time.
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        bu_sys::eprint!("{}", tips::text(tip, now.subsec_micros() as usize));
    }
}

fn trace(config: &Config, operands: &[&OsStr]) -> Result<ExitCode, Refusal> {
    for injection in &config.injections {
        if let Some((error, value)) = injection.looks_like_error() {
            warn(&format!("Inadvertent injection of error {error} is possible for retval={value}"));
        }
    }
    if !bu_sys::tracer::is_there() {
        return options::refuse("this system cannot trace programs: its kernel has no ptrace(2) like Linux's");
    }
    // Under -D this process becomes the program, and another one traces it. A command that takes the output is a child of
    // that one, because the program would wait for a child that it doesn't know.
    let is_late = config.daemon != 0 && output::Output::is_command(config);
    let early = if is_late { None } else { Some(output::Output::shared(config)?) };
    let program = match operands {
        [] => None,
        _ => Some(start::start(config, operands)?),
    };
    let output = match early {
        Some(output) => output,
        None => output::Output::shared(config)?,
    };
    catch_signals(config);
    let mut tracer = follow::Tracer::new(config, output);
    if let Some(program) = program {
        tracer.follow(program)?;
    }
    if !config.attach.is_empty() {
        tracer.attach()?;
    }
    let end = tracer.run()?;
    show_tip(config);
    if let Some(error) = end.failure.filter(|error| error.kind() != std::io::ErrorKind::BrokenPipe) {
        let name = config.output.as_deref().unwrap_or(b"standard error");
        return options::refuse(options::about("", name, &format!(": {}", bu_diag::file_error(&error))));
    }
    if let Some(signal) = end.signal {
        return Ok(bu_privilege::end_as(ExitStatus::from_raw(signal)).into());
    }
    if config.daemon != 0 {
        return Ok(ExitCode::SUCCESS);
    }
    Ok(match end.program {
        Some(Event::Exited(status)) => (status as u8).into(),
        Some(Event::Killed(signal, _)) => {
            // One core dump is enough.
            let _ = bu_sys::shell::set_limit(bu_sys::shell::Limit::Core, [Some(0), Some(0)]);
            bu_privilege::end_as(ExitStatus::from_raw(signal)).into()
        }
        _ => ExitCode::SUCCESS,
    })
}

/// Hear of the signals that end strace, so that it leaves the programs alone first. Those that stop a background job for
/// using its terminal are for the program.
fn catch_signals(config: &Config) {
    let set = |signal: i32, action: &Sigaction| {
        // The signals are among those that can be caught.
        let _ = sigaction(signal, Some(action), None);
    };
    for signal in [21, 22] {
        set(signal, &Sigaction::ignore());
    }
    for signal in [1, 2, 3, 13, 15] {
        match config.interruptible {
            1 => {}
            2 => set(signal, &Sigaction::counted()),
            _ => set(signal, &Sigaction::ignore()),
        }
    }
    if config.interruptible == 4 {
        set(20, &Sigaction::ignore());
    }
}
