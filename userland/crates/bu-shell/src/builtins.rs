//! Built-in utilities, POSIX.1-2024 XCU 2.15 and the pages it names.
use crate::{
    ast::Bytes,
    bash, compspec, declare, directory, exec,
    exec::{Found, Lookup},
    fc, help, history,
    input::{Host, Input},
    interactive::{self, Asked, Typed},
    jobs, options,
    parser::{is_keyword, is_name},
    pattern::Charset,
    prompt, quote,
    script::Script,
    shell::{
        is_current, read_part, time_limit, write_all, Call, End, Flow, NameHasher, Opt, Shell,
        Unwind,
    },
    stack,
    toggles::{self, Toggle},
    traps, umask,
    variables::Item,
};
use bu_diag::{file_error, FAILURE, NOT_FOUND, TROUBLE};
use bu_fmt::escape;
use bu_sys::{
    errno::EBADF,
    screen::poll_input,
    shell::{self as sys, Limit},
    signal::{Signal, SignalSet, SIGALRM, SIGPIPE},
    terminal::lflag,
    terminal_attributes,
};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    ffi::{OsStr, OsString},
    fs::File,
    hash::BuildHasherDefault,
    io,
    os::{
        fd::AsFd,
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::FileTypeExt,
            fs::MetadataExt,
        },
    },
    path::Path,
    process::ExitCode,
    sync::LazyLock,
    time::{Duration, Instant},
};

pub struct Builtin {
    name: &'static str,
    /// Found before functions, and an error in it ends a script.
    pub special: bool,
    pub run: fn(&mut Shell, &[Bytes]) -> Flow<i32>,
}

const fn special(name: &'static str, run: fn(&mut Shell, &[Bytes]) -> Flow<i32>) -> Builtin {
    Builtin {
        name,
        special: true,
        run,
    }
}
const fn regular(name: &'static str, run: fn(&mut Shell, &[Bytes]) -> Flow<i32>) -> Builtin {
    Builtin {
        name,
        special: false,
        run,
    }
}

static BUILTINS: [Builtin; 40] = [
    special(".", dot),
    special(":", |_, _| Ok(0)),
    regular("[", |shell, args| match args.split_last() {
        Some((last, words)) if last == b"]" => test(shell, args, &words[1..]),
        _ => test_utility(shell, args),
    }),
    regular("alias", alias),
    regular("bg", jobs::bg),
    special("break", |shell, args| {
        leave_loop(shell, args, Unwind::Break)
    }),
    regular("cd", directory::cd),
    regular("command", command),
    special("continue", |shell, args| {
        leave_loop(shell, args, Unwind::Continue)
    }),
    regular("echo", echo),
    special("eval", eval),
    special("exec", exec_command),
    special("exit", exit),
    special("export", |shell, args| attribute(shell, args, false)),
    regular("false", |_, _| Ok(1)),
    regular("fc", fc::fc),
    regular("fg", jobs::fg),
    regular("getopts", getopts),
    regular("hash", hash),
    regular("jobs", jobs::jobs),
    regular("kill", jobs::kill),
    regular("local", local),
    regular("printf", posix_printf),
    regular("pwd", directory::pwd),
    regular("read", read),
    special("readonly", |shell, args| attribute(shell, args, true)),
    special("return", return_),
    special("set", options::set),
    special("shift", shift),
    special("source", dot),
    regular("test", |shell, args| test(shell, args, &args[1..])),
    special("times", times),
    special("trap", traps::trap),
    regular("true", |_, _| Ok(0)),
    regular("type", type_),
    regular("ulimit", ulimit),
    regular("umask", umask::run),
    regular("unalias", unalias),
    special("unset", unset),
    regular("wait", jobs::wait),
];

/// The built-ins that only bash has, or that are others there.
static BASH: [Builtin; 33] = [
    regular("[", bash::test),
    regular("bind", interactive::bind),
    regular("builtin", bash::builtin),
    regular("caller", bash::caller),
    regular("compgen", compspec::compgen),
    regular("complete", compspec::complete),
    regular("compopt", compspec::compopt),
    regular("declare", declare::declare),
    special("export", declare::export),
    regular("dirs", stack::dirs),
    regular("disown", jobs::disown),
    regular("enable", bash::enable),
    regular("fc", history::fc),
    regular("hash", bash::hash),
    regular("help", help::help),
    regular("history", history::history),
    regular("let", bash::let_),
    regular("local", declare::declare),
    regular("logout", history::logout),
    regular("mapfile", bash::mapfile),
    regular("popd", stack::popd),
    regular("printf", bash_printf),
    regular("pushd", stack::pushd),
    regular("readarray", bash::mapfile),
    special("readonly", declare::readonly),
    regular("shopt", toggles::shopt),
    regular("suspend", jobs::suspend),
    regular("test", bash::test),
    regular("type", bash::type_),
    regular("typeset", declare::declare),
    special("unset", declare::unset),
    special("exec", bash_exec),
    special("eval", bash_eval),
];

/// The names of the built-ins, with those that only bash has or without.
pub fn names(bash: bool) -> impl Iterator<Item = &'static str> {
    let own = BASH.iter().filter(move |_| bash);
    BUILTINS.iter().chain(own).map(|own| own.name)
}

/// The same in order, each once, with whether POSIX calls it special.
pub fn table() -> BTreeMap<&'static str, bool> {
    let all = BUILTINS.iter().chain(&BASH);
    all.map(|own| (own.name, own.special)).collect()
}

/// The built-ins by their names, first those that only bash has.
static BY_NAME: LazyLock<[HashMap<&[u8], &Builtin, BuildHasherDefault<NameHasher>>; 2]> =
    LazyLock::new(|| {
        [&BASH[..], &BUILTINS].map(|all| all.iter().map(|b| (b.name.as_bytes(), b)).collect())
    });

/// A built-in that every shell of this crate has.
pub fn find(name: &[u8]) -> Option<&'static Builtin> {
    BY_NAME[1].get(name).copied()
}

/// Whether a built-in with these arguments only writes, through `write_out`.
pub fn only_writes(words: &[Bytes]) -> bool {
    match &words[0][..] {
        b"echo" => true,
        b"printf" => words.get(1).is_some_and(|format| !format.starts_with(b"-")),
        _ => false,
    }
}

/// Whether these words are `command` and start a program.
pub fn command_starts(words: &[Bytes], shell: &Shell) -> bool {
    let mut words = words.iter();
    let mut name = words.next();
    let mut found = false;
    while name.is_some_and(|name| name == b"command") {
        found = true;
        name = words.next();
        while let Some(option) = name.filter(|word| word.len() > 1 && word[0] == b'-') {
            if option.iter().any(|b| b"vV".contains(b)) {
                return false;
            }
            name = words.next();
            if option == b"--" {
                break;
            }
        }
    }
    found && name.is_some_and(|name| known(name, shell).is_none())
}

/// A built-in of this shell.
pub fn known(name: &[u8], shell: &Shell) -> Option<&'static Builtin> {
    if !shell.disabled.is_empty() && shell.disabled.contains(name) {
        return None;
    }
    all_known(name, shell)
}

/// The same, also when `enable -n` took it away.
pub fn all_known(name: &[u8], shell: &Shell) -> Option<&'static Builtin> {
    let own = BY_NAME[0].get(name).filter(|_| shell.bash);
    own.copied().or_else(|| find(name))
}

/// The result of a special built-in after an error, whose message is written.
/// It ends a script, but not one of bash's.
pub fn failed(shell: &mut Shell, status: u8) -> Flow<i32> {
    if shell.lenient() {
        return Ok(status.into());
    }
    shell.status = status.into();
    Err(Unwind::Abort)
}

/// The result of a special built-in that tried each operand. One that was not
/// valid is an error of the utility, which ends a script.
fn all_valid(shell: &mut Shell, valid: bool) -> Flow<i32> {
    if valid {
        Ok(0)
    } else {
        failed(shell, 1)
    }
}

pub fn write_out(shell: &Shell, name: &[u8], text: &[u8]) -> Flow<i32> {
    if let Some(sink) = &mut *shell.sink.borrow_mut() {
        sink.extend_from_slice(text);
        return Ok(0);
    }
    if let Err(error) = write_all(1, text) {
        if shell.traps.ending() == Some(SIGPIPE) {
            // The signal ends the shell, which is silent then.
            return Ok(1);
        }
        let reason = bu_diag::write_error(&error);
        shell.error_about(name, &reason);
        return Ok(1);
    }
    Ok(0)
}

/// Write what a built-in has so far, so that an error comes after it.
pub fn write_first(shell: &Shell, name: &[u8], text: &mut Bytes) -> Flow {
    if shell.bash {
        write_out(shell, name, &std::mem::take(text))?;
    }
    Ok(())
}

pub fn usage(shell: &Shell, name: &str, synopsis: &str) -> i32 {
    shell.error_text(format!("{name}: usage: {name} {synopsis}\n").as_bytes());
    TROUBLE.into()
}

/// Read the option letters of a built-in, up to the first operand. Returns
/// the letters and the operands, or the status after an unknown one.
pub fn letters<'a>(
    shell: &Shell,
    args: &'a [Bytes],
    known: &[u8],
    synopsis: &str,
) -> Result<(Bytes, &'a [Bytes]), i32> {
    let mut found = Vec::new();
    let mut rest = &args[1..];
    while let Some(word) = rest.first() {
        if word == b"--" {
            rest = &rest[1..];
            break;
        }
        let Some(group) = word.strip_prefix(b"-").filter(|g| !g.is_empty()) else {
            break;
        };
        if let Some(bad) = group.iter().find(|b| !known.contains(b)) {
            let name = String::from_utf8_lossy(&args[0]);
            let reason = [&b": -"[..], &[*bad], b": invalid option"].concat();
            shell.error(&[name.as_bytes(), &reason].concat());
            return Err(usage(shell, &name, synopsis));
        }
        found.extend(group);
        rest = &rest[1..];
    }
    Ok((found, rest))
}

/// `test` and `[` of `psh`, for the words of the expression.
fn test(shell: &mut Shell, args: &[Bytes], words: &[Bytes]) -> Flow<i32> {
    let words: Vec<_> = words.iter().map(Vec::as_slice).collect();
    match test_expr::decide(&words, &mut |_, _| None) {
        Ok(value) => Ok((!value).into()),
        // The utility says what is wrong.
        Err(_) => test_utility(shell, args),
    }
}

fn test_utility(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let version = shell.program.version;
    let bracket = args[0] == b"[";
    utility(shell, args, |_, argv| {
        test_expr::builtin(bracket, version, argv)
    })
}

/// `printf` of `psh`, which has no options.
fn posix_printf(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let own = printf::Shell {
        charset: shell.charset(),
        numbers: shell.numbers(),
        double: true,
        bash: None,
    };
    if args.get(1).is_none_or(|format| format.starts_with(b"-")) {
        return utility(shell, args, |_, argv| printf::builtin(argv, &own));
    }
    let mut words = args[1..].iter().cloned().map(OsString::from_vec);
    let format = words.next().unwrap_or_default();
    let values: Vec<_> = words.collect();
    let mut text = Vec::new();
    let valid = printf::text(&mut text, &format, &values, &own);
    Ok(write_out(shell, b"printf", &text)?.max((!valid).into()))
}

/// Run a command of ours inside the shell.
fn utility(
    shell: &mut Shell,
    args: &[Bytes],
    run: impl FnOnce(&Shell, std::vec::IntoIter<OsString>) -> ExitCode,
) -> Flow<i32> {
    let argv: Vec<_> = args.iter().cloned().map(OsString::from_vec).collect();
    // The command chooses the default action of SIGPIPE for itself, which must
    // not end a shell that has another one.
    let mut pipe = SignalSet::default();
    if shell.traps.changed(SIGPIPE) {
        pipe.insert(Signal::PIPE);
    }
    let old = pipe.block();
    let code = run(shell, argv.into_iter());
    bu_sys::restore_sigpipe();
    shell.traps.reset(SIGPIPE);
    let _ = old.and_then(SignalSet::restore);
    let status = (0..=u8::MAX).find(|&n| code == ExitCode::from(n));
    Ok(status.unwrap_or(1).into())
}

/// The number in an operand, after white space and before blanks.
pub fn number(text: &[u8]) -> Option<i64> {
    let space = |c: char| c.is_ascii_whitespace() || c == '\x0b';
    let text = std::str::from_utf8(text).ok()?;
    let text = text.trim_start_matches(space).trim_end_matches([' ', '\t']);
    let digits = text.strip_prefix('+').unwrap_or(text);
    digits.parse().ok().filter(|_| !digits.starts_with('+'))
}

fn numeric(shell: &Shell, args: &[Bytes]) -> Option<i64> {
    let value = if shell.bash {
        number(&args[1])
    } else {
        number(args[1].trim_ascii_end())
    };
    if value.is_none() {
        let subject = [&args[0][..], b": ", &args[1]].concat();
        shell.error_about(&subject, "numeric argument required");
    }
    value
}

/// In bash, more than one operand of `exit` and the like ends the line.
fn at_most_one(shell: &mut Shell, args: &[Bytes]) -> Flow {
    if args.len() > 2 && shell.bash {
        shell.error_about(&args[0], "too many arguments");
        return Err(shell.discard());
    }
    Ok(())
}

/// Drop the `--` that a special built-in may have.
pub fn operands(args: &[Bytes]) -> Vec<Bytes> {
    let mut args = args.to_vec();
    if args.get(1).is_some_and(|a| a == b"--") {
        args.remove(1);
    }
    args
}

fn leave_loop(shell: &mut Shell, args: &[Bytes], unwind: fn(usize) -> Unwind) -> Flow<i32> {
    let args = operands(args);
    if shell.loops == 0 {
        if shell.lenient() {
            let reason = "only meaningful in a `for', `while', or `until' loop";
            shell.error_about(&args[0], reason);
        }
        return Ok(0);
    }
    at_most_one(shell, &args)?;
    let mut count = 1;
    if args.len() > 1 {
        match numeric(shell, &args) {
            None => {
                shell.status = 128;
                return Err(if shell.bash {
                    Unwind::Exit
                } else {
                    Unwind::Abort
                });
            }
            Some(n) if n < 1 => {
                let subject = [&args[0][..], b": ", &args[1]].concat();
                shell.error_about(&subject, "loop count out of range");
                shell.status = 1;
                return Err(Unwind::Break(shell.loops));
            }
            Some(n) => count = usize::try_from(n).unwrap_or(usize::MAX),
        }
    }
    shell.status = 0;
    Err(unwind(count.min(shell.loops)))
}

pub fn exit(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    if shell.interactive {
        shell.say_exit();
    }
    leave(shell, args)
}

/// End the shell, with the status that the arguments give.
pub fn leave(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let args = operands(args);
    let before = shell.status;
    if args.len() > 1 {
        let status = numeric(shell, &args);
        if status.is_some() {
            at_most_one(shell, &args)?;
        }
        shell.status = match status {
            Some(n) => (n & 0xff) as i32,
            None => TROUBLE.into(),
        };
    } else if let Some((status, _)) = shell.trapped {
        shell.status = status;
    }
    if !shell.may_leave() {
        return Ok(1);
    }
    let status = std::mem::replace(&mut shell.status, before);
    shell.log_out(Some(status));
    if shell.ends_in_place() {
        shell.run_exit_action();
    }
    // The action for EXIT sees the statuses of the pipeline before `exit`.
    shell.halted = true;
    Err(Unwind::Exit)
}

fn return_(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let args = operands(args);
    if shell.returns == 0 {
        if shell.bash && args.len() > 1 {
            numeric(shell, &args);
        }
        at_most_one(shell, &args)?;
        shell.error(b"return: can only `return' from a function or sourced script");
        return failed(shell, TROUBLE);
    }
    at_most_one(shell, &args)?;
    shell.before_return = shell.status;
    shell.returned = Some(shell.line);
    if args.len() > 1 {
        shell.status = match numeric(shell, &args) {
            Some(n) => (n & 0xff) as i32,
            None => TROUBLE.into(),
        };
    } else if let Some((status, returns)) = shell.trapped {
        // In a function that the action calls, this does not end the action.
        if shell.returns == returns {
            shell.status = status;
        }
    }
    Err(Unwind::Return)
}

fn shift(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let args = operands(args);
    at_most_one(shell, &args)?;
    let count = if args.len() > 1 {
        match numeric(shell, &args) {
            Some(n) => n,
            None => return Ok(1),
        }
    } else {
        1
    };
    match usize::try_from(count) {
        Ok(n) if n <= shell.parameters.len() => {
            shell.parameters.drain(..n);
            Ok(0)
        }
        Ok(_) if shell.lenient() && !shell.toggles.is(Toggle::ShiftVerbose) => Ok(1),
        _ => {
            let subject = [b"shift: ", count.to_string().as_bytes()].concat();
            shell.error_about(&subject, "shift count out of range");
            Ok(1)
        }
    }
}

fn eval(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let text = operands(args)[1..].join(&b' ');
    let line = shell.line.max(1);
    shell.run_inside(&mut Input::text(text, line), "eval")?;
    Ok(shell.status)
}

/// The same for bash, where an error of the syntax does not end a script.
fn bash_eval(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    if let Err(status) = letters(shell, args, b"", "[arg ...]") {
        return failed(shell, status as u8);
    }
    match eval(shell, args) {
        Err(Unwind::Abort) if shell.lenient() => Ok(shell.status),
        result => result,
    }
}

/// What `printf` made and did not write yet.
#[derive(Default)]
struct Made(RefCell<Bytes>);

impl io::Write for &Made {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// `printf` with `-v` and the conversions that only bash has.
fn bash_printf(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const SYNOPSIS: &str = "[-v var] format [arguments]";
    let mut words = &args[1..];
    let mut target = None;
    while let Some(group) = words.first().and_then(|word| word.strip_prefix(b"-")) {
        if group.is_empty() {
            break;
        }
        words = &words[1..];
        if group == b"-" {
            break;
        }
        let Some(name) = group.strip_prefix(b"v") else {
            shell.error(&[b"printf: -", &group[..1], b": invalid option"].concat());
            return Ok(usage(shell, "printf", SYNOPSIS));
        };
        let name = if !name.is_empty() {
            name
        } else if let Some((name, after)) = words.split_first() {
            words = after;
            name
        } else {
            shell.error(b"printf: -v: option requires an argument");
            return Ok(usage(shell, "printf", SYNOPSIS));
        };
        if !declare::check_reference(shell, "printf", name) {
            return Ok(TROUBLE.into());
        }
        target = Some(name);
    }
    if words.is_empty() {
        return Ok(usage(shell, "printf", SYNOPSIS));
    }
    let (made, written) = (Made::default(), Cell::new(0));
    let run = |shell: &Shell, words: Vec<OsString>| {
        let time = |seconds: i64, format: &str| {
            let seconds = match seconds {
                -1 => prompt::now(),
                -2 => shell.born,
                seconds => seconds,
            };
            shell.format_time(seconds, format.as_bytes())
        };
        let report = |message: &str| {
            // Whole lines come before the message, and the rest after it.
            let mut text = made.0.borrow_mut();
            let end = text.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
            if end > 0 && target.is_none() {
                let lines: Bytes = text.drain(..end).collect();
                let status = write_out(shell, b"printf", &lines);
                written.set(status.unwrap_or(1).max(written.get()));
            }
            shell.error_about(b"printf", message);
        };
        let own = printf::Shell {
            charset: shell.charset(),
            numbers: shell.numbers(),
            double: shell.option(Opt::Posix),
            bash: Some(printf::Bash {
                time: &time,
                report: &report,
            }),
        };
        printf::text(&mut &made, &words[0], &words[1..], &own)
    };
    let words = words.iter().cloned().map(OsString::from_vec).collect();
    let valid = run(shell, words);
    let status = i32::from(!valid).max(written.get());
    let text = made.0.into_inner();
    let Some(target) = target else {
        return Ok(write_out(shell, b"printf", &text)?.max(status));
    };
    // A variable has no NUL.
    let end = text.iter().position(|&b| b == 0).unwrap_or(text.len());
    let set = set_reference(shell, target, text[..end].to_vec())?;
    Ok(if set { status } else { 1 })
}

/// Set a variable, or in bash an element. False means that this wrote an
/// error.
pub fn set_reference(shell: &mut Shell, word: &[u8], value: Bytes) -> Flow<bool> {
    if !word.contains(&b'[') {
        return shell.try_assign(word, value);
    }
    let status = shell.status;
    let result = match shell.place_of(word) {
        Ok(Some(place)) => shell.put(&place, value, false),
        Ok(None) => return Ok(false),
        Err(unwind) => Err(unwind),
    };
    shell.went_on(result, status)
}

/// Find the first readable file in `PATH`. Unlike a command, it need not be
/// executable.
/// The script that `.` finds, and its name with the folder of `PATH`.
fn open_in_path(shell: &Shell, name: &[u8]) -> io::Result<(Script, Bytes)> {
    let own = |script| (script, name.to_vec());
    let path = shell.value(b"PATH").unwrap_or_default();
    let mut result: io::Result<(Script, Bytes)> = Err(io::ErrorKind::NotFound.into());
    if shell.lenient() && !shell.toggles.is(Toggle::SourcePath) {
        return Script::open(name).map(own);
    }
    for candidate in exec::candidates(name, &path) {
        if !Path::new(OsStr::from_bytes(&candidate)).is_file() {
            continue;
        }
        let script = Script::open(&candidate);
        if let Ok(script) = script {
            return Ok((script, candidate));
        }
        // Say why the first one was passed over, if there is no other.
        if matches!(&result, Err(error) if error.kind() == io::ErrorKind::NotFound) {
            result = script.map(own);
        }
    }
    if shell.lenient() {
        // bash also looks in the current directory.
        return Script::open(name).map(own).or(result);
    }
    result
}

/// `.`, and `source`, which POSIX leaves to the shell.
fn dot(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    if shell.bash {
        if let Err(status) = letters(shell, args, b"", "filename [arguments]") {
            return failed(shell, status as u8);
        }
    }
    let args = operands(args);
    let Some(name) = args.get(1) else {
        let command = String::from_utf8_lossy(&args[0]);
        shell.error(format!("{command}: filename argument required").as_bytes());
        usage(shell, &command, "filename [arguments]");
        return failed(shell, TROUBLE);
    };
    if name.contains(&b'/') && shell.refuses(&[&args[0][..], b": ", name].concat()) {
        return Ok(1);
    }
    if shell.bash && Path::new(OsStr::from_bytes(name)).is_dir() {
        shell.error_about(&[&args[0][..], b": ", name].concat(), "is a directory");
        return failed(shell, 1);
    }
    let script = if name.contains(&b'/') {
        Script::open(name).map(|script| (script, name.clone()))
    } else {
        open_in_path(shell, name)
    };
    let (script, found) = match script {
        Ok(script) => script,
        Err(error) => {
            if shell.bash && !shell.lenient() && !name.contains(&b'/') {
                // In posix mode the name does not fall back to a file here.
                shell.error_about(&[&args[0][..], b": ", name].concat(), "file not found");
            } else {
                shell.error_about(name, &file_error(&error));
            }
            return failed(shell, 1);
        }
    };
    let file = if shell.bash { found } else { name.clone() };
    let parameters =
        (args.len() > 2).then(|| std::mem::replace(&mut shell.parameters, args[2..].to_vec()));
    let replaced = shell.replaced;
    if parameters.is_some() {
        shell.replaced = false;
    }
    let source = std::mem::replace(&mut shell.source, file.clone());
    let line = shell.line;
    let before = std::mem::take(&mut shell.lines_before);
    if shell.bash {
        shell.calls.push(Call {
            name: b"source".to_vec(),
            file: file[..].into(),
            line,
        });
    }
    let given = if args.len() > 2 {
        &args[2..]
    } else {
        &args[1..2]
    };
    let counted = if shell.bash && args.len() == 2 {
        // For BASH_ARGV, a file without arguments has its own name as one.
        shell.arguments.push(given.to_vec());
        true
    } else {
        shell.count_arguments(given)
    };
    shell.returns += 1;
    shell.scripts.push(script);
    let mut input = Input::script();
    let aside = shell.set_aside_debug();
    let result = shell.run_inside(&mut input, "");
    shell.scripts.pop();
    shell.returns -= 1;
    if counted {
        shell.arguments.pop();
    }
    if shell.bash {
        shell.calls.pop();
    }
    shell.lines_before = before;
    shell.line = line;
    shell.source = source;
    let result = shell.run_return(result);
    shell.bring_back_pseudo(aside);
    if let Some(parameters) = parameters {
        // In bash, those that the file gave to `set` stay outside functions.
        if shell.bash && shell.replaced && shell.frames.is_empty() {
            shell.replaced = false;
        } else {
            shell.parameters = parameters;
            shell.replaced = replaced;
        }
    }
    if input.failed.is_some() {
        // Unlike the shell's own input, this is an error of the utility.
        return failed(shell, 1);
    }
    match result {
        Err(Unwind::Return) => {}
        Err(Unwind::Abort) if shell.lenient() => {}
        result => result?,
    }
    Ok(shell.status)
}

fn exec_command(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let args = operands(args);
    if args.len() == 1 {
        shell.keeps_redirects = true;
        return Ok(0);
    }
    let found = shell.look_up(&args[1]);
    if let Found::Nothing = found {
        let name = [b"exec: ", &args[1][..]].concat();
        shell.error_about(&name, "not found");
        shell.status = NOT_FOUND.into();
    } else {
        // A program that takes the shell's place also gets its group.
        let control = shell.control;
        shell.stop_control();
        shell.execute(&args[1..], found)?;
        if control {
            shell.start_control();
        }
    }
    Err(Unwind::Abort)
}

/// The same for bash, with a name and an environment for the program.
fn bash_exec(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const SYNOPSIS: &str = "[-cl] [-a name] [command [argument ...]] [redirection ...]";
    let (mut clean, mut login, mut name) = (false, false, None);
    let mut words = &args[1..];
    while let Some(mut group) = words.first().and_then(|word| word.strip_prefix(b"-")) {
        if group.is_empty() {
            break;
        }
        words = &words[1..];
        if group == b"-" {
            break;
        }
        while let Some((letter, rest)) = group.split_first() {
            group = rest;
            match letter {
                b'c' => clean = true,
                b'l' => login = true,
                b'a' if !rest.is_empty() => name = Some(std::mem::take(&mut group)),
                b'a' => {
                    let Some((value, after)) = words.split_first() else {
                        shell.error(b"exec: -a: option requires an argument");
                        let status = usage(shell, "exec", SYNOPSIS);
                        return failed(shell, status as u8);
                    };
                    (name, words) = (Some(&value[..]), after);
                }
                _ => {
                    shell.error(&[b"exec: -", &[*letter][..], b": invalid option"].concat());
                    let status = usage(shell, "exec", SYNOPSIS);
                    return failed(shell, status as u8);
                }
            }
        }
    }
    let Some(command) = words.first() else {
        shell.keeps_redirects = true;
        return Ok(0);
    };
    if shell.refuses(b"exec") {
        return Ok(1);
    }
    let mut found = shell.look_up(command);
    if let Found::Path(path) | Found::Denied(path) = &mut found {
        // The program sees where it is, whatever the working directory. PWD
        // can be a variable of the script's own, and the path that led here
        // can be that of another directory by now.
        let here = shell.place.as_ref().filter(|place| is_current(place));
        if let Some(from) = here.filter(|_| shell.bash && !path.starts_with(b"/")) {
            // What is left of `.//prog` is not an absolute path.
            let rest = path.strip_prefix(b"./").unwrap_or(path);
            let slash: &[u8] = if from.ends_with(b"/") { b"" } else { b"/" };
            *path = [from, slash, rest].concat();
        }
    }
    let tried = match &found {
        Found::Path(path) | Found::Denied(path) => path.clone(),
        Found::Nothing => command.clone(),
    };
    let tries = !matches!(found, Found::Nothing);
    if !tries {
        shell.error_about(&[b"exec: ", &command[..]].concat(), "not found");
        shell.status = NOT_FOUND.into();
    } else {
        let mut words = words.to_vec();
        if let Some(name) = name {
            words[0] = name.to_vec();
        }
        if login {
            words[0].insert(0, b'-');
        }
        let control = shell.control;
        shell.stop_control();
        let whole = shell.subshells == 0;
        let level = whole.then(|| shell.step_down()).flatten();
        let environment = if clean {
            Vec::new()
        } else {
            shell.environment()
        };
        if whole {
            shell.save_history();
        }
        shell.execute_with(&words, found, &environment)?;
        if let Some(level) = level {
            shell.variables.insert(b"SHLVL".to_vec(), level);
        }
        let file = Path::new(OsStr::from_bytes(&tried));
        let subject = [b"exec: ", &tried[..]].concat();
        if file.is_dir() {
            shell.error_about(&subject, "cannot execute: Is a directory");
        } else if shell.bash && file.exists() && !crate::exec::is_executable(&tried) {
            shell.error_about(&subject, "cannot execute: Permission denied");
        }
        if control {
            shell.start_control();
        }
    }
    // A subshell ends all the same.
    if shell.interactive || shell.toggles.is(Toggle::ExecFail) && shell.subshells == 0 {
        return Ok(shell.status);
    }
    if tries {
        shell.traps.drop_exit();
    }
    Err(Unwind::Exit)
}

/// `export` and `readonly`.
fn attribute(shell: &mut Shell, args: &[Bytes], readonly: bool) -> Flow<i32> {
    let (synopsis, known): (_, &[u8]) = if readonly {
        ("[name[=value] ...] or readonly -p", b"p")
    } else {
        ("[-n] [name[=value] ...] or export -p", b"np")
    };
    let (letters, names) = match letters(shell, args, known, synopsis) {
        Ok(found) => found,
        Err(_) => return failed(shell, TROUBLE),
    };
    if names.is_empty() {
        let mut list: Vec<_> = shell
            .variables
            .iter()
            .filter(|(_, v)| if readonly { v.readonly } else { v.export })
            .collect();
        list.sort_unstable_by_key(|(name, _)| *name);
        let mut text = Vec::new();
        for (name, variable) in list {
            text.extend([&args[0][..], b" ", name].concat());
            if let Some(value) = variable.text() {
                text.push(b'=');
                text.extend(quote::double(value));
            }
            text.push(b'\n');
        }
        return write_out(shell, &args[0], &text);
    }
    let mut valid = true;
    for word in names {
        let end = word.iter().position(|&b| b == b'=');
        let name = &word[..end.unwrap_or(word.len())];
        if !is_name(name) {
            let mut command = String::from_utf8_lossy(&args[0]).into_owned();
            command.push_str(": ");
            shell.error(&[command.as_bytes(), b"`", word, b"': not a valid identifier"].concat());
            valid = false;
            continue;
        }
        let settled = shell.settle_given(name)?;
        if let Some(end) = end {
            shell.assign(name, word[end + 1..].to_vec())?;
        }
        let variable = shell.variable(name);
        if readonly {
            variable.readonly = true;
        } else {
            variable.export = !letters.contains(&b'n');
        }
        if !settled {
            shell.keep_given(name, false);
        }
    }
    all_valid(shell, valid)
}

/// Keep variables, or with `-` the settings, to the function that runs. POSIX
/// leaves `local` to the shell, and scripts for sh use it.
fn local(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let names = match letters(shell, args, b"", "name[=value] ...") {
        Ok((_, names)) => names,
        Err(status) => return Ok(status),
    };
    if shell.frames.is_empty() {
        shell.error(b"local: can only be used in a function");
        return Ok(1);
    }
    let mut status = 0;
    for word in names {
        if word == b"-" {
            let options = shell.options;
            if let Some(frame) = shell.frames.last_mut() {
                frame.options.get_or_insert(options);
            }
            continue;
        }
        let end = word.iter().position(|&b| b == b'=');
        let name = &word[..end.unwrap_or(word.len())];
        if !is_name(name) {
            shell.error(&[b"local: `", &word[..], b"': not a valid identifier"].concat());
            status = 1;
            continue;
        }
        if !shell.make_local("local", name, false) {
            status = 1;
            continue;
        }
        if let Some(end) = end {
            shell.assign(name, word[end + 1..].to_vec())?;
        }
    }
    Ok(status)
}

fn unset(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let Ok((letters, names)) = letters(shell, args, b"fv", "[-f] [-v] [name ...]") else {
        return failed(shell, TROUBLE);
    };
    let mut valid = true;
    for name in names {
        if letters.contains(&b'f') {
            shell.functions.remove(name);
            continue;
        }
        if !shell.check_name("unset", name) {
            valid = false;
            continue;
        }
        match shell.variables.get(name) {
            Some(variable) if variable.readonly => {
                let subject = [b"unset: ", &name[..]].concat();
                shell.error_about(&subject, "cannot unset: readonly variable");
                valid = false;
            }
            Some(_) => {
                shell.remove_variable(name);
            }
            // Without an option a name can also be a function's.
            None if letters.is_empty() => drop(shell.functions.remove(name)),
            None => {}
        }
    }
    all_valid(shell, valid)
}

fn times(shell: &mut Shell, _: &[Bytes]) -> Flow<i32> {
    let seconds = match sys::times() {
        Ok(seconds) => seconds,
        Err(error) => {
            shell.error_about(b"times", &file_error(&error));
            return Ok(1);
        }
    };
    let clock = |s: f64| format!("{}m{:.3}s", (s / 60.0) as u64, s % 60.0);
    let numbers = shell.numbers();
    let [a, b, c, d] = seconds.map(|s| {
        let text = clock(s);
        let (minutes, seconds) = text.split_once('m').unwrap_or(("", &text));
        let seconds = numbers.localize(seconds.as_bytes(), false);
        [minutes.as_bytes(), b"m", &seconds].concat()
    });
    let lines = [&a[..], b" ", &b, b"\n", &c, b" ", &d, b"\n"].concat();
    write_out(shell, b"times", &lines)
}

fn echo(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let mut words = &args[1..];
    let (mut newline, mut escapes) = (true, false);
    escapes |= shell.toggles.is(Toggle::XpgEcho);
    let options = !escapes || !shell.option(Opt::Posix);
    while let Some(flags) = words.first().and_then(|w| w.strip_prefix(b"-")) {
        if flags.is_empty() || !options || !flags.iter().all(|b| b"neE".contains(b)) {
            break;
        }
        for flag in flags {
            match flag {
                b'n' => newline = false,
                flag => escapes = *flag == b'e',
            }
        }
        words = &words[1..];
    }
    let mut text = words.join(&b' ');
    if escapes {
        let source = std::mem::take(&mut text);
        // Writing to memory cannot fail. `\c` also drops the newline.
        newline &= if shell.bash {
            let (own, ended) = printf::expand_echo(&source, shell.charset());
            text = own;
            !ended
        } else {
            escape::expand(&mut text, &source, escape::Mode::Echo).unwrap_or(true)
        };
    }
    text.extend(newline.then_some(b'\n'));
    write_out(shell, b"echo", &text)
}

/// An alias as `alias` lists it. Only bash writes a command.
fn alias_line(shell: &Shell, name: &[u8], value: &[u8]) -> Bytes {
    let prefix: &[u8] = match (shell.lenient(), name.first()) {
        (true, Some(b'-')) => b"alias -- ",
        (true, _) => b"alias ",
        _ => b"",
    };
    [prefix, name, b"=", &quote::single(value), b"\n"].concat()
}

pub fn is_alias_name(name: &[u8]) -> bool {
    !name.iter().any(|b| b" \t\n/$`='\"\\&;()<>|".contains(b))
}

fn alias(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (letters, names) = match letters(shell, args, b"p", "[-p] [name[=value] ... ]") {
        Ok(found) => found,
        Err(status) => return Ok(status),
    };
    let mut text = Vec::new();
    if names.is_empty() || !letters.is_empty() {
        for (name, value) in &shell.aliases {
            let line = alias_line(shell, name, value);
            let bare = !letters.is_empty() && !line.starts_with(b"alias ");
            text.extend(bare.then_some(b"alias ").into_iter().flatten());
            text.extend(line);
        }
    }
    let mut status = 0;
    for word in names {
        let end = word.iter().skip(1).position(|&b| b == b'=');
        if let Some(end) = end {
            let (name, value) = (&word[..=end], &word[end + 2..]);
            if !is_alias_name(name) {
                let subject = [b"alias: `", name, b"'"].concat();
                shell.error_about(&subject, "invalid alias name");
                status = 1;
            } else {
                shell.aliases.insert(name.to_vec(), value.to_vec());
            }
        } else if let Some(value) = shell.aliases.get(word) {
            text.extend(alias_line(shell, word, value));
        } else {
            write_first(shell, b"alias", &mut text)?;
            shell.error_about(&[b"alias: ", &word[..]].concat(), "not found");
            status = 1;
        }
    }
    Ok(write_out(shell, b"alias", &text)?.max(status))
}

fn unalias(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const SYNOPSIS: &str = "[-a] name [name ...]";
    let (letters, names) = match letters(shell, args, b"a", SYNOPSIS) {
        Ok(found) => found,
        Err(status) => return Ok(status),
    };
    if !letters.is_empty() {
        shell.aliases.clear();
        return Ok(0);
    }
    if names.is_empty() {
        return Ok(usage(shell, "unalias", SYNOPSIS));
    }
    let mut status = 0;
    for name in names {
        if shell.aliases.remove(name).is_none() {
            shell.error_about(&[b"unalias: ", &name[..]].concat(), "not found");
            status = 1;
        }
    }
    Ok(status)
}

/// The utilities POSIX keeps in one place, for `command -p`.
pub const STANDARD_PATH: &[u8] = b"/usr/bin:/bin";

fn standard_path(shell: &Shell) -> &'static [u8] {
    // As getconf(1) gives it on Debian.
    if shell.bash {
        b"/bin:/usr/bin"
    } else {
        STANDARD_PATH
    }
}

fn command(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (letters, words) = match letters(shell, args, b"pvV", "[-pVv] command [arg ...]") {
        Ok(found) => found,
        Err(status) => return Ok(status),
    };
    let standard = letters.contains(&b'p');
    if standard && shell.refuses(b"command: -p") {
        return Ok(1);
    }
    if let Some(&verbose) = letters.iter().rfind(|b| b"vV".contains(b)) {
        let mut status = i32::from(!words.is_empty());
        for word in words {
            if describe(shell, word, b"command", verbose == b'V', standard)? {
                status = 0;
            }
        }
        return Ok(status);
    }
    let Some(name) = words.first() else {
        return Ok(0);
    };
    if standard && known(name, shell).is_none() {
        let found = shell.search_path(name, standard_path(shell));
        shell.external(words, 0, &[], found, false)?;
        return Ok(shell.status);
    }
    let is_special = known(name, shell).is_some_and(|b| b.special);
    match shell.run_words(words.to_vec(), &[], &[], Lookup::NoFunctions, false) {
        // An error in a special built-in no longer ends the shell.
        Err(Unwind::Abort) if is_special => Ok(shell.status),
        result => result.map(|()| shell.status),
    }
}

fn type_(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let names = operands(args);
    let mut status = 0;
    for name in &names[1..] {
        if !describe(shell, name, b"type", true, false)? {
            status = 1;
        }
    }
    Ok(status)
}

/// Say what a command name means, and report whether it means anything.
fn describe(
    shell: &mut Shell,
    name: &[u8],
    command: &[u8],
    verbose: bool,
    standard: bool,
) -> Flow<bool> {
    let says = |text: &str| [name, b" is ", text.as_bytes(), b"\n"].concat();
    let plain = [name, b"\n"].concat();
    let builtin = known(name, shell);
    let special = builtin.is_some_and(|b| b.special) && !shell.lenient();
    let text = if let Some(value) = shell.alias(name) {
        if verbose {
            [name, b" is aliased to `", &value, b"'\n"].concat()
        } else {
            [b"alias ", name, b"=", &quote::single(&value), b"\n"].concat()
        }
    } else if is_keyword(name, shell.bash) {
        if verbose {
            says("a shell keyword")
        } else {
            plain
        }
    } else if special {
        if verbose {
            says("a special shell builtin")
        } else {
            plain
        }
    } else if shell.functions.contains_key(name) {
        if verbose && shell.bash {
            [says("a function"), shell.function_text(name)].concat()
        } else if verbose {
            says("a function")
        } else {
            plain
        }
    } else if builtin.is_some() {
        if verbose {
            says("a shell builtin")
        } else {
            plain
        }
    } else {
        let remembers = !standard && shell.option(Opt::HashAll);
        let hashed = shell.remembered(name).filter(|_| remembers);
        let path = if standard {
            standard_path(shell).to_vec()
        } else {
            shell.value(b"PATH").unwrap_or_default()
        };
        let path_variable = path;
        let mut found = shell.search_path(name, &path_variable);
        // Here a file that cannot run counts when no other is there.
        let counts = shell.bash && !shell.option(Opt::Posix) && !path_variable.is_empty();
        let denied = matches!(found, Found::Denied(_)) && counts;
        if let (Found::Denied(path), true) = (&found, denied) {
            found = Found::Path(path.clone());
        }
        match (hashed, found) {
            (Some(path), _) if verbose => [name, b" is hashed (", &path[..], b")\n"].concat(),
            (Some(path), _) if shell.bash => [&path[..], b"\n"].concat(),
            (_, Found::Path(mut path)) if denied || exec::is_executable(&path) => {
                // Both reference shells preserve explicit paths for type.
                // XCU command -v and -V require absolute paths, which bash
                // gives in POSIX mode only, and for -V without a slash always.
                let given = name.contains(&b'/');
                let whole = verbose && command == b"command" && !given;
                let empty = shell.bash && path_variable.is_empty();
                let explicit =
                    command == b"type" && given || shell.lenient() && !whole && (given || !empty);
                if !explicit && !path.starts_with(b"/") {
                    let pwd = match directory::logical(shell) {
                        Ok(pwd) => pwd,
                        Err(error) => {
                            shell.error_about(command, &file_error(&error));
                            return Ok(false);
                        }
                    };
                    let relative = path.strip_prefix(b"./").unwrap_or(&path);
                    let slash: &[u8] = if pwd.ends_with(b"/") { b"" } else { b"/" };
                    path = [&pwd[..], slash, relative].concat();
                }
                if verbose {
                    [name, b" is ", &path[..], b"\n"].concat()
                } else {
                    [&path[..], b"\n"].concat()
                }
            }
            _ => {
                if verbose {
                    shell.error_about(&[command, b": ", name].concat(), "not found");
                }
                return Ok(false);
            }
        }
    };
    Ok(write_out(shell, command, &text)? == 0)
}

fn hash(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (letters, names) = match letters(shell, args, b"r", "[-r] [name ...]") {
        Ok(found) => found,
        Err(status) => return Ok(status),
    };
    if !shell.option(Opt::HashAll) {
        shell.error(b"hash: hashing disabled");
        return Ok(1);
    }
    if !letters.is_empty() {
        shell.hashed.clear();
    } else if names.is_empty() && !shell.hashed.is_empty() {
        let mut text = b"hits\tcommand\n".to_vec();
        for (path, uses) in shell.hashed.values() {
            text.extend(format!("{uses:4}\t").as_bytes());
            text.extend(path);
            text.push(b'\n');
        }
        return write_out(shell, b"hash", &text);
    }
    let mut status = 0;
    for name in names {
        if find(name).is_some() || shell.functions.contains_key(name) || name.contains(&b'/') {
            continue;
        }
        shell.hashed.remove(name);
        if !matches!(shell.look_up(name), Found::Path(_)) {
            shell.error_about(&[b"hash: ", &name[..]].concat(), "not found");
            status = 1;
        } else if let Some((_, uses)) = shell.hashed.get_mut(name) {
            *uses = 0;
        }
    }
    Ok(status)
}

fn getopts(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    if shell.bash {
        if let Err(status) = letters(shell, args, b"", "optstring name [arg ...]") {
            return Ok(status);
        }
    }
    let args = operands(args);
    if args.len() < 3 {
        return Ok(usage(shell, "getopts", "optstring name [arg ...]"));
    }
    let (options, name) = (&args[1], &args[2]);
    let words = if args.len() > 3 {
        args[3..].to_vec()
    } else {
        shell.parameters.clone()
    };
    let current = shell.value(b"OPTIND").unwrap_or_default();
    // A script that sets OPTIND starts over there.
    let mut offset = if current == shell.getopts.0 {
        shell.getopts.1
    } else {
        0
    };
    let mut index = number(&current).map_or(1, |n| usize::try_from(n).unwrap_or(1).max(1));
    let silent = options.starts_with(b":");
    // POSIX has no OPTERR.
    let quiet = shell.bash && shell.value(b"OPTERR").is_some_and(|value| value == b"0");
    let word = words.get(index - 1);
    // The arguments can change between calls.
    if word.is_none_or(|w| offset >= w.len()) {
        offset = 0;
    }
    let mut found = b"?".to_vec();
    let mut argument = None;
    let mut status = 0;
    let group = word.filter(|w| offset > 0 || w.len() > 1 && w[0] == b'-');
    match group {
        Some(word) if offset > 0 || word != b"--" => {
            offset = offset.max(1);
            let width = shell.charset().first(&word[offset..]).max(1);
            let letter = word[offset..offset + width].to_vec();
            offset += width;
            let place = options
                .windows(letter.len())
                .position(|w| w == letter)
                .filter(|_| letter != b":");
            let takes = place.is_some_and(|i| options.get(i + letter.len()) == Some(&b':'));
            let rest = word[offset..].to_vec();
            if rest.is_empty() || takes {
                index += 1;
                offset = 0;
            }
            let complain = |reason: &str| {
                if quiet {
                    return;
                }
                let text = [&shell.name[..], b": ", reason.as_bytes(), b" -- ", &letter].concat();
                shell.error_text(&[&text[..], b"\n"].concat());
            };
            if place.is_none() {
                if silent {
                    argument = Some(letter);
                } else {
                    complain("illegal option");
                }
            } else if !takes {
                found = letter;
            } else if !rest.is_empty() {
                argument = Some(rest);
                found = letter;
            } else if let Some(next) = words.get(index - 1) {
                argument = Some(next.clone());
                index += 1;
                found = letter;
            } else if silent {
                argument = Some(letter);
                found = b":".to_vec();
            } else {
                complain("option requires an argument");
            }
        }
        group => {
            // `--` ends the options and is not an operand.
            index += usize::from(group.is_some());
            index = index.min(words.len() + 1);
            offset = 0;
            status = 1;
        }
    }
    let index: Bytes = index.to_string().into();
    let failed = if shell.bash && status > 0 {
        FAILURE
    } else {
        TROUBLE
    };
    let mut set = shell.try_assign(b"OPTIND", index.clone())?;
    shell.getopts = (index, offset);
    match argument {
        Some(argument) => set &= shell.try_assign(b"OPTARG", argument)?,
        None => {
            if shell
                .variables
                .get(&b"OPTARG"[..])
                .is_some_and(|v| !v.readonly)
            {
                shell.variables.remove(&b"OPTARG"[..]);
            }
        }
    }
    // A name that cannot be set is an error, and the option is still used up.
    if !shell.check_name("getopts", name) {
        return Ok(if shell.bash { FAILURE } else { TROUBLE }.into());
    }
    set &= shell.try_assign(name, found)?;
    Ok(if set { status } else { failed.into() })
}

/// What `read` was asked for.
struct Reading {
    raw: bool,
    /// Whether a backslash keeps a delimiter that is no newline.
    keeps: bool,
    delimiter: u8,
    /// Read on after a delimiter, as `-N` asks.
    exact: bool,
    /// The most characters to read.
    count: Option<usize>,
    /// When to give up.
    deadline: Option<Instant>,
}

/// What was read so far.
#[derive(Default)]
struct Got {
    line: Bytes,
    /// Which of its bytes a backslash protects.
    escaped: Vec<bool>,
    /// Whether a backslash waits for its byte.
    backslash: bool,
}

impl Reading {
    /// How many more characters there is room for. One that has only begun
    /// still needs a byte.
    fn missing(&self, charset: Charset, line: &[u8]) -> usize {
        let Some(count) = self.count else {
            return usize::MAX;
        };
        let last = line.utf8_chunks().last().map_or(&[][..], |c| c.invalid());
        let begun = std::str::from_utf8(last).is_err_and(|e| e.error_len().is_none());
        let begun = if begun && charset == Charset::Utf8 {
            last.len()
        } else {
            0
        };
        count.saturating_sub(charset.units(&line[..line.len() - begun]).count())
    }

    /// Add input to a line, and say whether the line goes on after it.
    fn take(
        &self,
        text: Bytes,
        end: End,
        line: &mut Bytes,
        escaped: &mut Vec<bool>,
        backslash: &mut bool,
    ) -> bool {
        // A variable cannot hold a NUL, and it does not count.
        for b in text.into_iter().filter(|&b| b != 0) {
            if std::mem::take(backslash) {
                // A newline after a backslash is not part of the line.
                if b != b'\n' {
                    line.push(b);
                    escaped.push(true);
                }
            } else if !self.raw && b == b'\\' {
                *backslash = true;
            } else {
                line.push(b);
                escaped.push(false);
            }
        }
        if end != End::Delimiter || self.exact {
            return end == End::Delimiter;
        }
        // A delimiter of its own is text there, unlike a newline.
        let goes_on = std::mem::take(backslash);
        if goes_on && self.keeps && self.delimiter != b'\n' {
            line.extend(Some(self.delimiter).filter(|&b| b != 0));
            escaped.resize(line.len(), true);
        }
        goes_on
    }

    /// The part of an edited line that was asked for. A paste can put a
    /// delimiter in the line, and more characters than there is room for,
    /// where a backslash is none of them.
    fn cut(&self, mut text: Bytes, charset: Charset, most: usize) -> Bytes {
        let (mut len, mut count, mut backslash) = (0, 0, false);
        for unit in charset.units(&text) {
            let own = &text[len..len + unit.width()];
            if count == most || !self.exact && !backslash && own == [self.delimiter] {
                break;
            }
            let hides = !self.raw && !backslash && own == b"\\";
            count += usize::from(!hides && !(backslash && own == b"\n"));
            backslash = hides;
            len += own.len();
        }
        text.truncate(len);
        text
    }

    /// The same as `line`, from the editor of lines.
    fn edited(
        &self,
        shell: &mut Shell,
        prompt: &[u8],
        start: &[u8],
        hidden: bool,
    ) -> io::Result<(Bytes, Vec<bool>, End)> {
        let (mut line, mut escaped) = (Vec::new(), Vec::new());
        let mut backslash = false;
        let charset = shell.charset();
        // Each line starts with the prompt and the text again.
        let asked = Asked {
            prompt: prompt.to_vec(),
            start: start.to_vec(),
            command: false,
            hidden,
            deadline: self.deadline,
            most: self.count,
            delimiter: (!self.exact).then_some(self.delimiter),
        };
        loop {
            let (text, end) = match shell.type_line(&asked)? {
                Typed::Line(text) if self.exact => (text, End::Full),
                Typed::Line(text) => (text, End::Delimiter),
                Typed::End => (Vec::new(), End::File),
                // What was typed until then is gone, as in the original.
                Typed::Time => return Ok((Vec::new(), Vec::new(), End::Time)),
                Typed::Signal => return Err(io::ErrorKind::Interrupted.into()),
            };
            let most = self.missing(charset, &line);
            // The line can end because it has enough characters, which a
            // backslash at its end does not change.
            let full = charset.units(&text).count() >= most;
            let end = if full { End::Full } else { end };
            let text = self.cut(text, charset, most);
            if !self.take(text, end, &mut line, &mut escaped, &mut backslash) {
                return Ok((line, escaped, end));
            }
        }
    }

    /// Read on after what `got` has, and say why it ends.
    fn line(&self, shell: &Shell, got: &mut Got) -> io::Result<End> {
        let charset = shell.charset();
        let stops = || shell.traps.interrupting().is_some();
        // One limit for all of it, since the end of each takes some time.
        let limit = time_limit(self.deadline)?;
        let Got {
            line,
            escaped,
            backslash,
        } = got;
        loop {
            let most = self.missing(charset, line);
            if most == 0 {
                return Ok(End::Full);
            }
            let (mut text, end) =
                read_part(self.delimiter, most, self.deadline, limit.as_ref(), stops)?;
            if end == End::Delimiter && !self.exact {
                text.pop();
            }
            // A count goes on after any newline, and only a backslash before one
            // asks for more.
            let newline = self.exact && text.ends_with(b"\n");
            let continued = self.take(text, end, line, escaped, backslash);
            let asks = continued && !(newline && line.ends_with(b"\n"));
            if end != End::Full && !continued {
                return Ok(end);
            }
            if asks && shell.interactive && bu_sys::isatty_fd(0) {
                let prompt = shell.value(b"PS2").unwrap_or_default();
                shell.error_text(&prompt);
            }
        }
    }
}

/// A time in seconds, with or without a fraction.
pub fn seconds(text: &[u8]) -> Option<Duration> {
    let text = std::str::from_utf8(text).ok()?;
    let digits = text.strip_prefix('+').unwrap_or(text);
    let known = digits.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    let time = digits.parse().ok().filter(|_| known)?;
    Duration::try_from_secs_f64(time).ok()
}

/// Whether standard input is a terminal, which only a character device can be.
/// One that does not report its modes could show what is typed, whatever the
/// error is, so that is an error here too, except for `/dev/null`.
fn terminal_input() -> io::Result<bool> {
    let input = io::stdin();
    let file = File::from(input.as_fd().try_clone_to_owned()?);
    let own = file.metadata()?;
    if !own.file_type().is_char_device() {
        return Ok(false);
    }
    let modes = terminal_attributes(input.as_fd()).map(|_| true);
    modes.or_else(|error| {
        let null = std::fs::metadata("/dev/null").is_ok_and(|null| null.rdev() == own.rdev());
        if null {
            Ok(false)
        } else {
            Err(error)
        }
    })
}

pub fn read(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let synopsis = if shell.bash {
        "[-ers] [-a array] [-d delim] [-i text] [-n nchars] [-N nchars] [-p prompt] \
         [-t timeout] [-u fd] [name ...]"
    } else {
        "[-rs] [-d delim] [-n count] [-p prompt] [-t seconds] [-u fd] [name ...]"
    };
    let (mut array, mut edits, mut first) = (None, false, None);
    let mut reading = Reading {
        raw: false,
        keeps: shell.bash,
        exact: false,
        delimiter: b'\n',
        count: None,
        deadline: None,
    };
    let (mut silent, mut prompt, mut time, mut from) = (false, None, None, None);
    let mut names = &args[1..];
    while let Some(group) = names.first().and_then(|w| w.strip_prefix(b"-")) {
        if group.is_empty() {
            break;
        }
        names = &names[1..];
        if group == b"-" {
            break;
        }
        let mut group = group;
        while let Some((&letter, rest)) = group.split_first() {
            group = rest;
            match letter {
                b'r' => reading.raw = true,
                b's' => silent = true,
                b'e' if shell.bash => edits = true,
                b'a' | b'i' | b'N' if !shell.bash => {
                    let reason = [b"read: -", &[letter][..], b": invalid option"].concat();
                    shell.error(&reason);
                    return Ok(usage(shell, "read", synopsis));
                }
                b'a' | b'd' | b'i' | b'n' | b'N' | b'p' | b't' | b'u' => {
                    let value = if !rest.is_empty() {
                        std::mem::take(&mut group)
                    } else if let Some((value, after)) = names.split_first() {
                        names = after;
                        &value[..]
                    } else {
                        let reason = b": option requires an argument";
                        shell.error(&[b"read: -", &[letter][..], reason].concat());
                        return Ok(usage(shell, "read", synopsis));
                    };
                    let number = std::str::from_utf8(value).ok();
                    let valid = match letter {
                        b'd' => {
                            reading.delimiter = value.first().copied().unwrap_or(0);
                            true
                        }
                        b'a' => {
                            array = Some(value);
                            true
                        }
                        // Text to start editing with.
                        b'i' => {
                            first = Some(value);
                            true
                        }
                        b'n' | b'N' => {
                            reading.exact = letter == b'N';
                            let count = crate::builtins::number(value);
                            reading.count = count.and_then(|n| n.try_into().ok());
                            reading.count.is_some()
                        }
                        b'p' => {
                            prompt = Some(value);
                            true
                        }
                        b't' => {
                            time = seconds(value);
                            time.is_some()
                        }
                        _ => {
                            from = number.filter(|n| n.parse::<i32>().is_ok_and(|n| n >= 0));
                            from.is_some()
                        }
                    };
                    if !valid {
                        let reason = match letter {
                            b'n' | b'N' => "invalid number",
                            b't' => "invalid timeout specification",
                            _ => "invalid file descriptor specification",
                        };
                        shell.error_about(&[b"read: ", value].concat(), reason);
                        return Ok(1);
                    }
                }
                _ => {
                    let reason = [b"read: -", &[letter][..], b": invalid option"].concat();
                    shell.error(&reason);
                    return Ok(usage(shell, "read", synopsis));
                }
            }
        }
    }
    let default = [b"REPLY".to_vec()];
    let reply = names.is_empty() && array.is_none();
    let names = if reply { &default } else { names };
    for name in names.iter().filter(|_| array.is_none()) {
        if !declare::check_reference(shell, "read", name) {
            return Ok(1);
        }
    }
    if let Some(array) = array {
        if !shell.check_name("read", array) {
            return Ok(1);
        }
        if shell.is_map(array) {
            shell.error_about(&[b"read: ", array].concat(), "not an indexed array");
            return Ok(1);
        }
    }
    // The end of the command puts the descriptor back.
    if let Some(from) = from {
        let number = from.parse().ok().filter(|_| shell.bash);
        let taken = match number {
            Some(number) => shell.take_number("read", number),
            None => shell.duplicate(0, from.as_bytes()),
        };
        if !taken {
            return Ok(1);
        }
    }
    if time.is_none() && shell.bash {
        let own = shell.value(b"TMOUT").and_then(|own| seconds(&own));
        time = own.filter(|own| !own.is_zero());
    }
    if time == Some(Duration::ZERO) {
        // Only say whether there is something to read.
        let ready = poll_input(Some(io::stdin().as_fd()), Duration::ZERO);
        return Ok((!ready.unwrap_or(false)).into());
    }
    let refuse = |shell: &Shell, error: &io::Error| {
        shell.error_about(b"read: cannot set the terminal's modes", &file_error(error));
        Ok(1)
    };
    let terminal = match terminal_input() {
        Ok(terminal) => terminal,
        // Reading says it when there is no input at all.
        Err(error) if silent && error.raw_os_error() != Some(EBADF) => {
            return refuse(shell, &error)
        }
        Err(_) => false,
    };
    // A time that the clock cannot hold is as good as no limit.
    reading.deadline = time.and_then(|time| Instant::now().checked_add(time));
    let mut off = 0;
    if reading.count.is_some() || shell.bash && reading.delimiter != b'\n' {
        off |= lflag::ICANON;
    }
    if silent {
        off |= lflag::ECHO;
        if shell.bash {
            off |= lflag::ECHOK;
        }
    }
    let result = if edits && terminal {
        let prompt = prompt.unwrap_or_default();
        let result = reading.edited(shell, prompt, first.unwrap_or_default(), silent);
        if let Some(unwind) = shell.unwind.take() {
            return Err(unwind);
        }
        result
    } else {
        let mut prompt = prompt.filter(|_| terminal);
        let mut got = Got::default();
        let mut line = |shell: &Shell| {
            // It comes after the terminal's modes, so that an answer to it that
            // is not to be seen never is.
            if let Some(prompt) = prompt.take() {
                shell.error_text(prompt);
            }
            reading.line(shell, &mut got)
        };
        loop {
            let end = if terminal && off != 0 {
                match shell.with_modes(off, &mut line) {
                    Ok(end) => end,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => Err(error),
                    Err(error) => return refuse(shell, &error),
                }
            } else {
                line(shell)
            };
            break match end {
                Ok(End::Signal) if shell.reads_on()? => continue,
                Ok(End::Signal) => Err(io::ErrorKind::Interrupted.into()),
                Ok(end) => Ok((got.line, got.escaped, end)),
                Err(error) => Err(error),
            };
        }
    };
    let (line, escaped, end) = match result {
        Ok(found) => found,
        Err(error) if error.kind() == io::ErrorKind::Interrupted => {
            return Ok(128 + shell.traps.interrupting().unwrap_or(0));
        }
        Err(error) => {
            let subject = [b"read: read error: ", from.unwrap_or("0").as_bytes()].concat();
            shell.error_about(&subject, &file_error(&error));
            return Ok(1);
        }
    };
    let failed = if shell.lenient() { 1 } else { TROUBLE.into() };
    let mut fields = if reply || reading.exact && array.is_none() {
        vec![line]
    } else {
        let count = array.map_or(names.len(), |_| usize::MAX);
        shell.split_line(&line, &escaped, count)
    };
    if let Some(array) = array {
        let item = |value| Item {
            subscript: None,
            append: false,
            value,
        };
        let array = shell.follow(array).0;
        let items = fields.into_iter().map(item).collect();
        let kept = shell.status;
        let result = shell.put_array(&array, items, false);
        if !shell.went_on(result, kept)? {
            return Ok(failed);
        }
    } else {
        fields.resize(names.len(), Vec::new());
        for (name, value) in names.iter().zip(fields) {
            if !set_reference(shell, name, value)? {
                return Ok(failed);
            }
        }
    }
    Ok(match end {
        End::Delimiter | End::Full => 0,
        End::File => 1,
        End::Time => 128 + SIGALRM,
        End::Signal => 128,
    })
}

struct Resource {
    letter: u8,
    /// None for the size of a pipe, which is what a write to one cannot be split in.
    limit: Option<Limit>,
    name: &'static str,
    unit: &'static str,
    size: u64,
}

const fn resource(
    letter: u8,
    limit: Option<Limit>,
    name: &'static str,
    unit: &'static str,
    size: u64,
) -> Resource {
    Resource {
        letter,
        limit,
        name,
        unit,
        size,
    }
}

const PIPE_BUF: u64 = if cfg!(any(target_os = "macos", target_os = "freebsd")) {
    512
} else {
    4096
};

const RESOURCES: &[Resource] = &[
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    resource(
        b'R',
        Some(Limit::RealtimeTime),
        "real-time non-blocking time",
        "microseconds, ",
        1,
    ),
    resource(b'c', Some(Limit::Core), "core file size", "blocks, ", 512),
    resource(b'd', Some(Limit::Data), "data seg size", "kbytes, ", 1024),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    resource(b'e', Some(Limit::Nice), "scheduling priority", "", 1),
    resource(b'f', Some(Limit::FileSize), "file size", "blocks, ", 512),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    resource(b'i', Some(Limit::Signals), "pending signals", "", 1),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    resource(
        b'l',
        Some(Limit::LockedMemory),
        "max locked memory",
        "kbytes, ",
        1024,
    ),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    resource(
        b'm',
        Some(Limit::Resident),
        "max memory size",
        "kbytes, ",
        1024,
    ),
    resource(b'n', Some(Limit::Files), "open files", "", 1),
    resource(b'p', None, "pipe size", "512 bytes, ", 512),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    resource(
        b'q',
        Some(Limit::Queues),
        "POSIX message queues",
        "bytes, ",
        1,
    ),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    resource(b'r', Some(Limit::Realtime), "real-time priority", "", 1),
    resource(b's', Some(Limit::Stack), "stack size", "kbytes, ", 1024),
    resource(b't', Some(Limit::Cpu), "cpu time", "seconds, ", 1),
    resource(b'u', Some(Limit::Processes), "max user processes", "", 1),
    resource(
        b'v',
        Some(Limit::AddressSpace),
        "virtual memory",
        "kbytes, ",
        1024,
    ),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    resource(b'x', Some(Limit::Locks), "file locks", "", 1),
];

/// The unit of a limit. That of a file's size is larger in bash.
fn unit(shell: &Shell, resource: &Resource) -> u64 {
    if resource.unit == "blocks, " && shell.lenient() {
        1024
    } else {
        resource.size
    }
}

fn ulimit(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (mut hard, mut soft, mut all) = (false, false, false);
    // Each resource with its new limit, which can be in the same word or the next one.
    let mut chosen: Vec<(&Resource, Option<&[u8]>)> = Vec::new();
    let mut words = args[1..].iter().map(|word| &word[..]).peekable();
    while let Some(word) = words.next_if(|word| word.len() > 1 && word[0] == b'-') {
        if word == b"--" {
            break;
        }
        let mut letters = &word[1..];
        while let Some((&letter, rest)) = letters.split_first() {
            letters = rest;
            match letter {
                b'H' => hard = true,
                b'S' => soft = true,
                b'a' => all = true,
                _ => {
                    let Some(resource) = RESOURCES.iter().find(|r| r.letter == letter) else {
                        shell.error(&[b"ulimit: -", &[letter][..], b": invalid option"].concat());
                        let synopsis = "[-SHabcdefiklmnpqrstuvxPRT] [limit]";
                        return Ok(usage(shell, "ulimit", synopsis));
                    };
                    let value = if letters.is_empty() {
                        words.next_if(|word| !word.starts_with(b"-"))
                    } else {
                        Some(std::mem::take(&mut letters))
                    };
                    chosen.push((resource, value));
                }
            }
        }
    }
    if all {
        chosen = RESOURCES.iter().map(|resource| (resource, None)).collect();
    } else {
        if chosen.is_empty() {
            chosen.extend(
                RESOURCES
                    .iter()
                    .filter(|r| r.letter == b'f')
                    .map(|r| (r, None)),
            );
        }
        if let Some((_, value @ None)) = chosen.last_mut() {
            *value = words.next();
        }
    }
    let fail = |shell: &Shell, subject: &[u8], reason: &str| {
        shell.error_about(&[b"ulimit: ", subject].concat(), reason);
        Ok(1)
    };
    let mut text = String::new();
    let labelled = chosen.len() > 1;
    for (resource, setting) in chosen {
        let own = |limit| shell.limit(limit);
        let current = match resource.limit.map_or(Ok([Some(PIPE_BUF); 2]), own) {
            Ok(current) => current,
            // A kernel can lack one of them.
            Err(_) if all => continue,
            Err(error) => return fail(shell, resource.name.as_bytes(), &file_error(&error)),
        };
        let Some(setting) = setting else {
            let value = current[usize::from(hard && !soft)];
            if labelled {
                let unit = format!("({}-{})", resource.unit, char::from(resource.letter));
                text.push_str(&format!("{:20}{unit:>20} ", resource.name));
            }
            match value {
                Some(value) => text.push_str(&(value / unit(shell, resource)).to_string()),
                None => text.push_str("unlimited"),
            }
            text.push('\n');
            continue;
        };
        let refused = |shell: &Shell, error: &io::Error| {
            let reason = format!("cannot modify limit: {}", file_error(error));
            fail(shell, resource.name.as_bytes(), &reason)
        };
        let Some(limit) = resource.limit else {
            return refused(shell, &io::ErrorKind::InvalidInput.into());
        };
        let value = match setting {
            b"unlimited" => None,
            b"hard" => current[1],
            b"soft" => current[0],
            digits if digits.iter().all(u8::is_ascii_digit) => {
                // A number that is too large is the largest one.
                let count = digits.iter().fold(0u64, |count, digit| {
                    let count = count.saturating_mul(10);
                    count.saturating_add(u64::from(digit - b'0'))
                });
                let Some(bytes) = count.checked_mul(unit(shell, resource)) else {
                    return fail(shell, digits, "limit out of range");
                };
                Some(bytes)
            }
            other => return fail(shell, other, "invalid number"),
        };
        // Without -H or -S both limits change.
        let next = [
            if hard && !soft { current[0] } else { value },
            if soft && !hard { current[1] } else { value },
        ];
        if let Err(error) = shell.set_limit(limit, next) {
            return refused(shell, &error);
        }
    }
    write_out(shell, b"ulimit", text.as_bytes())
}
