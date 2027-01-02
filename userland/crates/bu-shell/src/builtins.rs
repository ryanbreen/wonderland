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
    prompt, quote,
    script::Script,
    shell::{is_current, write_all, Call, Flow, NameHasher, Opt, Shell, Unwind},
    stack,
    toggles::{self, Toggle},
    traps, umask,
    variables::Item,
};
use bu_diag::{file_error, FAILURE, NOT_FOUND, TROUBLE};
use bu_fmt::escape;
pub use bu_jobs::input::number;
use bu_jobs::{
    input::{self, seconds, terminal_input, End, Got, Reading, Separators, Wrong},
    limits::{self, Limits, Refused},
};
use bu_sys::{
    errno::EBADF,
    screen::poll_input,
    shell::{self as sys, Limit},
    signal::{Signal, SignalSet, SIGALRM, SIGPIPE},
    terminal::lflag,
};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    ffi::{OsStr, OsString},
    hash::BuildHasherDefault,
    io,
    os::{
        fd::AsFd,
        unix::ffi::{OsStrExt, OsStringExt},
    },
    path::Path,
    process::ExitCode,
    sync::LazyLock,
    time::{Duration, Instant},
};

pub struct Builtin {
    pub name: &'static str,
    /// Found before functions, and an error in it ends a script.
    pub special: bool,
    pub run: fn(&mut Shell, &[Bytes]) -> Flow<i32>,
}

pub const fn special(name: &'static str, run: fn(&mut Shell, &[Bytes]) -> Flow<i32>) -> Builtin {
    Builtin {
        name,
        special: true,
        run,
    }
}
pub const fn regular(name: &'static str, run: fn(&mut Shell, &[Bytes]) -> Flow<i32>) -> Builtin {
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

/// The names of the built-ins that this shell has.
pub fn names(shell: &Shell) -> impl Iterator<Item = &'static str> + '_ {
    let own = BASH.iter().filter(|_| shell.bash);
    let own = BUILTINS.iter().chain(own).map(|own| own.name);
    own.chain(shell.loaded.keys().copied())
}

/// Those of bash in order, each once, with whether POSIX calls it special.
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
    if shell.dash {
        return crate::dash::builtins::find(name);
    }
    if !shell.disabled.is_empty() && shell.disabled.contains(name) {
        return None;
    }
    all_known(name, shell)
}

/// The same, also when `enable -n` took it away.
pub fn all_known(name: &[u8], shell: &Shell) -> Option<&'static Builtin> {
    if !shell.loaded.is_empty() {
        let name = std::str::from_utf8(name).ok();
        if let Some((own, special)) = name.and_then(|name| shell.loaded.get(name)) {
            return Some(match special {
                true => &own.special,
                false => &own.builtin,
            });
        }
    }
    let own = BY_NAME[0].get(name).filter(|_| shell.bash);
    own.copied().or_else(|| find(name))
}

/// The result of a special built-in after an error, whose message is written.
/// It ends a script, but not one of bash's. In POSIX mode that has one way to
/// use a built-in wrongly and go on: in a condition.
pub fn failed(shell: &mut Shell, status: u8) -> Flow<i32> {
    let goes_on = shell.bash && shell.guarded && !shell.excused && status == TROUBLE;
    if shell.lenient() || goes_on {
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
    write_out_to(shell, name, text, 1)
}

/// The same to another descriptor.
pub fn write_out_to(shell: &Shell, name: &[u8], text: &[u8], to: i32) -> Flow<i32> {
    if let Some(sink) = shell.sink.borrow_mut().as_mut().filter(|_| to == 1) {
        sink.extend_from_slice(text);
        return Ok(0);
    }
    if let Err(error) = write_all(to, text) {
        if shell.traps.ending() == Some(SIGPIPE) {
            // The signal ends the shell, which is silent then.
            return Ok(1);
        }
        if shell.dash {
            shell.error_about(name, "I/O error");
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
    let line = format!("{name}: usage: {name} {synopsis}");
    shell.error_text(format!("{}\n", line.trim_end()).as_bytes());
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

/// The same where a colon in `known` follows a letter that takes a value. Gives each letter with
/// its value.
#[allow(clippy::type_complexity)]
pub fn read_options<'a>(
    shell: &Shell,
    args: &'a [Bytes],
    known: &[u8],
    synopsis: &str,
) -> Result<(Vec<(u8, &'a [u8])>, &'a [Bytes]), i32> {
    let mut found = Vec::new();
    let mut rest = &args[1..];
    while let Some(mut group) = rest.first().and_then(|word| word.strip_prefix(b"-")) {
        if group.is_empty() {
            break;
        }
        rest = &rest[1..];
        if group == b"-" {
            break;
        }
        while let Some((&letter, after)) = group.split_first() {
            group = after;
            let refuse = |reason: &[u8]| {
                shell.error(&[&args[0], &b": -"[..], &[letter], b": ", reason].concat());
                usage(shell, &String::from_utf8_lossy(&args[0]), synopsis)
            };
            let place = known.iter().position(|&own| own == letter);
            let Some(place) = place.filter(|_| letter != b':') else {
                return Err(refuse(b"invalid option"));
            };
            let mut value = &b""[..];
            if known.get(place + 1) == Some(&b':') {
                value = if !group.is_empty() {
                    std::mem::take(&mut group)
                } else if let Some((value, after)) = rest.split_first() {
                    rest = after;
                    value
                } else {
                    return Err(refuse(b"option requires an argument"));
                };
            }
            found.push((letter, value));
        }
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
        return Err(shell.restart());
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
                return Err(match shell.bash && shell.watched() {
                    true => Unwind::Exit,
                    false => Unwind::Break(shell.loops),
                });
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
    shell.leaves = true;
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
            shell.parameters.shift(n);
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
struct Made {
    text: RefCell<Bytes>,
    /// How many bytes that was, with those that are written.
    count: Cell<usize>,
}

impl io::Write for &Made {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.count.set(self.count.get() + data.len());
        self.text.borrow_mut().write(data)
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
    write_formatted(shell, b"printf", target, words, 1)
}

/// Write a format and its values, or give the result to the variable `target`.
pub fn write_formatted(
    shell: &mut Shell,
    command: &[u8],
    target: Option<&[u8]>,
    words: &[Bytes],
    to: i32,
) -> Flow<i32> {
    let (made, written) = (Made::default(), Cell::new(0));
    // The variables of `%n`, and where this pass over the format started.
    let (counts, start) = (RefCell::new(Vec::new()), Cell::new(0));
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
            let mut text = made.text.borrow_mut();
            let end = text.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
            if end > 0 && target.is_none() {
                let lines: Bytes = text.drain(..end).collect();
                let status = write_out_to(shell, command, &lines, to);
                written.set(status.unwrap_or(1).max(written.get()));
            }
            shell.error_about(command, message);
        };
        let count = |name: Option<&[u8]>| {
            let Some(name) = name else {
                start.set(made.count.get());
                return true;
            };
            if is_name(name) {
                let count = made.count.get() - start.get();
                counts.borrow_mut().push((name.to_vec(), count));
                return true;
            }
            let name = String::from_utf8_lossy(name);
            report(&format!("`{name}': not a valid identifier"));
            false
        };
        let own = printf::Shell {
            charset: shell.charset(),
            numbers: shell.numbers(),
            double: shell.option(Opt::Posix),
            bash: Some(printf::Bash {
                time: &time,
                report: &report,
                count: &count,
            }),
        };
        printf::text(&mut &made, &words[0], &words[1..], &own)
    };
    let words = words.iter().cloned().map(OsString::from_vec).collect();
    let valid = run(shell, words);
    let status = i32::from(!valid).max(written.get());
    for (name, count) in counts.into_inner() {
        // As in the original, a variable that cannot change leaves the status alone.
        shell.try_assign(&name, count.to_string().into())?;
    }
    let text = made.text.into_inner();
    let Some(target) = target else {
        return Ok(write_out_to(shell, command, &text, to)?.max(status));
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
    let parameters = (args.len() > 2)
        .then(|| std::mem::replace(&mut shell.parameters, args[2..].to_vec().into()));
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

fn times(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    if shell.bash {
        if let Err(status) = letters(shell, args, b"", "") {
            return failed(shell, status as u8);
        }
    }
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
        for (path, uses, _) in shell.hashed.values() {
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
        } else if let Some((_, uses, _)) = shell.hashed.get_mut(name) {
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
        shell.parameters.to_vec()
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

/// The same as `Reading::line`, from the editor of lines.
fn edited(
    reading: &Reading,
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
        deadline: reading.deadline,
        most: reading.count,
        delimiter: (!reading.exact).then_some(reading.delimiter),
    };
    loop {
        let (text, end) = match shell.type_line(&asked)? {
            Typed::Line(text) if reading.exact => (text, End::Full),
            Typed::Line(text) => (text, End::Delimiter),
            Typed::End => (Vec::new(), End::File),
            // What was typed until then is gone, as in the original.
            Typed::Time => return Ok((Vec::new(), Vec::new(), End::Time)),
            Typed::Signal => return Err(io::ErrorKind::Interrupted.into()),
        };
        let most = reading.missing(charset, &line);
        // The line can end because it has enough characters, which a
        // backslash at its end does not change.
        let full = charset.units(&text).count() >= most;
        let end = if full { End::Full } else { end };
        let text = reading.cut(text, charset, most);
        if !reading.take(text, end, &mut line, &mut escaped, &mut backslash) {
            return Ok((line, escaped, end));
        }
    }
}

pub fn read(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let synopsis = if shell.bash {
        "[-ers] [-a array] [-d delim] [-i text] [-n nchars] [-N nchars] [-p prompt] \
         [-t timeout] [-u fd] [name ...]"
    } else {
        "[-rs] [-d delim] [-n count] [-p prompt] [-t seconds] [-u fd] [name ...]"
    };
    let letters: &[u8] = if shell.bash {
        b"adeinNprstu"
    } else {
        b"dnprstu"
    };
    let asked = match input::read_options(&args[1..], letters, shell.bash) {
        Ok(asked) => asked,
        Err(Wrong::About(value, reason)) => {
            shell.error_about(&[b"read: ", value].concat(), reason);
            return Ok(1);
        }
        Err(Wrong::Option(letter) | Wrong::Lacks(letter)) => {
            let known = letters.contains(&letter);
            let reason = if known {
                "option requires an argument"
            } else {
                "invalid option"
            };
            shell.error(&[b"read: -", &[letter][..], b": ", reason.as_bytes()].concat());
            return Ok(usage(shell, "read", synopsis));
        }
    };
    let input::Asked {
        mut reading,
        array,
        first,
        edits,
        silent,
        prompt,
        mut time,
        from,
        names,
    } = asked;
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
        let result = edited(&reading, shell, prompt, first.unwrap_or_default(), silent);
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
            let stops = || shell.traps.interrupting().is_some();
            reading.line(&mut got, shell.charset(), stops, || {
                if shell.interactive && bu_sys::isatty_fd(0) {
                    let prompt = shell.value(b"PS2").unwrap_or_default();
                    shell.error_text(&prompt);
                }
            })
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
    let failed = if shell.bash { 1 } else { TROUBLE.into() };
    let mut fields = if reply || reading.exact && array.is_none() {
        vec![line]
    } else {
        let count = array.map_or(names.len(), |_| usize::MAX);
        let ifs = shell.value(b"IFS");
        let separators = Separators::new(ifs.as_deref(), || shell.charset());
        separators.split_line(&line, &escaped, count)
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

const ULIMIT: &str = "[-SHabcdefiklmnpqrstuvxPRT] [limit]";

/// The limits of the shell, whose stack can be larger than what its programs get.
impl Limits for Shell {
    fn get(&self, which: Limit) -> io::Result<[Option<u64>; 2]> {
        self.limit(which)
    }
    fn set(&self, which: Limit, next: [Option<u64>; 2]) -> io::Result<()> {
        self.set_limit(which, next)
    }
}

fn ulimit(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    // The unit of a file's size is larger in bash.
    let block = if shell.lenient() { 1024 } else { 512 };
    match limits::ulimit(&args[1..], block, shell) {
        Ok(text) => write_out(shell, b"ulimit", text.as_bytes()),
        Err(Refused::Option(letter)) => {
            shell.error(&[b"ulimit: -", &[letter][..], b": invalid option"].concat());
            Ok(usage(shell, "ulimit", ULIMIT))
        }
        Err(Refused::About(subject, reason)) => {
            shell.error_about(&[b"ulimit: ", &subject[..]].concat(), &reason);
            Ok(1)
        }
    }
}
