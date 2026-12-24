//! The engine of psh and bash. The language is that of POSIX.1-2024 XCU
//! chapter 2, and what bash(1) adds to it is only there when the program is
//! bash. Messages and unspecified details follow bash, observed as a black
//! box.
#![forbid(unsafe_code)]
use bu_diag::{file_error, Diagnostics, CANNOT_EXECUTE, NOT_FOUND, TROUBLE};
use input::Input;
use options::Parsed;
use script::Script;
use shell::{Opt, Shell, Unwind};
use std::{ffi::OsString, io, ops::ControlFlow, os::unix::ffi::OsStringExt, process::ExitCode};
use traps::Session;

mod arith;
mod ast;
mod bash;
mod braces;
mod builtins;
mod condition;
mod declare;
mod directory;
mod edit;
mod exec;
mod expand;
mod fc;
mod input;
mod jobs;
mod operations;
mod options;
mod parser;
mod pattern;
mod printer;
mod prompt;
mod quote;
mod redirect;
mod script;
mod shell;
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
        _ => start(&mut shell, words, &startup),
    };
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

/// What the long options of bash ask for.
#[derive(Default)]
struct Startup {
    login: bool,
    /// Run the files of a login shell only if this is not set.
    bare: bool,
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
            b"noprofile" => startup.bare = true,
            b"norc" | b"noediting" => {}
            b"posix" => options::set_posix(shell, true),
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
    let last = shell.name.rsplit(|&b| b == b'/').next();
    let named_sh = shell.bash && matches!(last, Some(b"sh" | b"-sh"));
    if named_sh {
        options::set_posix(shell, true);
    }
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
        ..
    } = parsed;
    if shell.bash {
        if let Err(error) = drop_privilege() {
            complain(shell, file_error(&error).as_bytes());
            return 1;
        }
        // Without a name, -o and -O list the settings.
        if let Some(table) = list {
            let _ = options::list(shell, table);
        }
        if let Some(table) = toggles {
            let _ = toggles::list(shell, table);
        }
    }
    words.drain(..used);
    let has = |letter| invocation.contains(&letter);
    let login = hyphen || startup.login || has(b'l');
    if login {
        shell.toggles.set_login();
    }
    shell.from_string = has(b'c');
    let from_stdin = !has(b'c') && (has(b's') || words.is_empty());
    shell.from_stdin = from_stdin;
    shell.interactive =
        has(b'i') || from_stdin && words.is_empty() && bu_sys::isatty_fd(0) && bu_sys::isatty_fd(2);
    if shell.interactive {
        shell.toggles.set(toggles::Toggle::ExpandAliases, true);
    }
    shell.start_environment();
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
        (Input::stdin(), "")
    } else {
        let own = std::mem::replace(&mut shell.name, words.remove(0));
        shell.source.clone_from(&shell.name);
        let script = match open_script(shell) {
            Ok(script) => script,
            Err((reason, status)) => {
                let script = std::mem::replace(&mut shell.name, own);
                complain(shell, &[&script[..], b": ", reason.as_bytes()].concat());
                return status.into();
            }
        };
        shell.scripts.push(script);
        (Input::script(), "")
    };
    shell.parameters = words;
    shell.session = shell.interactive;
    shell.traps.locked = !shell.interactive;
    shell.traps.enter(Session {
        interactive: shell.interactive,
        control: false,
    });
    if monitor.unwrap_or(shell.interactive) {
        let on = shell.start_control();
        if !on && monitor.is_some() {
            complain(shell, b"no terminal for job control");
        }
        shell.set_option(Opt::Monitor as usize, on);
    }
    // With --posix, bash reads no profile, but under the name sh it does.
    let reads = !shell.bash || shell.lenient() || named_sh;
    let mut ended = login && reads && !startup.bare && read_profiles(shell).is_break();
    if !ended && shell.lenient() && !shell.interactive {
        ended = read_env(shell, b"BASH_ENV").is_break();
    }
    if !ended && shell.interactive && !shell.lenient() {
        ended = read_env(shell, b"ENV").is_break();
    }
    if !ended {
        read_commands(shell, input, label);
    }
    shell.run_exit_trap();
    if shell.interactive {
        shell.hang_up();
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
    loop {
        let result = shell.run(&mut input, label);
        // A script goes on with its next line after a job that stopped.
        if matches!(result, Err(Unwind::Interrupt)) && (input.is_stdin() || !shell.interactive) {
            input.discard_line();
            continue;
        }
        // `set -o ignoreeof` asks for `exit` instead of the end of the file.
        if result.is_err() || !shell.interactive || !input.is_stdin() {
            break;
        }
        if shell.option(Opt::IgnoreEof) && bu_sys::isatty_fd(0) {
            shell.error_text(b"Use \"exit\" to leave the shell.\n");
            input = Input::stdin();
            continue;
        }
        if !shell.may_leave() {
            input = Input::stdin();
            continue;
        }
        shell.error_text(b"exit\n");
        break;
    }
}

/// Open the script file, trying `PATH` for a name that is not found here.
/// Messages name the path, and `$0` stays as given.
fn open_script(shell: &mut Shell) -> Result<Script, (String, u8)> {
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
    let (reason, status) = match result {
        Ok((true, _)) => ("cannot execute binary file".to_owned(), CANNOT_EXECUTE),
        Ok((false, script)) => return Ok(script),
        Err(error) => {
            let status = if missing(&error) {
                NOT_FOUND
            } else {
                CANNOT_EXECUTE
            };
            (file_error(&error), status)
        }
    };
    Err((reason, status))
}

/// Give up a privilege that came from the mode of the file, as bash does
/// without -p.
fn drop_privilege() -> io::Result<()> {
    if !edit::raised() {
        return Ok(());
    }
    let (user, group) = (bu_sys::user_ids().0, bu_sys::real_gid());
    bu_sys::process::setresgid(group, group, group)?;
    bu_sys::process::setresuid(user, user, user)
}

/// An interactive shell runs the file that `ENV` names, and bash runs that of
/// `BASH_ENV` before a script, unless the privilege was raised.
fn read_env(shell: &mut Shell, variable: &[u8]) -> ControlFlow<()> {
    if edit::raised() {
        return ControlFlow::Continue(());
    }
    let Some(name) = shell.value(variable).filter(|name| !name.is_empty()) else {
        return ControlFlow::Continue(());
    };
    let Ok(name) = shell.expand_prompt(name) else {
        return ControlFlow::Continue(());
    };
    read_file(shell, &name, false)
}

/// A login shell runs the system's profile, and then the user's own.
fn read_profiles(shell: &mut Shell) -> ControlFlow<()> {
    read_file(shell, b"/etc/profile", true)?;
    let home = shell.value(b"HOME").filter(|home| !home.is_empty());
    let Some(home) = home.filter(|_| !edit::raised()) else {
        return ControlFlow::Continue(());
    };
    let own = [&b"/.bash_profile"[..], b"/.bash_login"].into_iter();
    let own = own.filter(|_| shell.lenient());
    let mut files = own.map(|name| [&home[..], name].concat());
    let readable = |path: &Vec<u8>| bu_sys::check_access(path, bu_sys::Access::READ).is_ok();
    let first = files.find(readable);
    let first = first.unwrap_or_else(|| [&home[..], b"/.profile"].concat());
    read_file(shell, &first, true)
}

/// Run a file before the first command. A failure in it does not end the
/// session, and `exit` does.
fn read_file(shell: &mut Shell, name: &[u8], optional: bool) -> ControlFlow<()> {
    match Script::open(name) {
        Ok(script) => {
            shell.scripts.push(script);
            // `return` ends the file, as in one that `.` reads.
            shell.returns += 1;
            let result = shell.run(&mut Input::script(), "");
            shell.returns -= 1;
            shell.scripts.pop();
            if matches!(result, Err(Unwind::Exit)) {
                return ControlFlow::Break(());
            }
        }
        Err(error) if optional && error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => complain(
            shell,
            &[name, b": ", file_error(&error).as_bytes()].concat(),
        ),
    }
    ControlFlow::Continue(())
}
