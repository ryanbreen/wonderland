//! An awk interpreter. The program is compiled for a stack machine, whose
//! values keep track of whether they came from input.
#![forbid(unsafe_code)]
mod builtins;
mod cli;
mod code;
mod format;
mod input;
mod parser;
mod pattern;
mod record;
mod streams;
mod table;
mod value;
mod vm;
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
                for ch in c.to_lowercase() {
                    out.push_unit(Unit::Scalar(ch));
                }
            }
            Unit::Invalid(b) => out.push(b),
        }
    }
    out.0
}

// Keep folded bytes distinct from scalars. Re-decoding the result could
// join neighboring bytes and change the character position returned by index.
fn folded(s: &[u8], bytes: bool) -> impl Iterator<Item = (char, bool)> + '_ {
    units(s, bytes).map(|u| match u {
        // String comparisons lowercase once. Regex folding also equates ς and σ.
        Unit::Scalar(c) => (c.to_lowercase().next().unwrap_or(c), false),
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
}
#[derive(Debug)]
enum Failure {
    Error(String),
    Open(Vec<u8>, String),
}
impl Failure {
    fn text(&self) -> &str {
        match self {
            Self::Error(s) | Self::Open(_, s) => s,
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

fn program_name(cfg: &cli::Config) -> String {
    cfg.args
        .first()
        .map_or_else(|| "awk".into(), |s| s.diagnostic().to_string())
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    run_with_args(env!("CARGO_PKG_VERSION"), argv)
}

pub fn run_with_args(
    version: &'static str,
    argv: impl Iterator<Item = std::ffi::OsString>,
) -> ExitCode {
    if let Err(e) = bu_sys::default_sigpipe() {
        eprintln!("{e}");
        return 2.into();
    }
    let cfg = match cli::parse(version, argv) {
        Ok(Some(c)) => c,
        Ok(None) => return ExitCode::SUCCESS,
        Err((status, e)) => {
            use std::io::Write;
            let _ = std::io::stderr().write_all(&e);
            return status.into();
        }
    };
    let name = program_name(&cfg);
    let program = parser::compile(&cfg).map_err(|e| (1, e));
    let mut vm = match program.and_then(|p| vm::Vm::new(cfg, &p)) {
        Ok(vm) => vm,
        Err((status, e)) => {
            eprintln!("{name}: {e}");
            return status.into();
        }
    };
    let result = vm.execute();
    let finish = vm.streams.finish();
    if let Err(f) = result.and(finish) {
        match f {
            Flow::Fail(f) => match *f {
                Failure::Open(path, why) => {
                    use std::io::Write;
                    let mut err = std::io::stderr().lock();
                    let _ = err.write_all(
                        &[
                            name.as_bytes(),
                            b": fatal: cannot open file \x60",
                            &path,
                            b"' for reading: ",
                            why.as_bytes(),
                            b"\n",
                        ]
                        .concat(),
                    );
                }
                Failure::Error(e) => {
                    eprintln!("{name}: cmd. line:{}: fatal: {e}", vm.line());
                }
            },
            _ => eprintln!(
                "{name}: cmd. line:{}: fatal: invalid control transfer",
                vm.line()
            ),
        }
        return 2.into();
    }
    if let Some(path) = vm.cfg.dump.clone() {
        let written = match vm.variables() {
            Ok(vars) => cli::dump(&path, vars),
            Err(_) => Err("cannot write the variables".into()),
        };
        if let Err(e) = written {
            eprintln!("{name}: {e}");
            return 2.into();
        }
    }
    let status = vm.status;
    // The end of the process frees every value at once.
    std::mem::forget(vm);
    status.into()
}

#[cfg(test)]
mod tests;
