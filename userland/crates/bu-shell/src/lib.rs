//! The engine of psh and bash. The language is that of POSIX.1-2024 XCU
//! chapter 2, and what bash(1) adds to it is only there when the program is
//! bash. Messages and unspecified details follow bash, observed as a black
//! box.
#![forbid(unsafe_code)]
use bu_diag::{file_error, Diagnostics, CANNOT_EXECUTE, FAILURE, NOT_FOUND, TROUBLE};
use bu_glob as pattern;
use bu_sys::signal::SIGINT;
use history::Stage;
use input::Input;
use options::Parsed;
use script::Script;
use shell::{Opt, Shell, Strings, Unwind};
use startup::Startup;
use std::{ffi::OsString, io, os::unix::ffi::OsStringExt, process::ExitCode};
use toggles::Toggle;
use traps::Session;

mod arith;
mod ast;
mod bash;
mod braces;
mod builtins;
mod complete;
mod compspec;
mod condition;
mod dash;
mod declare;
mod directory;
mod edit;
mod exec;
mod expand;
mod fc;
mod help;
mod history;
mod input;
mod interactive;
mod jobs;
mod joined;
pub mod loadable;
mod mail;
mod offers;
mod operations;
mod options;
mod parser;
mod printer;
mod prompt;
mod quote;
mod redirect;
mod scope;
mod script;
mod shell;
mod stack;
mod startup;
mod toggles;
mod traps;
mod umask;
mod variables;

/// A program that runs this engine.
pub struct Program {
    pub name: &'static str,
    pub version: &'static str,
    pub help: &'static str,
    /// Whether it has the language of bash.
    pub bash: bool,
    /// Whether it has that of dash. Without either, it is psh.
    pub dash: bool,
    /// What `enable -f` can turn on, which psh does not have.
    pub loadables: &'static [loadable::Loadable],
}

pub fn main(program: &'static Program, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::restore_sigpipe();
    // A script can close or reuse any descriptor, also an inherited one.
    bu_sys::shell::close_missing_stdio();
    if let Err(error) = bu_sys::default_sigchld() {
        return Diagnostics(program.name).error(error, TROUBLE);
    }
    // The handlers of Rust's runtime would let `kill -SEGV $$` pass.
    traps::restore_faults();
    let mut words: Vec<_> = argv.map(OsString::into_vec).collect();
    let name = if words.is_empty() {
        program.name.into()
    } else {
        words.remove(0)
    };
    let mut shell = Shell::new(program, name, Vec::new());
    let mut startup = Startup::default();
    let status = match words.first().map(Vec::as_slice) {
        Some(b"--help") => print(&shell, Print::Help),
        Some(b"--version") => print(&shell, Print::Version),
        _ if program.bash => match long_options(&mut shell, &mut words, &mut startup) {
            Ok(None) => start(&mut shell, words, &startup),
            Ok(Some(what)) => print(&shell, what),
            Err(message) => refuse(&shell, &message),
        },
        _ if program.dash => dash::start(&mut shell, words),
        _ => start(&mut shell, words, &startup),
    };
    // The process ends, so nothing has to be given back piece by piece. That
    // takes a third of the time of a script with thousands of functions.
    std::mem::forget(shell);
    ExitCode::from((status & 0xff) as u8)
}

enum Print {
    Help,
    Version,
}

fn print(shell: &Shell, what: Print) -> i32 {
    let Program {
        name,
        version,
        help,
        bash,
        ..
    } = shell.program;
    let text = match what {
        Print::Help => (*help).to_owned(),
        Print::Version => {
            let line = bu_diag::version_line(name, version);
            let mut text = format!("{line}\n");
            if *bash {
                text += &format!("The shell language of bash, version {}\n", bash::RELEASE);
            }
            text
        }
    };
    let status = builtins::write_out(shell, name.as_bytes(), text.as_bytes());
    status.unwrap_or(1)
}

/// Take the long options, which come before the others.
fn long_options(
    shell: &mut Shell,
    words: &mut Vec<Vec<u8>>,
    startup: &mut Startup,
) -> Result<Option<Print>, Vec<u8>> {
    while let Some(word) = words.first() {
        let double = word.starts_with(b"--");
        let name = word.strip_prefix(b"-").unwrap_or_default();
        let name = name.strip_prefix(b"-").unwrap_or(name);
        match name {
            b"help" => return Ok(Some(Print::Help)),
            b"version" => return Ok(Some(Print::Version)),
            b"login" => startup.login = true,
            b"noprofile" => startup.no_profile = true,
            b"norc" => startup.no_rc = true,
            b"noediting" => startup.no_editing = true,
            b"debug" => {}
            b"debugger" => startup.debugger = true,
            b"dump-strings" => options::list_strings(shell, Strings::Plain),
            b"dump-po-strings" => options::list_strings(shell, Strings::Catalog),
            b"rcfile" | b"init-file" => {
                if words.len() < 2 {
                    return Err([name, b": option requires an argument"].concat());
                }
                startup.rc = Some(words.remove(1));
            }
            b"posix" => options::set_posix(shell, true),
            b"pretty-print" => startup.pretty = true,
            b"restricted" => shell.toggles.set(Toggle::Restricted, true),
            b"verbose" => shell.set_option(Opt::Verbose as usize, true),
            _ if double && !name.is_empty() => {
                return Err([&word[..], b": invalid option"].concat());
            }
            _ => break,
        }
        words.remove(0);
    }
    Ok(None)
}

/// Report a wrong use of the command.
fn refuse(shell: &Shell, message: &[u8]) -> i32 {
    if shell.bash && message.ends_with(b" option name") {
        let own = if message.ends_with(b"shell option name") {
            Vec::new()
        } else {
            [&shell.name[..], b": "].concat()
        };
        complain(shell, &[b"line 0: ", &own[..], message].concat());
        return TROUBLE.into();
    }
    complain(shell, message);
    let name = shell.program.name;
    shell.error_text(format!("Try '{name} --help' for more information.\n").as_bytes());
    TROUBLE.into()
}

/// Report a problem before the first command, where there is no line yet.
fn complain(shell: &Shell, message: &[u8]) {
    shell.error_text(&[&shell.name[..], b": ", message, b"\n"].concat());
}

fn start(shell: &mut Shell, mut words: Vec<Vec<u8>>, startup: &Startup) -> i32 {
    // login, su, and sshd mark the shell that begins a session this way.
    let hyphen = shell.name.starts_with(b"-");
    let short = shell.short_name().to_vec();
    let last = Some(&short[..]);
    let named_sh = shell.bash && matches!(last, Some(b"sh" | b"-sh"));
    if shell.bash && matches!(last, Some(b"rbash" | b"-rbash")) {
        shell.toggles.set(Toggle::Restricted, true);
    }
    if named_sh {
        options::set_posix(shell, true);
    }
    shell.guarded_start = edit::raised();
    shell.past.stage = Stage::Options;
    let known: &[u8] = if shell.bash { b"cislO" } else { b"cisl" };
    let parsed = match options::parse(shell, &words, known) {
        Ok(parsed) => parsed,
        Err(message) => return refuse(shell, &message),
    };
    let Parsed {
        used,
        invocation,
        monitor,
        list,
        toggles,
        off,
        ..
    } = parsed;
    // The variable SHELLOPTS can turn it on too, which is like `set -o history` in a file.
    let names_history = shell.bash && shell.option(Opt::History);
    shell.guarded_start |= shell.option(Opt::Privileged);
    if !settle_privilege(shell) {
        return 1;
    }
    if shell.bash {
        // Without a name, -o and -O list the settings.
        if let Some(table) = list {
            // The editor is off only once the shell knows that it has no prompt.
            let (vi, emacs) = (Opt::Vi as usize, Opt::Emacs as usize);
            let edits = !startup.no_editing && !shell.is_set(vi) && !off.contains(&emacs);
            shell.set_option(emacs, edits || shell.is_set(emacs));
            let _ = options::list(shell, table);
        }
        if let Some(table) = toggles {
            let _ = toggles::list(shell, table);
        }
    }
    words.drain(..used);
    let has = |letter| invocation.contains(&letter);
    let login = hyphen || startup.login || has(b'l');
    shell.toggles.set(Toggle::LoginShell, login);
    shell.from_string = has(b'c');
    let from_stdin = !has(b'c') && (has(b's') || words.is_empty());
    shell.from_stdin = from_stdin;
    shell.interactive = has(b'i') || from_stdin && bu_sys::isatty_fd(0) && bu_sys::isatty_fd(2);
    if shell.interactive {
        shell.toggles.set(Toggle::ExpandAliases, true);
    } else if shell.bash {
        // `-o vi` counts only at a prompt, but `set -o vi` in a script too.
        for option in [Opt::Vi, Opt::Emacs] {
            shell.set_option(option as usize, false);
        }
    }
    if names_history {
        shell.set_option(Opt::History as usize, false);
    }
    shell.start_environment();
    let sizes_history = shell.bash && shell.option(Opt::History);
    if names_history {
        shell.set_option(Opt::History as usize, true);
    }
    let (input, label) = if has(b'c') {
        if words.is_empty() {
            complain(shell, b"-c: option requires an argument");
            return TROUBLE.into();
        }
        let text = words.remove(0);
        if !words.is_empty() {
            shell.name = words.remove(0);
            shell.source.clone_from(&shell.name);
        }
        if shell.bash {
            shell.set_default("BASH_EXECUTION_STRING", &text);
        }
        (Input::text(text, 1), "-c")
    } else if from_stdin {
        (Input::stdin(1), "")
    } else {
        let own = std::mem::replace(&mut shell.name, words.remove(0));
        shell.source.clone_from(&shell.name);
        shell.invoked = Some(own);
        (Input::script(), "")
    };
    let own = shell.invoked.clone();
    let mut script = own.map(|own| (shell.name.clone(), own));
    if !shell.bash {
        if let Some(Err(status)) = script.take().map(|names| begin_script(shell, names)) {
            return status;
        }
    }
    let mut input = input;
    input.lone_ends = shell.bash && label.is_empty();
    input.own = true;
    input.kept = !shell.from_string;
    shell.parameters = words.into();
    // `-O extdebug` came before they were there.
    shell.first_arguments.take();
    shell.session = shell.interactive;
    shell.traps.locked = !shell.interactive;
    shell.traps.enter(Session {
        interactive: shell.interactive,
        control: false,
        own: shell.bash,
    });
    // bash controls jobs at a prompt whatever `+m` says before it.
    let always = shell.bash && shell.interactive;
    shell.jobs.quiet &= !always;
    if always || monitor.unwrap_or(shell.interactive) {
        let mut on = shell.start_control();
        if on && shell.bash && !shell.has_terminal() {
            // Only `set -m` controls jobs without one.
            shell.stop_control();
            on = false;
        }
        if !on && shell.bash {
            let group = match bu_sys::shell::own_group() {
                0 => -1,
                own if own.unsigned_abs() == std::process::id() => -1,
                group => group,
            };
            let start = format!("cannot set terminal process group ({group}): ");
            let reason = file_error(&io::Error::from_raw_os_error(bu_sys::errno::ENOTTY));
            // These two name the shell without its folder, whatever $0 is.
            let name = std::mem::replace(&mut shell.name, short);
            complain(shell, (start + &reason).as_bytes());
            complain(shell, b"no job control in this shell");
            shell.name = name;
        } else if !on && monitor.is_some() {
            complain(shell, b"no terminal for job control");
        }
        shell.set_option(Opt::Monitor as usize, on);
    }
    if shell.interactive {
        shell.start_history(!startup.no_editing, &off);
    }
    // Without a history at the start, no file gets one that starts later. A startup file can
    // take the name away again, and a restricted shell keeps what it finds after them.
    let named = names_history || shell.interactive && !off.contains(&(Opt::History as usize));
    if shell.bash && named {
        shell.name_history();
    }
    shell.past.stage = Stage::Files;
    // With both, the variable counts.
    if sizes_history {
        shell.load_history();
    } else if names_history {
        shell.size_history(true);
    }
    shell.starting = true;
    let mut ready = shell.run_startup_files(startup, login, named_sh);
    shell.starting = false;
    if ready.is_continue() && (startup.debugger || shell.toggles.is(Toggle::ExtDebug)) {
        // A debugger is there for a script, not for a prompt.
        if shell.interactive && input.is_stdin() {
            shell.toggles.set(Toggle::ExtDebug, true);
        } else {
            ready = shell.run_debugger();
        }
    }
    if shell.toggles.is(Toggle::Restricted) {
        shell.restrict();
    }
    // bash opens it only after the file that BASH_ENV names has run.
    if let Some(names) = script.filter(|_| ready.is_continue()) {
        if let Err(status) = begin_script(shell, names) {
            return status;
        }
    }
    if shell.bash && ready.is_continue() {
        shell.begin_history();
    }
    let pretty = startup.pretty && !has(b'c');
    if pretty && shell.interactive {
        let name = shell.short_name().to_vec();
        let text = b": warning: pretty-printing mode ignored in interactive shells\n";
        shell.error_text(&[&name[..], text].concat());
    } else if pretty && ready.is_continue() {
        return shell.pretty_print(&mut input);
    }
    if ready.is_continue() {
        read_commands(shell, input, label);
    }
    shell.run_exit_trap();
    if shell.bash {
        shell.save_history();
    }
    if shell.interactive {
        shell.leave_jobs();
    }
    shell.release_terminal();
    shell.status
}

/// Make room for a long loop, with many free blocks of each common size. An
/// allocator such as that of musl gives a page back once its last block is
/// free. A loop that needs one more block than a page has asked the kernel for
/// the next page in every turn, which could take four fifths of its time.
pub fn hold_pages() {
    const SIZES: [usize; 19] = [
        12, 28, 44, 60, 76, 92, 108, 124, 140, 190, 236, 316, 396, 492, 572, 668, 796, 1004, 1148,
    ];
    for size in SIZES {
        let mut blocks: Vec<_> = (0..24).map(|_| Vec::<u8>::with_capacity(size)).collect();
        std::mem::forget(std::hint::black_box(blocks.pop()));
    }
}

/// Run the commands of the input until it ends or one of them leaves the shell.
fn read_commands(shell: &mut Shell, mut input: Input, label: &str) {
    let (mut ends, mut entries) = (0, shell.entries);
    loop {
        let result = if label == "-c" {
            shell.undone(|shell| shell.run(&mut input, label))
        } else {
            shell.run(&mut input, label)
        };
        if matches!(result, Err(Unwind::Restart)) && label != "-c" {
            continue;
        }
        // After Ctrl-C in a built-in, the rest of a paste does not run either.
        if matches!(result, Err(Unwind::Interrupt)) && shell.status == 128 + SIGINT {
            shell.typing.ahead.clear();
        }
        // A script goes on with its next line after a job that stopped.
        if matches!(result, Err(Unwind::Interrupt)) && (input.is_stdin() || !shell.interactive) {
            input.discard_line();
            continue;
        }
        if result.is_err() || !shell.interactive || !input.is_stdin() {
            break;
        }
        // Only ends without a command between them count.
        ends = if entries == shell.entries {
            ends + 1
        } else {
            1
        };
        entries = shell.entries;
        if shell.ignored_ends() >= ends && (shell.bash || bu_sys::isatty_fd(0)) {
            let login = shell.bash && shell.toggles.is(Toggle::LoginShell);
            let word = if login { "logout" } else { "exit" };
            shell.error_text(format!("Use \"{word}\" to leave the shell.\n").as_bytes());
            input = Input::stdin(input.line + 1);
            input.own = true;
            input.kept = true;
            continue;
        }
        if shell.bash {
            shell.say_exit();
        }
        if !shell.may_leave() {
            input = Input::stdin(input.line + 1);
            input.own = true;
            input.kept = true;
            continue;
        }
        if !shell.bash {
            shell.say_exit();
        }
        shell.log_out(Some(shell.status));
        break;
    }
}

/// Open the script, or say why that fails and give the status for it. The names are
/// that of the script and that of the shell, as they were given. The file that
/// BASH_ENV names can have set BASH_ARGV0, which counts only until now.
fn begin_script(shell: &mut Shell, (script, own): (Vec<u8>, Vec<u8>)) -> Result<(), i32> {
    shell.name.clone_from(&script);
    (shell.script, shell.invoked) = (None, Some(own.clone()));
    let (reason, status, opened) = match open_script(shell) {
        Ok(script) => {
            shell.scripts.insert(0, script);
            return Ok(());
        }
        Err(failure) => failure,
    };
    // bash is the script by the time that it reads one.
    if !shell.bash || !opened {
        shell.name = own;
        shell.invoked = None;
    }
    complain(shell, &[&script[..], b": ", reason.as_bytes()].concat());
    Err(status.into())
}

/// Open the script file, trying `PATH` for a name that is not found here.
/// Messages name the path, and `$0` stays as given. An error comes with its
/// status, and with whether the file did open.
fn open_script(shell: &mut Shell) -> Result<Script, (String, u8, bool)> {
    let script = shell.name.clone();
    let open = |path: &[u8]| {
        let mut script = Script::open(path)?;
        Ok((script.is_binary()?, script))
    };
    let mut result = open(&script);
    let missing = |error: &io::Error| error.kind() == io::ErrorKind::NotFound;
    if result.as_ref().is_err_and(missing) && !script.contains(&b'/') {
        let path = shell.value(b"PATH").unwrap_or_default();
        if let exec::Found::Path(path) = exec::search(&script, &path) {
            result = open(&path);
            shell.source = path;
        }
    }
    let failure = match result {
        Ok((true, _)) => {
            let reason = "cannot execute binary file".to_owned();
            (reason, CANNOT_EXECUTE, true)
        }
        Ok((false, script)) => return Ok(script),
        Err(error) => {
            let status = if missing(&error) {
                NOT_FOUND
            } else {
                CANNOT_EXECUTE
            };
            // It is the first failure that `set -e` sees.
            let status = match shell.bash && shell.option(Opt::ErrExit) {
                true => FAILURE,
                false => status,
            };
            let opened = error.kind() == io::ErrorKind::IsADirectory;
            (file_error(&error), status, opened)
        }
    };
    Err(failure)
}

/// Give up a privilege that came from the mode of the file, unless `-p` keeps it. Each shell
/// does so before it reads anything. False means that it cannot, which ends the shell.
fn settle_privilege(shell: &Shell) -> bool {
    if shell.option(Opt::Privileged) {
        return true;
    }
    let dropped = drop_privilege();
    if let Err(error) = &dropped {
        complain(shell, file_error(error).as_bytes());
    }
    dropped.is_ok()
}

fn drop_privilege() -> io::Result<()> {
    if !edit::raised() {
        return Ok(());
    }
    let (user, group) = (bu_sys::user_ids().0, bu_sys::real_gid());
    bu_sys::process::setresgid(group, group, group)?;
    bu_sys::process::setresuid(user, user, user)
}
