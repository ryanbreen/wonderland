//! An awk interpreter. The program is compiled for a stack machine, whose
//! values keep track of whether they came from input.
#![forbid(unsafe_code)]
mod builtins;
mod cli;
mod code;
mod debugger;
mod exact;
mod format;
mod held;
mod hierarchy;
mod inplace;
mod input;
mod lint;
mod modules;
mod network;
mod parser;
mod pattern;
mod pretty;
mod record;
mod report;
mod stored;
mod streams;
mod table;
mod trace;
mod value;
mod vm;
mod wildcard;
use bu_bytes::{ByteSlice, ByteString, Unit};
use std::ffi::OsStr;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::process::ExitCode;

// The lexer and format parser recognize ASCII syntax. Give them a
// reversible one-char-per-byte view, never used for character operations.
fn syntax(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}
fn raw(s: &str) -> Vec<u8> {
    s.chars()
        .map(|c| u8::try_from(c).expect("byte syntax"))
        .collect()
}

fn case(s: &[u8], upper: bool, bytes: bool) -> Vec<u8> {
    if bytes {
        return if upper {
            s.to_ascii_uppercase()
        } else {
            s.to_ascii_lowercase()
        };
    }
    let mut out = ByteString::default();
    for unit in s.units() {
        match unit {
            Unit::Scalar(c) if upper => {
                let mut mapped = c.to_uppercase();
                let first = mapped.next().unwrap();
                out.push_unit(Unit::Scalar(if mapped.next().is_none() {
                    first
                } else {
                    c
                }));
            }
            Unit::Scalar(c) => {
                out.push_unit(Unit::Scalar(c.to_lowercase().next().unwrap_or(c)));
            }
            Unit::Invalid(b) => out.push(b),
        }
    }
    out.0
}

// Keep folded bytes distinct from scalars. Re-decoding the result could
// join neighboring bytes and change the character position returned by index.
fn folded<'a>(s: &'a [u8], cfg: &cli::Config) -> impl Iterator<Item = (char, bool)> + 'a {
    let ascii = cfg.ascii;
    units(s, cfg.bytes).map(move |u| match u {
        // String comparisons lowercase once. Regex folding also equates ς and σ.
        Unit::Scalar(c) => (c.to_lowercase().next().unwrap_or(c), false),
        Unit::Invalid(b) if ascii => (char::from(b.to_ascii_lowercase()), true),
        Unit::Invalid(b) => (bu_regex::fold(char::from(b)), true),
    })
}

fn units(s: &[u8], bytes: bool) -> impl Iterator<Item = Unit> + '_ {
    let (raw, text) = s.split_at(if bytes { s.len() } else { 0 });
    raw.iter().copied().map(Unit::Invalid).chain(text.units())
}

/// What ends the rules before their last statement.
#[derive(Debug)]
enum Flow {
    Next,
    NextFile,
    Exit,
    Fail(Box<Failure>),
    /// The debugger gives the run up, to start again or to end.
    Abandon,
}
#[derive(Debug)]
enum Failure {
    Error(String),
    Open(Vec<u8>, String),
    /// An input that gave nothing in time, and whether it can be asked again.
    Late(String, bool),
    /// Output that is lost, which ends the program wherever it is found.
    Write(String),
    /// Standard output that could not be written at the end.
    Stdout(String),
}
impl Failure {
    fn text(&self) -> &str {
        match self {
            Self::Error(s)
            | Self::Open(_, s)
            | Self::Late(s, _)
            | Self::Write(s)
            | Self::Stdout(s) => s,
        }
    }
}
impl From<String> for Flow {
    #[cold]
    fn from(s: String) -> Self {
        Self::Fail(Box::new(Failure::Error(s)))
    }
}
impl From<&str> for Flow {
    fn from(s: &str) -> Self {
        s.to_owned().into()
    }
}
impl From<std::io::Error> for Flow {
    fn from(e: std::io::Error) -> Self {
        bu_diag::file_error(&e).into()
    }
}
type Res<T> = Result<T, Flow>;

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    run_with_args(env!("CARGO_PKG_VERSION"), argv)
}

pub fn run_with_args(
    version: &'static str,
    argv: impl Iterator<Item = std::ffi::OsString>,
) -> ExitCode {
    let _keeper = bu_sys::heap::keep();
    let cfg = match cli::parse(version, argv) {
        Ok(Some(c)) => c,
        Ok(None) => return ExitCode::SUCCESS,
        Err((status, e)) => {
            use std::io::Write;
            let _ = std::io::stderr().write_all(&e);
            return status.into();
        }
    };
    let name = cfg.name();
    let failed = |status: u8, e: &str| {
        bu_sys::eprintln!("{name}: {e}");
        ExitCode::from(status)
    };
    let program = match parser::compile(&cfg, cfg.pot || cfg.pretty.is_some()) {
        Ok(p) => p,
        Err(e) => {
            let fatal = e.starts_with("fatal: ") || e.contains(": fatal: ");
            return failed(if fatal { 2 } else { 1 }, &e);
        }
    };
    let written = if cfg.pot {
        let messages = report::messages(&cfg, &program);
        Some(report::write(OsStr::new("-"), &messages))
    } else {
        let format = |path| report::write(path, &pretty::source(&cfg, &program, None));
        cfg.pretty.as_deref().map(format)
    };
    if let Some(Err(e)) = written {
        return failed(2, &e);
    }
    let listed = written.is_some();
    if listed && (cfg.pot || cfg.dump.is_none()) {
        return ExitCode::SUCCESS;
    }
    // The program to print is not one to run.
    let program = if listed {
        parser::compile(&cfg, false).unwrap_or_default()
    } else {
        program
    };
    if cfg.debug.is_some() && !listed {
        return debugger::session(cfg, &program);
    }
    let mut vm = match vm::Vm::new(cfg, &program) {
        Ok(vm) => vm,
        Err((status, e)) => return failed(status, &e),
    };
    let result = if listed { vm.assign() } else { vm.execute() };
    if !finish(&mut vm, result) {
        return vm.status.into();
    }
    if let Err(e) = reports(&mut vm) {
        return failed(2, &e);
    }
    let status = vm.status;
    // The end of the process frees every value at once.
    std::mem::forget(vm);
    status.into()
}

/// Write the variables of -d and the profile of -p.
fn reports(vm: &mut vm::Vm) -> Result<(), String> {
    if let Some(path) = vm.cfg.dump.clone() {
        if let Err(Flow::Fail(e)) = vm.build_record().and_then(|()| vm.count_fields()) {
            return Err(e.text().to_owned());
        }
        report::write(&path, &vm.dump())?;
    }
    if let Some(path) = &vm.cfg.profile {
        let program = parser::compile(&vm.cfg, true)?;
        report::write(
            path,
            &pretty::source(&vm.cfg, &program, Some(&vm.profile())),
        )?;
    }
    Ok(())
}

/// The message of what ends the program too early, which it does after its END rules if it has
/// ENDED.
fn complaint(vm: &vm::Vm, ended: bool, flow: Flow) -> Vec<u8> {
    let mut message = vm.fatal(ended).into_bytes();
    match flow {
        Flow::Fail(f) => match *f {
            Failure::Open(path, why) => {
                for part in [b"cannot open file `", &*path, b"' for reading: "] {
                    message.extend_from_slice(part);
                }
                message.extend_from_slice(why.as_bytes());
            }
            f => message.extend_from_slice(f.text().as_bytes()),
        },
        _ => message.extend_from_slice(b"invalid control transfer"),
    }
    message.push(b'\n');
    message
}

/// Close what the program left open after it came to RESULT, and tell of an error. The status
/// is that of the program then, and the result whether there was no error.
fn finish(vm: &mut vm::Vm, result: Res<()>) -> bool {
    let ended = result.is_ok();
    let result = match result {
        Err(Flow::Abandon) => Ok(()),
        result => result,
    };
    let left = vm.drop_edit();
    let closed = vm.close_all(ended);
    let finish = left.and(closed).and(vm.streams.finish());
    let Err(flow) = result.and(finish) else {
        return true;
    };
    if let Flow::Fail(f) = &flow {
        if let Failure::Stdout(why) = &**f {
            vm.lost_output(why);
            vm.status = vm.status.max(1);
            return false;
        }
    }
    use std::io::Write;
    let _ = std::io::stderr().write_all(&complaint(vm, ended, flow));
    vm.status = 2;
    false
}

#[cfg(test)]
mod tests;
