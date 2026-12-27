//! A shell whose language is JavaScript. The engine is `bu-js`, and this crate gives it programs,
//! files, and a terminal.
#![forbid(unsafe_code)]

mod braces;
mod complete;
mod jobs;
mod library;
mod lines;
mod own;
mod programs;
mod prompt;
mod rules;
mod session;
mod sh;
mod startup;
mod text;
mod timers;
mod traps;
mod values;
mod words;

use bu_diag::{file_error, NOT_FOUND};
use bu_js::{Limits, Res, Value, Vm};
use bu_sys::signal::SIGINT;
use session::{path, Shell};
use std::{ffi::OsString, fs, io, os::unix::ffi::OsStringExt, process::ExitCode};
use text::{shown, to_js, Bytes};
use words::{Piece, Stop};

const HELP: &str = "\
Usage: bsh [-il] [FILE [ARGUMENT]...]
       bsh [-il] -e TEXT [ARGUMENT]...
       bsh [-il] -c COMMAND [NAME [ARGUMENT]...]
A shell whose language is JavaScript. Without FILE, -e, or -c, read lines from
standard input, with a prompt if that is a terminal.

  -c COMMAND   run one command line
  -e TEXT      run a text of JavaScript
  -i           read lines from standard input with a prompt
  -l, --login  be a login shell, which starts like any other
      --help     display this help and exit
      --version  output version information and exit
";
const USAGE: i32 = 2;

/// What the shell is to run.
enum Work {
    Session,
    Input,
    File(Bytes),
    Text(Bytes),
    Command(Bytes),
}

struct Asked {
    work: Work,
    /// The arguments after that.
    rest: Vec<Bytes>,
}

fn wrong(message: &str) -> ExitCode {
    // There is nowhere else to say it.
    let _ = session::write_all(
        2,
        format!("bsh: {message}\nTry 'bsh --help' for more information.\n").as_bytes(),
    );
    ExitCode::from(USAGE as u8)
}

fn read_arguments(args: impl Iterator<Item = OsString>) -> Result<Asked, ExitCode> {
    let mut args = args.map(OsString::into_vec).peekable();
    let mut asks = false;
    let mut work = None;
    while let Some(word) = args.next_if(|word| word.starts_with(b"-") && word.len() > 1) {
        match &word[..] {
            b"--" => break,
            b"--help" => {
                return Err(bu_diag::Diagnostics("bsh").report_help(HELP, 0));
            }
            b"--version" => {
                return Err(
                    bu_diag::Diagnostics("bsh").report_version(env!("CARGO_PKG_VERSION"), 0)
                );
            }
            b"--login" => continue,
            _ => {}
        }
        if word.starts_with(b"--") {
            return Err(wrong(&format!("unrecognized option '{}'", shown(&word))));
        }
        for &letter in &word[1..] {
            match letter {
                b'i' => asks = true,
                b'l' => {}
                b'c' | b'e' => {
                    let Some(text) = args.next().filter(|_| work.is_none()) else {
                        let letter = char::from(letter);
                        return Err(wrong(&format!("option -{letter} needs one argument")));
                    };
                    work = Some(match letter {
                        b'c' => Work::Command(text),
                        _ => Work::Text(text),
                    });
                }
                letter => {
                    let letter = shown(&[letter]);
                    return Err(wrong(&format!("invalid option -- '{letter}'")));
                }
            }
        }
        if work.is_some() {
            break;
        }
    }
    let work = match work {
        Some(work) => work,
        None if asks => Work::Session,
        None => match args.next() {
            Some(file) => Work::File(file),
            None if bu_sys::isatty_fd(0) && bu_sys::isatty_fd(2) => Work::Session,
            None => Work::Input,
        },
    };
    Ok(Asked {
        work,
        rest: args.collect(),
    })
}

pub fn main(mut args: impl Iterator<Item = OsString>) -> ExitCode {
    // The runtime ignores this one, and a program that takes the place of the shell would too.
    bu_sys::restore_sigpipe();
    bu_sys::shell::close_missing_stdio();
    // The name of the shell, which starts with a hyphen at a login.
    args.next();
    let asked = match read_arguments(args) {
        Ok(asked) => asked,
        Err(status) => return status,
    };
    let shell = Shell::new();
    if let Work::Command(line) = &asked.work {
        if let Some(status) = shell.run_command(line, &asked.rest) {
            return ExitCode::from(status as u8);
        }
    }
    let session = matches!(asked.work, Work::Session);
    shell.interactive.set(session);
    shell.strict.set(!session);
    if session {
        shell.take_control();
    }
    shell.follow_signals();
    let mut vm = Vm::new(shell.clone(), Limits::default());
    library::install(&shell, &mut vm);
    library::give_arguments(&mut vm, &asked.rest);
    match asked.work {
        Work::Session => {
            shell.load_system_file(&mut vm);
            if shell.leaving.get().is_none() {
                shell.load_user_file(&mut vm);
            }
            if shell.leaving.get().is_none() {
                prompt::run(&shell, &mut vm);
            }
        }
        Work::Input => {
            shell.strict.set(false);
            shell.load_system_file(&mut vm);
            if shell.leaving.get().is_none() {
                shell.run_input(&mut vm);
            }
        }
        Work::File(name) => shell.run_file(&mut vm, &name),
        Work::Text(text) => {
            let result = shell.evaluate(&mut vm, "-e", to_js(&text), true);
            shell.finish_script(&mut vm, result);
        }
        Work::Command(line) => {
            let result = shell.run_line(&mut vm, "-c", &line);
            shell.finish_script(&mut vm, result.map(|_| Value::Undefined));
        }
    }
    let status = shell.leaving.get().unwrap_or(shell.status.get());
    let last = shell.last_signal();
    let last = last.or_else(|| (shell.interrupted.get() && !session).then_some(SIGINT));
    // What its trap for the end gets is what the shell ends with.
    let status = last.map_or(status, |signal| 128 + signal);
    if !session {
        shell.end_programs();
    }
    let mut status = shell.run_last_trap(&mut vm, status);
    if !shell.is_written() && status == 0 {
        status = 1;
    }
    shell.terminal.borrow_mut().release();
    if let Some(signal) = last {
        status = shell.die_by(signal);
    }
    ExitCode::from(status as u8)
}

impl Shell {
    /// Run the line of `-c`. Without a result it needs the engine.
    fn run_command(&self, line: &[u8], rest: &[Bytes]) -> Option<i32> {
        let own = line.trim_ascii();
        let name = own
            .iter()
            .position(|b| b" \t".contains(b))
            .unwrap_or(own.len());
        let name = &own[..name];
        if matches!(name, b"exit" | b"logout") && !words::exit_needs_shell(own)
            || words::is_call(own)
        {
            return None;
        }
        let list = match words::needs_shell(line) {
            true => Err(Stop::Shell(String::new())),
            false => words::parse(vec![Piece::Text(line)], &|_| None),
        };
        let words = list.and_then(|list| {
            let commands = list.into_iter().flat_map(|pipeline| pipeline.commands);
            let words: Vec<_> = commands.flat_map(|command| command.words).collect();
            if words.iter().any(|word| braces::expand(word).is_some()) {
                return Err(Stop::Shell(String::new()));
            }
            Ok(words.iter().flat_map(|word| word.expand(self)).collect())
        });
        match words {
            Ok(words) if Vec::is_empty(&words) => Some(0),
            Ok(words)
                if !words::is_of_shell(&words[0])
                    && lines::BUILTINS
                        .iter()
                        .any(|name| name.as_bytes() == words[0]) =>
            {
                None
            }
            Ok(words) if !words::is_of_shell(&words[0]) => Some(self.become_program(words)),
            _ => {
                let mut words = self.other_shell();
                words.extend([b"-c", line].map(<[u8]>::to_vec));
                Some(self.become_program([&words[..], rest].concat()))
            }
        }
    }

    fn run_file(&self, vm: &mut Vm, name: &[u8]) {
        let bytes = match fs::read(path(name)) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.complain(&format!("{}: {}", shown(name), file_error(&error)));
                let missing = error.kind() == io::ErrorKind::NotFound;
                let status = if missing {
                    NOT_FOUND
                } else {
                    bu_diag::CANNOT_EXECUTE
                };
                self.status.set(status.into());
                return;
            }
        };
        let text = library::script(&bytes);
        self.remember_place(name);
        let mut title = shown(name);
        // `import` and `export` make a text a module, in which it can be no script.
        let has = |word: &str| text.find(&word.into(), 0).is_some();
        let module = name.ends_with(b".mjs")
            || (has("import") || has("export")) && vm.check(text.clone()).is_err();
        if module {
            // One file is one module, also if another one imports it.
            if let Ok(place) = fs::canonicalize(path(name)) {
                title = place.to_string_lossy().into_owned();
            }
        }
        let result = match module {
            true => vm
                .run_module(&title, text)
                .and_then(|promise| self.finish_promise(vm, promise)),
            false => self.evaluate(vm, &title, text, false),
        };
        self.finish_script(vm, result);
    }

    /// Let what a script started come to its end, and say how the script ended.
    fn finish_script(&self, vm: &mut Vm, result: Res) {
        let result = result.and_then(|_| self.drive(vm, None));
        self.conclude(vm, result.map(|()| None));
    }

    /// Run what comes from standard input. The first line decides whether that is one script, or
    /// commands of which each runs before the next is read, and which can read there too.
    fn run_input(&self, vm: &mut Vm) {
        let mut whole = Bytes::new();
        let mut ahead: Option<std::vec::IntoIter<Bytes>> = None;
        let mut first = true;
        let mut lines = 0;
        loop {
            let line = match &mut ahead {
                Some(lines) => lines.next(),
                None => match self.read_plain_line() {
                    Ok(line) => line,
                    Err(error) => {
                        self.complain(&format!("standard input: {}", file_error(&error)));
                        self.status.set(1);
                        return;
                    }
                },
            };
            let ends = line.is_none();
            if !whole.is_empty() {
                whole.push(b'\n');
            }
            whole.extend(line.unwrap_or_default());
            let kind = self.read_line(vm, &whole);
            if first && matches!(kind, lines::Line::Script | lines::Line::Unfinished) && !ends {
                first = false;
                let mut rest = Bytes::new();
                while let Ok(Some(line)) = self.read_plain_line() {
                    rest.push(b'\n');
                    rest.extend(line);
                }
                let text = [&whole[..], &rest].concat();
                if vm.check_line(library::script(&text)).is_ok() {
                    self.strict.set(true);
                    let result = self.evaluate(vm, "stdin", library::script(&text), true);
                    return self.finish_script(vm, result);
                }
                let lines = rest.split(|b| *b == b'\n').skip(1).map(<[u8]>::to_vec);
                ahead = Some(lines.collect::<Vec<_>>().into_iter());
            }
            first &= kind == lines::Line::Nothing;
            if matches!(kind, lines::Line::Unfinished | lines::Line::Open) && !ends {
                continue;
            }
            self.above.set(lines);
            lines += 1 + whole.iter().filter(|b| **b == b'\n').count();
            let result = self.run_line(vm, "stdin", &std::mem::take(&mut whole));
            let result = result.and_then(|_| self.drive(vm, None));
            self.conclude(vm, result.map(|()| None));
            if ends || self.leaving.get().is_some() || self.interrupted.get() {
                return;
            }
        }
    }
}
