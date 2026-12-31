//! The built-in commands of dash.
use super::{format, jobs, options as settings, parser, read_file, reason, test, STALE, START};
use crate::{
    ast::Bytes,
    builtins::{regular, special, write_out, Builtin, STANDARD_PATH},
    directory,
    exec::{self, Found, Lookup},
    input::Input,
    parser::is_name,
    script::Script,
    shell::{Flow, Hashed, Shell, Unwind},
    traps,
};
use bu_diag::{file_error, NOT_FOUND};
use bu_jobs::{
    input::{End, Got, Reading, Separators},
    umask,
};
use bu_sys::{
    shell::{self as sys, Limit},
    signal::SIGCHLD,
};
use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};

static BUILTINS: [Builtin; 39] = [
    special(".", dot),
    special(":", yes),
    regular("[", test::test),
    regular("alias", alias),
    regular("bg", jobs::bg),
    special("break", break_),
    regular("cd", cd),
    regular("chdir", cd),
    regular("command", command),
    special("continue", continue_),
    regular("echo", format::echo),
    special("eval", eval),
    special("exec", exec_command),
    special("exit", exit),
    special("export", export),
    regular("false", no),
    regular("fg", jobs::fg),
    regular("getopts", getopts),
    regular("hash", hash),
    regular("jobs", jobs::jobs),
    regular("kill", jobs::kill),
    special("local", local),
    regular("printf", format::printf),
    regular("pwd", pwd),
    regular("read", read),
    special("readonly", readonly),
    special("return", return_),
    special("set", settings::set),
    special("shift", shift),
    regular("test", test::test),
    special("times", times),
    special("trap", trap),
    regular("true", yes),
    regular("type", type_),
    regular("ulimit", ulimit),
    regular("umask", mask),
    regular("unalias", unalias),
    special("unset", unset),
    regular("wait", jobs::wait),
];

pub fn find(name: &[u8]) -> Option<&'static Builtin> {
    let found = BUILTINS.binary_search_by(|own| own.name.as_bytes().cmp(name));
    found.ok().map(|index| &BUILTINS[index])
}

pub fn is_special(name: &[u8]) -> bool {
    find(name).is_some_and(|own| own.special)
}

/// Run a built-in, whose name its messages have. An error of a regular one is
/// only its status.
pub fn call(shell: &mut Shell, builtin: &'static Builtin, words: &[Bytes]) -> Flow<i32> {
    let name = builtin.name.as_bytes();
    let outer = shell.own.place.replace(name.into());
    if name == b"command" {
        shell.own.around = outer.clone();
    }
    let (frames, layers) = (shell.frames.len(), shell.layers.len());
    let result = (builtin.run)(shell, words);
    shell.own.place = outer;
    match result {
        Err(Unwind::Abort) if !builtin.special => {
            shell.leave_to(frames, layers);
            Ok(shell.status)
        }
        result => result,
    }
}

/// End a command after an error.
pub fn fail<T>(shell: &mut Shell, message: &[u8]) -> Flow<T> {
    shell.error(message);
    Err(shell.abort())
}

/// Read the letters before the operands, as far as they are known.
pub fn options<'a>(
    shell: &mut Shell,
    args: &'a [Bytes],
    known: &[u8],
) -> Flow<(Bytes, &'a [Bytes])> {
    let mut found = Bytes::new();
    let mut rest = &args[1..];
    while let Some(letters) = rest.first().and_then(|word| word.strip_prefix(b"-")) {
        if letters.is_empty() {
            break;
        }
        rest = &rest[1..];
        if letters == b"-" {
            break;
        }
        for &letter in letters {
            if !known.contains(&letter) {
                return fail(shell, &[b"Illegal option -", &[letter][..]].concat());
            }
            found.push(letter);
        }
    }
    Ok((found, rest))
}

/// The number in an operand, with any white space before and after it.
pub fn number(word: &[u8]) -> Option<i64> {
    let space = |b: &u8| b.is_ascii_whitespace() || *b == b'\x0b';
    let end = word.iter().rposition(|b| !space(b)).map_or(0, |i| i + 1);
    crate::builtins::number(&word[..end])
}

/// A number that is not below zero.
pub fn natural(shell: &mut Shell, word: &[u8]) -> Flow<i32> {
    let value = number(word).and_then(|value| i32::try_from(value).ok());
    match value.filter(|&value| value >= 0) {
        Some(value) => Ok(value),
        None => fail(shell, &[b"Illegal number: ", word].concat()),
    }
}

fn yes(_: &mut Shell, _: &[Bytes]) -> Flow<i32> {
    Ok(0)
}

fn no(_: &mut Shell, _: &[Bytes]) -> Flow<i32> {
    Ok(1)
}

fn leave_loop(shell: &mut Shell, args: &[Bytes], unwind: fn(usize) -> Unwind) -> Flow<i32> {
    let count = match args.get(1) {
        None => 1,
        Some(word) => match natural(shell, word)? {
            0 => return fail(shell, &[b"Illegal number: ", &word[..]].concat()),
            count => count as usize,
        },
    };
    if shell.loops == 0 {
        return Ok(0);
    }
    shell.status = 0;
    Err(unwind(count.min(shell.loops)))
}

fn break_(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    leave_loop(shell, args, Unwind::Break)
}

fn continue_(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    leave_loop(shell, args, Unwind::Continue)
}

fn exit(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let before = shell.status;
    let status = match (args.get(1), shell.trapped) {
        (Some(word), _) => natural(shell, word)?,
        (None, Some((status, _))) => status,
        (None, None) => before,
    };
    if !shell.may_leave() {
        return Ok(0);
    }
    shell.status = status & 0xff;
    if shell.ends_in_place() {
        shell.run_exit_action();
    }
    Err(Unwind::Exit)
}

fn return_(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    if let Some(word) = args.get(1) {
        shell.status = natural(shell, word)?;
    } else if let Some((status, returns)) = shell.trapped {
        // In a function that the action calls, this does not end the action.
        if shell.returns == returns {
            shell.status = status;
        }
    }
    Err(match shell.returns {
        0 if !shell.traps.exiting => Unwind::Exit,
        _ => Unwind::Return,
    })
}

fn shift(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let count = match args.get(1) {
        Some(word) => natural(shell, word)? as usize,
        None => 1,
    };
    if count > shell.parameters.len() {
        return fail(shell, b"can't shift that many");
    }
    shell.parameters.shift(count);
    shell.own.getopts = START;
    Ok(0)
}

fn eval(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    if args.len() < 2 {
        return Ok(0);
    }
    let line = shell.line;
    let text = args[1..].join(&b' ');
    let result = shell.run_inside(&mut Input::text(text, 1), "eval");
    let result = result.and_then(|()| shell.check_end());
    shell.line = line;
    result?;
    Ok(shell.status)
}

fn dot(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (_, words) = options(shell, args, b"")?;
    let Some(name) = words.first() else {
        return Ok(0);
    };
    let mut path = name.clone();
    if !name.contains(&b'/') {
        let folders = shell.value(b"PATH").unwrap_or_default();
        let mut all = exec::candidates(name, &folders);
        let found = all.find(|path| Path::new(OsStr::from_bytes(path)).is_file());
        match found.filter(|_| !name.is_empty()) {
            Some(found) => path = found,
            None => return fail(shell, &[&name[..], b": not found"].concat()),
        }
    }
    let script = match Script::open(&path) {
        Ok(script) => script,
        Err(error) => {
            let text = [b"cannot open ", &path[..], b": ", reason(&error).as_bytes()].concat();
            return fail(shell, &text);
        }
    };
    // The first command still sees the status from before.
    read_file(shell, script, name)?;
    Ok(shell.status)
}

fn exec_command(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    if args.len() < 2 {
        shell.keeps_redirects = true;
        return Ok(0);
    }
    let found = shell.look_up(&args[1]);
    // A program that takes the shell's place also gets its group.
    shell.stop_control();
    shell.execute(&args[1..], found)?;
    Err(Unwind::Exit)
}

/// The quoting of the values that `set`, `export`, and the others list.
pub fn quoted(text: &[u8]) -> Bytes {
    let mut out = Bytes::new();
    let mut rest = text;
    loop {
        let len = rest.iter().take_while(|&&b| b != b'\'').count();
        if len > 0 || out.is_empty() {
            out.extend([b"'", &rest[..len], b"'"].concat());
        }
        rest = &rest[len..];
        let len = rest.iter().take_while(|&&b| b == b'\'').count();
        if len > 0 {
            out.extend([b"\"", &rest[..len], b"\""].concat());
        }
        rest = &rest[len..];
        if rest.is_empty() {
            return out;
        }
    }
}

/// List the variables that WANTED chooses, each after a prefix.
fn list(
    shell: &mut Shell,
    command: &str,
    prefix: &str,
    wanted: impl Fn(&crate::shell::Variable) -> bool,
) -> Flow<i32> {
    let mut all: Vec<_> = shell
        .variables
        .iter()
        .filter(|(_, own)| wanted(own))
        .collect();
    all.sort_unstable_by_key(|(name, _)| *name);
    let mut text = Bytes::new();
    for (name, variable) in all {
        text.extend(prefix.as_bytes());
        text.extend(name);
        if let Some(value) = variable.text() {
            text.push(b'=');
            text.extend(quoted(value));
        }
        text.push(b'\n');
    }
    write_out(shell, command.as_bytes(), &text)
}

pub fn list_variables(shell: &mut Shell) -> Flow<i32> {
    list(shell, "set", "", |own| own.text().is_some())
}

/// Split `name=value`, and refuse a name that is none.
fn assigned<'a>(shell: &mut Shell, word: &'a [u8]) -> Flow<(&'a [u8], Option<Bytes>)> {
    let end = word.iter().position(|&b| b == b'=').unwrap_or(word.len());
    let (name, value) = word.split_at(end);
    if !is_name(name) {
        return fail(shell, &[name, b": bad variable name"].concat());
    }
    Ok((name, value.get(1..).map(<[u8]>::to_vec)))
}

fn mark(shell: &mut Shell, args: &[Bytes], locks: bool) -> Flow<i32> {
    let (letters, words) = options(shell, args, b"p")?;
    if words.is_empty() || !letters.is_empty() {
        return if locks {
            list(shell, "readonly", "readonly ", |own| own.readonly)
        } else {
            list(shell, "export", "export ", |own| own.export)
        };
    }
    for word in words {
        let (name, value) = assigned(shell, word)?;
        if let Some(value) = value {
            shell.assign(name, value)?;
        }
        let variable = shell.variable(name);
        variable.readonly |= locks;
        variable.export |= !locks;
    }
    Ok(0)
}

fn export(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    mark(shell, args, false)
}

fn readonly(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    mark(shell, args, true)
}

fn local(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    if shell.frames.is_empty() {
        return fail(shell, b"not in a function");
    }
    let words = match args.get(1) {
        Some(word) if word == b"--" => &args[2..],
        _ => &args[1..],
    };
    for word in words {
        if word == b"-" {
            let options = shell.options;
            if let Some(frame) = shell.frames.last_mut() {
                frame.options.get_or_insert(options);
            }
            continue;
        }
        let (name, value) = assigned(shell, word)?;
        let locked = shell.variables.get(name).is_some_and(|own| own.readonly);
        if !locked && !shell.make_local("local", name, true) {
            return Err(shell.abort());
        }
        if let Some(value) = value {
            shell.assign(name, value)?;
        }
    }
    Ok(0)
}

fn unset(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (letters, names) = options(shell, args, b"fv")?;
    for name in names {
        if letters.last() == Some(&b'f') {
            shell.functions.remove(name);
            continue;
        }
        if !is_name(name) {
            return fail(shell, &[&name[..], b": bad variable name"].concat());
        }
        if !shell.can_change(name) {
            return Err(shell.abort());
        }
        shell.remove_variable(name);
        if name == b"OPTIND" {
            return fail(shell, b"Illegal number: ");
        }
    }
    Ok(0)
}

fn times(shell: &mut Shell, _: &[Bytes]) -> Flow<i32> {
    let seconds = match sys::times() {
        Ok(seconds) => seconds,
        Err(error) => return fail(shell, file_error(&error).as_bytes()),
    };
    let [a, b, c, d] = seconds.map(|s| format!("{}m{:.6}s", (s / 60.0) as u64, s % 60.0));
    write_out(shell, b"times", format!("{a} {b}\n{c} {d}\n").as_bytes())
}

fn alias(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let line = |name: &[u8], value: &[u8]| [name, b"=", &quoted(value), b"\n"].concat();
    if args.len() == 1 {
        let all = shell.aliases.iter();
        let text: Bytes = all.flat_map(|(name, value)| line(name, value)).collect();
        return write_out(shell, b"alias", &text);
    }
    let mut status = 0;
    for word in &args[1..] {
        // An equals sign at the start belongs to the name.
        let end = word.iter().skip(1).position(|&b| b == b'=');
        if let Some(end) = end {
            let (name, value) = (&word[..=end], &word[end + 2..]);
            shell.aliases.insert(name.to_vec(), value.to_vec());
        } else if let Some(value) = shell.aliases.get(word) {
            status = write_out(shell, b"alias", &line(word, value))?.max(status);
        } else {
            shell.error_text(&[b"alias: ", &word[..], b" not found\n"].concat());
            status = 1;
        }
    }
    Ok(status)
}

fn unalias(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (letters, names) = options(shell, args, b"a")?;
    if !letters.is_empty() {
        shell.aliases.clear();
        return Ok(0);
    }
    let mut status = 0;
    for name in names {
        if shell.aliases.remove(name).is_none() {
            shell.error_text(&[b"unalias: ", &name[..], b" not found\n"].concat());
            status = 1;
        }
    }
    Ok(status)
}

/// What a name is for `type` and `command`, as a line with its newline. There
/// is none for a name that is nothing.
fn describe(shell: &mut Shell, name: &[u8], long: bool, standard: bool) -> Option<Bytes> {
    let own = shell.value(b"PATH").unwrap_or_default();
    let folders = if standard { STANDARD_PATH } else { &own };
    let say = |what: &str| match long {
        true => [name, b" is ", what.as_bytes(), b"\n"].concat(),
        false => [name, b"\n"].concat(),
    };
    if parser::is_keyword(name) {
        return Some(say("a shell keyword"));
    }
    if let Some(value) = shell.aliases.get(name) {
        return Some(match long {
            true => [name, b" is an alias for ", value, b"\n"].concat(),
            false => [b"alias ", name, b"=", &quoted(value), b"\n"].concat(),
        });
    }
    if !is_special(name) && shell.functions.contains_key(name) {
        return Some(say("a shell function"));
    }
    match find(name) {
        Some(own) if own.special => return Some(say("a special shell builtin")),
        Some(_) => return Some(say("a shell builtin")),
        None => {}
    }
    let hashed = shell.hashed.get(name).filter(|_| !standard);
    let (path, tracked) = match hashed {
        Some((path, ..)) => (path.clone(), true),
        None => match shell.search_path(name, folders) {
            // A path is there also if it cannot run.
            Found::Path(path)
                if !name.contains(&b'/') || Path::new(OsStr::from_bytes(&path)).exists() =>
            {
                if !standard && !name.contains(&b'/') {
                    shell.hashed.insert(name.to_vec(), (path.clone(), 0, false));
                }
                (path, false)
            }
            _ => return None,
        },
    };
    Some(match (long, tracked) {
        (false, _) => [&path[..], b"\n"].concat(),
        (true, false) => [name, b" is ", &path, b"\n"].concat(),
        (true, true) => [name, b" is a tracked alias for ", &path, b"\n"].concat(),
    })
}

/// Write what a name is, or with `long` also that it is nothing.
fn tell(shell: &mut Shell, command: &[u8], name: &[u8], long: bool, standard: bool) -> Flow<i32> {
    match describe(shell, name, long, standard) {
        Some(text) => write_out(shell, command, &text),
        None => {
            if long {
                write_out(shell, command, &[name, b": not found\n"].concat())?;
            }
            Ok(NOT_FOUND.into())
        }
    }
}

fn type_(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let mut status = 0;
    for name in &args[1..] {
        status = tell(shell, b"type", name, true, false)?.max(status);
    }
    Ok(status)
}

fn command(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let tail = std::mem::take(&mut shell.own.tail);
    let (letters, words) = options(shell, args, b"pvV")?;
    let Some(name) = words.first() else {
        return Ok(0);
    };
    let standard = letters.contains(&b'p');
    if letters.iter().any(|letter| b"vV".contains(letter)) {
        return tell(shell, b"command", name, letters.contains(&b'V'), standard);
    }
    // The messages are those of the command itself.
    let around = shell.own.around.take();
    let outer = std::mem::replace(&mut shell.own.place, around);
    let result = if standard && find(name).is_none() {
        let found = shell.search_path(name, STANDARD_PATH);
        shell.external(words, 0, &[], found, tail)
    } else {
        shell.run_words(words.to_vec(), &[], &[], Lookup::NoFunctions, tail)
    };
    shell.own.place = outer;
    result.map(|()| shell.status)
}

fn hash(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (letters, names) = options(shell, args, b"r")?;
    if !letters.is_empty() {
        shell.hashed.clear();
        return Ok(0);
    }
    if names.is_empty() {
        let all = shell.hashed.values();
        let line = |(path, uses, _): &Hashed| {
            let mark: &[u8] = if *uses == STALE { b"*" } else { b"" };
            [&path[..], mark, b"\n"].concat()
        };
        let text: Bytes = all.flat_map(line).collect();
        return write_out(shell, b"hash", &text);
    }
    let mut status = 0;
    for name in names {
        let known = name.contains(&b'/') || find(name).is_some();
        if known || shell.functions.contains_key(name) {
            continue;
        }
        shell.hashed.remove(name);
        if !matches!(shell.look_up(name), Found::Path(_)) {
            shell.error_about(name, "not found");
            status = 1;
        }
    }
    Ok(status)
}

fn cd(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (letters, words) = options(shell, args, b"LP")?;
    let follow = letters.last() == Some(&b'P');
    let mut says = false;
    let target = match words.first() {
        None => shell.value(b"HOME").unwrap_or_default(),
        Some(word) if word == b"-" => {
            says = true;
            let old = shell.value(b"OLDPWD").or_else(|| shell.value(b"PWD"));
            old.unwrap_or_default()
        }
        Some(word) => word.clone(),
    };
    let mut chosen = target.clone();
    let first = target.split(|&b| b == b'/').next().unwrap_or_default();
    let list = shell.value(b"CDPATH").unwrap_or_default();
    let searches = target.is_empty() || !matches!(first, b"" | b"." | b"..");
    if searches && !list.is_empty() {
        for entry in list.split(|&b| b == b':') {
            let full = match entry {
                b"" => target.clone(),
                _ => [entry, b"/", &target].concat(),
            };
            if full.is_empty() || Path::new(OsStr::from_bytes(&full)).is_dir() {
                says |= !entry.is_empty();
                chosen = full;
                break;
            }
        }
    }
    if chosen.is_empty() {
        // Nowhere to go is the same directory.
        let here = shell.value(b"PWD").unwrap_or_default();
        shell.assign(b"OLDPWD", here)?;
        return Ok(0);
    }
    let from = directory::logical(shell).ok();
    let Ok(new) = directory::change(&chosen, from.as_deref(), follow) else {
        return fail(shell, &[b"can't cd to ", &target[..]].concat());
    };
    shell.place = Some(new.clone());
    for (_, uses, _) in shell.hashed.values_mut() {
        *uses = STALE;
    }
    let old = shell.value(b"PWD").unwrap_or_default();
    shell.assign(b"OLDPWD", old)?;
    shell.assign(b"PWD", new.clone())?;
    shell.variable(b"OLDPWD").export = true;
    shell.variable(b"PWD").export = true;
    if says {
        return write_out(shell, b"cd", &[&new[..], b"\n"].concat());
    }
    Ok(0)
}

fn pwd(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (letters, _) = options(shell, args, b"LP")?;
    let found = match letters.last() {
        Some(b'P') => directory::physical(),
        _ => directory::logical(shell),
    };
    match found {
        Ok(name) => write_out(shell, b"pwd", &[&name[..], b"\n"].concat()),
        Err(error) => {
            shell.error(file_error(&error).as_bytes());
            Ok(1)
        }
    }
}

fn read(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let mut words = &args[1..];
    let mut raw = false;
    let mut prompt = Bytes::new();
    while let Some(mut letters) = words.first().and_then(|word| word.strip_prefix(b"-")) {
        if letters.is_empty() {
            break;
        }
        words = &words[1..];
        if letters == b"-" {
            break;
        }
        while let Some((letter, rest)) = letters.split_first() {
            letters = rest;
            match letter {
                b'r' => raw = true,
                b'p' if !rest.is_empty() => prompt = std::mem::take(&mut letters).to_vec(),
                b'p' => {
                    let Some((next, rest)) = words.split_first() else {
                        return fail(shell, b"No arg for -p option");
                    };
                    (prompt, words) = (next.clone(), rest);
                }
                _ => return fail(shell, &[b"Illegal option -", &[*letter][..]].concat()),
            }
        }
    }
    if !prompt.is_empty() && bu_sys::isatty_fd(0) {
        shell.error_text(&prompt);
    }
    if words.is_empty() {
        return fail(shell, b"arg count");
    }
    let reading = Reading {
        raw,
        keeps: false,
        delimiter: b'\n',
        exact: false,
        count: None,
        deadline: None,
    };
    let mut got = Got::default();
    let charset = shell.charset();
    let asks = shell.interactive && bu_sys::isatty_fd(0);
    let more = shell.value(b"PS2").filter(|_| asks).unwrap_or_default();
    let end = {
        let shell = &*shell;
        let stops = || {
            shell
                .traps
                .interrupting()
                .or(shell.traps.waiting().next())
                .is_some()
        };
        reading.line(&mut got, charset, stops, || shell.error_text(&more))
    };
    let end = match end {
        Ok(End::Signal) => match shell.traps.waiting().next() {
            // One with an action ends the line where it is, as the end of a file does.
            Some(_) => End::File,
            None => return Ok(128 + shell.traps.interrupting().unwrap_or(0)),
        },
        Ok(end) => end,
        Err(_) => End::File,
    };
    let ifs = shell.value(b"IFS");
    let mut separators = Separators::new(ifs.as_deref(), || charset);
    separators.drops_escaped = true;
    let mut fields = separators.split_line(&got.line, &got.escaped, words.len());
    fields.resize(words.len(), Bytes::new());
    for (name, value) in words.iter().zip(fields) {
        let name = before_equals(name);
        if !is_name(name) {
            return fail(shell, &[&name[..], b": bad variable name"].concat());
        }
        shell.assign(name, value)?;
    }
    Ok((end == End::File).into())
}

/// The name in an operand of `read` or `getopts`, which ends at `=`.
fn before_equals(word: &[u8]) -> &[u8] {
    word.split(|&b| b == b'=').next().unwrap_or_default()
}

fn getopts(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (Some(options), Some(name)) = (args.get(1), args.get(2)) else {
        return fail(shell, b"usage: getopts optstring name [arg...]");
    };
    let own = args.len() > 3;
    let words = match own {
        true => args[3..].to_vec(),
        false => shell.parameters.to_vec(),
    };
    let (mut index, mut offset) = shell.own.getopts;
    if index == 0 || index > words.len() + 1 {
        (index, offset) = START;
    }
    // Letters can be left in the word before the next one.
    let before = index.checked_sub(2).and_then(|before| words.get(before));
    let mut word = before.filter(|word| offset > 0 && offset < word.len());
    if word.is_none() {
        offset = 1;
        word = words.get(index - 1);
        word = word.filter(|word| word.len() > 1 && word[0] == b'-');
        index += usize::from(word.is_some());
    }
    let mut found = b"?".to_vec();
    let mut argument = None;
    let mut status = 0;
    if let Some(word) = word.filter(|word| offset > 1 || *word != b"--") {
        let letter = word[offset];
        offset += 1;
        let silent = options.starts_with(b":");
        let mut place = 0;
        while options.get(place).is_some_and(|&own| own != letter) {
            place += 1;
            place += usize::from(options.get(place) == Some(&b':'));
        }
        let known = place < options.len();
        let takes = options.get(place + 1) == Some(&b':');
        let mut rest = Some(word[offset..].to_vec());
        if known && takes {
            offset = 0;
            if rest.as_ref().is_some_and(Vec::is_empty) {
                rest = words.get(index - 1).cloned();
                index += usize::from(rest.is_some());
            }
        }
        match rest {
            _ if !known && silent => argument = Some(vec![letter]),
            _ if !known => {
                shell.error_text(&[b"Illegal option -", &[letter][..], b"\n"].concat());
            }
            _ if !takes => (found, argument) = (vec![letter], Some(Bytes::new())),
            Some(rest) => (found, argument) = (vec![letter], Some(rest)),
            None if silent => (found, argument) = (b":".to_vec(), Some(vec![letter])),
            None => {
                let text = [b"No arg for -", &[letter][..], b" option\n"].concat();
                shell.error_text(&text);
            }
        }
    } else {
        offset = 0;
        status = 1;
    }
    if let Some(argument) = argument {
        shell.assign(b"OPTARG", argument)?;
    } else if status == 0 {
        shell.remove_variable(b"OPTARG");
    }
    shell.assign(b"OPTIND", index.to_string().into())?;
    // An error starts over.
    shell.own.getopts = START;
    let name = before_equals(name);
    if !is_name(name) {
        return fail(shell, &[&name[..], b": bad variable name"].concat());
    }
    shell.assign(name, found)?;
    shell.own.getopts = (index, offset);
    Ok(status)
}

fn mask(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (letters, words) = options(shell, args, b"S")?;
    let current = umask::current();
    let Some(word) = words.first() else {
        let text = match letters.is_empty() {
            true => format!("{current:04o}\n"),
            false => umask::symbolic(current) + "\n",
        };
        return write_out(shell, b"umask", text.as_bytes());
    };
    let next = if word.first().is_some_and(u8::is_ascii_digit) {
        let octal = std::str::from_utf8(word).ok();
        let octal = octal.and_then(|word| u32::from_str_radix(word, 8).ok());
        let Some(octal) = octal else {
            return fail(shell, &[b"Illegal number: ", &word[..]].concat());
        };
        octal
    } else {
        let Some(allowed) = allow(word, !current & 0o777) else {
            return fail(shell, &[b"Illegal mode: ", &word[..]].concat());
        };
        !allowed
    };
    bu_sys::replace_umask(next & 0o777);
    Ok(0)
}

/// Change the permissions that a mask allows by the clauses of a symbolic
/// mode. The permissions of a class that they name are those of the start.
fn allow(mode: &[u8], start: u32) -> Option<u32> {
    let mut allowed = start;
    let mode = mode
        .strip_suffix(b",")
        .filter(|rest| !rest.is_empty())
        .unwrap_or(mode);
    if mode.is_empty() {
        return Some(allowed);
    }
    for clause in mode.split(|&b| b == b',') {
        let len = clause.iter().take_while(|b| b"ugoa".contains(b)).count();
        let (who, mut rest) = clause.split_at(len);
        let class = |b: &u8| match b {
            b'u' => 0o700,
            b'g' => 0o070,
            b'o' => 0o007,
            _ => 0o777,
        };
        let who = match who.iter().map(class).fold(0, |all, own| all | own) {
            0 => 0o777,
            who => who,
        };
        if rest.is_empty() {
            return None;
        }
        while let Some((operator @ (b'+' | b'-' | b'='), after)) = rest.split_first() {
            let len = after.iter().take_while(|b| !b"+-=".contains(b)).count();
            let (letters, after) = after.split_at(len);
            let mut bits = 0;
            for letter in letters {
                bits |= match letter {
                    b'r' => 0o444,
                    b'w' => 0o222,
                    b'x' => 0o111,
                    b'X' if start & 0o111 != 0 => 0o111,
                    b'X' | b's' => 0,
                    b'u' => (start >> 6 & 7) * 0o111,
                    b'g' => (start >> 3 & 7) * 0o111,
                    b'o' => (start & 7) * 0o111,
                    _ => return None,
                };
            }
            allowed = match operator {
                b'+' => allowed | bits & who,
                b'-' => allowed & !(bits & who),
                _ => allowed & !who | bits & who,
            };
            rest = after;
        }
        if !rest.is_empty() {
            return None;
        }
    }
    Some(allowed)
}

/// A limit with its letter, its name, and the size of its unit.
struct Resource(u8, Limit, &'static str, u64);

const RESOURCES: &[Resource] = &[
    Resource(b't', Limit::Cpu, "time(seconds)", 1),
    Resource(b'f', Limit::FileSize, "file(blocks)", 512),
    Resource(b'd', Limit::Data, "data(kbytes)", 1024),
    Resource(b's', Limit::Stack, "stack(kbytes)", 1024),
    Resource(b'c', Limit::Core, "coredump(blocks)", 512),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    Resource(b'm', Limit::Resident, "memory(kbytes)", 1024),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    Resource(b'l', Limit::LockedMemory, "locked memory(kbytes)", 1024),
    Resource(b'p', Limit::Processes, "process", 1),
    Resource(b'n', Limit::Files, "nofiles", 1),
    Resource(b'v', Limit::AddressSpace, "vmemory(kbytes)", 1024),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    Resource(b'w', Limit::Locks, "locks", 1),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    Resource(b'r', Limit::Realtime, "rtprio", 1),
];

fn ulimit(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let known: Bytes = RESOURCES.iter().map(|own| own.0).chain(*b"HSa").collect();
    let (letters, words) = options(shell, args, &known)?;
    let last = |among: &[u8]| letters.iter().rev().copied().find(|b| among.contains(b));
    let kind = last(b"HS");
    let show = |shell: &Shell, own: &Resource| {
        let value = shell.limit(own.1).ok().and_then(|[soft, hard]| match kind {
            Some(b'H') => hard,
            _ => soft,
        });
        match value {
            Some(value) => (value / own.3).to_string(),
            None => "unlimited".to_owned(),
        }
    };
    if letters.contains(&b'a') {
        let mut text = String::new();
        for own in RESOURCES {
            text += &format!("{:<20} {}\n", own.2, show(shell, own));
        }
        return write_out(shell, b"ulimit", text.as_bytes());
    }
    let letters: Bytes = letters
        .iter()
        .copied()
        .filter(|b| !b"HS".contains(b))
        .collect();
    let letter = letters.last().copied().unwrap_or(b'f');
    let own = RESOURCES.iter().find(|own| own.0 == letter);
    let own = own.unwrap_or(&RESOURCES[1]);
    let Some(word) = words.first() else {
        let text = show(shell, own) + "\n";
        return write_out(shell, b"ulimit", text.as_bytes());
    };
    if words.len() > 1 {
        return fail(shell, b"too many arguments");
    }
    let next = if word == b"unlimited" {
        None
    } else {
        let digits = !word.is_empty() && word.iter().all(u8::is_ascii_digit);
        let value = crate::builtins::number(word).filter(|_| digits);
        let value = value.and_then(|value| (value as u64).checked_mul(own.3));
        let Some(value) = value else {
            return fail(shell, b"bad number");
        };
        Some(value)
    };
    let result = shell.limit(own.1).and_then(|[soft, hard]| {
        let next = match kind {
            Some(b'H') => [soft, next],
            Some(_) => [next, hard],
            None => [next, next],
        };
        shell.set_limit(own.1, next)
    });
    if let Err(error) = result {
        let text = format!("error setting limit ({})", file_error(&error));
        return fail(shell, text.as_bytes());
    }
    Ok(0)
}

/// A condition from its number or its name, which has no prefix here.
fn condition(word: &[u8]) -> Option<i32> {
    let named = word.to_ascii_uppercase().starts_with(b"SIG");
    traps::parse(word).filter(|_| !named)
}

fn trap(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (_, words) = options(shell, args, b"")?;
    if words.is_empty() {
        let mut text = Bytes::new();
        for (&number, action) in shell.traps.own_actions() {
            text.extend([b"trap -- ", &quoted(action)[..], b" "].concat());
            text.extend(format!("{}\n", traps::name(number)).as_bytes());
        }
        return write_out(shell, b"trap", &text);
    }
    // One operand, and a number in the place of the action, name what to reset.
    let resets =
        words.len() == 1 || words[0].iter().all(u8::is_ascii_digit) && !words[0].is_empty();
    let (action, names) = match resets {
        true => (None, words),
        false => (
            Some(&words[0][..]).filter(|action| *action != b"-"),
            &words[1..],
        ),
    };
    for name in names {
        let Some(number) = condition(name) else {
            shell.error_text(&[b"trap: ", &name[..], b": bad trap\n"].concat());
            return Ok(1);
        };
        if number == SIGCHLD {
            shell.poll_jobs();
            shell.jobs.ends = 0;
        }
        shell.traps.set(number, action);
    }
    Ok(0)
}
