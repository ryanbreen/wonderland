//! jq: pick, change, and calculate values in JSON with a small language.
#![forbid(unsafe_code)]
mod builtins;
mod compile;
mod dates;
mod formats;
mod input;
mod machine;
mod math;
mod modules;
mod number;
mod object;
mod operate;
mod options;
mod print;
mod read;
mod regex;
mod syntax;
mod tree;
mod trials;
mod utf8;
mod value;

use input::Inputs;
use machine::{Env, Machine};
use modules::Modules;
use operate::Stop;
use print::Style;
use options::{Ending, Options};
use std::ffi::OsString;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use value::Value;

/// The output is written in pieces of this many bytes.
const PIECE: usize = 1 << 16;
/// How much stack there can be: a program can call its functions this deeply. The system lends it
/// as it fills.
const STACKS: [usize; 2] = [1 << 30, 256 << 20];
/// The stack of the first thread, of which this much is counted on.
const SMALL: usize = 4 << 20;
/// Left for whatever runs between two checks.
const RESERVE: usize = 256 << 10;

pub fn main(arguments: Vec<OsString>) -> ExitCode {
    bu_sys::restore_sigpipe();
    for size in STACKS {
        let done = std::thread::scope(|scope| {
            let run = || run(&arguments, size - RESERVE);
            let thread = std::thread::Builder::new().stack_size(size).spawn_scoped(scope, run);
            thread.ok().map(|thread| thread.join())
        });
        match done {
            Some(Ok(status)) => return status.into(),
            Some(Err(panic)) => std::panic::resume_unwind(panic),
            None => {}
        }
    }
    run(&arguments, SMALL - RESERVE).into()
}

/// The text of the program, and the directory that its modules are looked for in.
fn text(options: &Options) -> Result<(String, PathBuf), u8> {
    let here = std::env::current_dir().unwrap_or_default();
    let Some(program) = &options.program else { return Ok((".".into(), here)) };
    if !options.from_file {
        return Ok((program.to_string_lossy().into_owned(), here));
    }
    match std::fs::read(program) {
        Ok(text) => {
            let whole = modules::whole(Path::new(program));
            let directory = whole.parent().map_or(here, Path::to_path_buf);
            Ok((after_shell(&utf8::lossy(&text)).into(), directory))
        }
        Err(error) => {
            let reason = match error.kind() {
                std::io::ErrorKind::IsADirectory => "It's a directory".into(),
                _ => bu_sys::errno::reason(&error),
            };
            bu_sys::eprintln!("jq: Could not open {}: {reason}", program.display());
            Err(2)
        }
    }
}

/// The program of a file that a shell can run too. After a first line with #!, a comment that
/// ends in a backslash says that the line below it, such as exec jq -f "$0", is for the shell.
fn after_shell(text: &str) -> &str {
    let mut lines = text.splitn(4, '\n');
    match (lines.next(), lines.next(), lines.next()) {
        (Some(first), Some(comment), Some(_))
            if first.starts_with("#!")
                && comment.starts_with('#')
                && comment.ends_with('\\')
                && !comment.ends_with("\\\\") =>
        {
            lines.next().unwrap_or_default()
        }
        _ => text,
    }
}

/// Where the results go.
struct Output {
    buffer: Vec<u8>,
    each: bool,
}
impl Output {
    fn flush(&mut self) -> Result<(), Stop> {
        let result = bu_sys::Stdout.write_all(&self.buffer);
        self.buffer.clear();
        result.map_err(|error| {
            let reason = bu_sys::errno::reason(&error);
            bu_sys::eprintln!("jq: error: writing output failed: {reason}");
            Stop::Exit(2)
        })
    }

    /// Add a line.
    fn say(&mut self, text: std::fmt::Arguments) {
        self.buffer.extend_from_slice(text.to_string().as_bytes());
        self.buffer.push(b'\n');
    }
}

/// Write why a program does not compile.
fn tell(mistakes: &[String]) {
    for mistake in mistakes {
        bu_sys::eprintln!("{mistake}");
    }
    let more = if mistakes.len() == 1 { "" } else { "s" };
    bu_sys::eprintln!("jq: {} compile error{more}", mistakes.len());
}

fn run(arguments: &[OsString], stack: usize) -> u8 {
    let options = &match options::read(arguments.to_vec()) {
        Ok(options) => options,
        Err(status) => return status,
    };
    if let Some(trials) = &options.trials {
        return trials::run(options, trials, stack);
    }
    let (text, origin) = match text(options) {
        Ok(program) => program,
        Err(status) => return status,
    };
    let search: Vec<String> = options.search.clone();
    let constants = compile::constants(&options.named, &options.positional);
    let mut shared = compile::Shared::new(Modules::new(search.clone(), constants));
    let tree = match modules::program(&text, &origin, &mut shared) {
        Ok(tree) => tree,
        Err(mistakes) => {
            tell(&mistakes);
            return 3;
        }
    };
    let files = options.files.clone();
    let inputs =
        Inputs::new(files, options.form, options.slurp, options.records, options.stream_errors);
    let search = search.into_iter().map(Value::from).collect::<Vec<_>>().into();
    let origin = origin.as_os_str().as_encoded_bytes().into();
    let notes = Style { indent: None, ..options.style.clone() };
    let machine = Machine::new(inputs, search, origin, notes, stack);
    let each = options.unbuffered || std::io::stdout().is_terminal();
    let mut output = Output { buffer: Vec::with_capacity(PIECE * 2), each };
    let mut last = None;
    let mut status = 0;
    let mut null = options.null.then_some(Value::Null);
    let env = Env::default();
    let ended = loop {
        let value = match null.take() {
            Some(value) => value,
            None if options.null => break None,
            None => {
                let next = machine.inputs.borrow_mut().next();
                match next {
                    Ok(Some(value)) => value,
                    Ok(None) => break None,
                    Err(Stop::Error(message)) => {
                        let message = message.text().unwrap_or_default();
                        bu_sys::eprintln!("jq: parse error: {message}");
                        status = 5;
                        break None;
                    }
                    Err(_) => break None,
                }
            }
        };
        let result = machine.run(tree, &env, value, (), &mut |value, ()| {
            last = Some(value.is_true());
            write(options, &mut output.buffer, &value)?;
            if output.each || output.buffer.len() >= PIECE {
                return output.flush();
            }
            Ok(())
        });
        match result {
            // Only what comes last counts.
            Ok(()) | Err(Stop::Break(_)) => status = 0,
            Err(Stop::Exit(status)) => break Some(status),
            Err(Stop::Error(error)) => {
                status = 5;
                let place = machine.inputs.borrow_mut().place();
                match error.text() {
                    Some(message) => bu_sys::eprintln!("jq: error (at {place}): {message}"),
                    None => {
                        let mut text = Vec::new();
                        print::Style::default().write(&mut text, &error);
                        let text = String::from_utf8_lossy(&text);
                        bu_sys::eprintln!("jq: error (at {place}) (not a string): {text}");
                    }
                }
            }
        }
    };
    if let Err(Stop::Exit(status)) = output.flush() {
        return status;
    }
    match (ended, last) {
        _ if machine.inputs.borrow().failed() => 2,
        (Some(status), _) => status,
        _ if status != 0 || !options.exit_status => status,
        (_, Some(true)) => 0,
        (_, Some(false)) => 1,
        (_, None) => 4,
    }
}

fn write(options: &Options, out: &mut Vec<u8>, value: &Value) -> operate::Result<()> {
    let text = value.text_bytes().filter(|_| options.raw);
    if options.records && text.is_none() {
        out.push(0x1e);
    }
    match text {
        Some(text) if options.ending == Ending::Nul && text.contains(&0) => {
            return operate::fail(
                "Cannot dump a string containing NUL with --raw-output0 option",
            );
        }
        Some(text) if !options.style.ascii => out.extend_from_slice(text),
        Some(_) => options.style.plain(out, value, 0),
        None => options.style.write(out, value),
    }
    match options.ending {
        Ending::Newline => out.push(b'\n'),
        Ending::Nul => out.push(0),
        Ending::Nothing => {}
    }
    Ok(())
}
