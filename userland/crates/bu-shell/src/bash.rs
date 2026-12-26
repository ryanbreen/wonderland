//! What only bash(1) has besides its language: the variables that it starts
//! with, coprocesses, and the built-ins that are neither those of POSIX nor
//! about variables.
use crate::{
    arith,
    ast::{Bytes, Command},
    builtins::{all_known, letters, number, table, usage, write_first, write_out},
    exec::Lookup,
    options, quote,
    shell::{read_part, End, Flow, Opt, Shell, Unwind, Value, Variable},
    toggles,
    variables::{Item, Key, Own, Place},
};
use bu_diag::{file_error, TROUBLE};
use bu_sys::shell::{self as sys, Fork};
use std::{
    ffi::OsStr,
    io::{self, BufRead},
    os::{fd::AsRawFd, unix::ffi::OsStrExt},
    path::Path,
    rc::Rc,
};
use test_expr::Wrong;

/// A command that runs beside the shell, and the shell's ends of the pipes
/// to it.
pub struct Coprocess {
    name: Bytes,
    /// Whether it has the variables. It has none if a name reference to an
    /// element or to a read-only variable named it, or if a later one has the
    /// same name.
    named: bool,
    pid: i32,
    /// From its output, and to its input. The script can close them.
    pub ends: [Option<i32>; 2],
}

/// The version of bash whose behavior this program has. Scripts test it to
/// know what they can use.
const VERSION: [&str; 5] = ["5", "2", "37", "1", "release"];

/// The same as `BASH_VERSION` has it.
pub const RELEASE: &str = "5.2.37(1)-release";

/// `HOSTTYPE`, `OSTYPE`, and `MACHTYPE` as bash writes them.
fn machine() -> [String; 3] {
    use std::env::consts::{ARCH, OS};
    let (vendor, system) = match OS {
        "linux" => ("unknown", "linux-gnu"),
        "macos" => ("apple", "darwin"),
        other => ("unknown", other),
    };
    let whole = format!("{ARCH}-{vendor}-{system}");
    [ARCH.into(), system.into(), whole]
}

impl Shell {
    /// Set the variables that only bash has, and take the settings that the
    /// environment has for them.
    pub fn set_bash_variables(&mut self) {
        let (real, effective) = bu_sys::user_ids();
        let inherited = |shell: &Shell, name: &[u8]| {
            let value = shell.variables.get(name).and_then(|v| v.text().cloned());
            value.unwrap_or_default()
        };
        let settings = |shell: &Shell, name: &[u8]| {
            let closed = shell.is_closed();
            (!closed)
                .then(|| inherited(shell, name))
                .unwrap_or_default()
        };
        for name in settings(self, b"SHELLOPTS").split(|&b| b == b':') {
            // A name that this shell does not have is not an error here.
            let _ = options::set_named(self, name, true, &mut Default::default());
        }
        for name in settings(self, b"BASHOPTS").split(|&b| b == b':') {
            let _ = toggles::set_named(self, name, true);
        }
        if self.variables.contains_key(&b"POSIXLY_CORRECT"[..]) {
            self.set_option(Opt::Posix as usize, true);
        }
        self.notice(b"BASH_COMPAT");
        let [host, system, whole] = machine();
        let version = VERSION.iter().map(|part| part.as_bytes().to_vec());
        let version = version.chain([whole.clone().into_bytes()]);
        let list = |list: Vec<Bytes>| Value::List((0..).zip(list).collect());
        let own = std::env::current_exe().ok();
        let own = own.map(|path| std::os::unix::ffi::OsStringExt::into_vec(path.into_os_string()));
        let own = if self.name.starts_with(b"/") {
            self.name.clone()
        } else {
            own.unwrap_or_else(|| self.program.name.into())
        };
        // The program that started this one can have left the word.
        self.last_word = self.value(b"_").unwrap_or_else(|| own.clone());
        // A folder that is gone is not one to go back to.
        let before = self.value(b"OLDPWD");
        if !before.is_some_and(|old| Path::new(OsStr::from_bytes(&old)).is_dir()) {
            let unset = Variable {
                export: true,
                ..Variable::default()
            };
            self.variables.insert(b"OLDPWD".to_vec(), unset);
        }
        let text = |text: &str| Value::Text(text.into());
        let level = inherited(self, b"SHLVL");
        let level = std::str::from_utf8(&level)
            .ok()
            .and_then(|n| n.parse::<i64>().ok());
        let mut level = level.map_or(1, |level| level.saturating_add(1).max(0));
        if level >= 1000 {
            let what = format!("warning: shell level ({level}) too high, resetting to 1");
            self.error(what.as_bytes());
            level = 1;
        }
        let plain = |value| Variable {
            value,
            ..Variable::default()
        };
        let fixed = |value| Variable {
            readonly: true,
            ..plain(value)
        };
        let number = |value: u32| Variable {
            integer: true,
            ..fixed(text(&value.to_string()))
        };
        let named = [
            ("BASH", plain(Value::Text(own))),
            ("BASH_VERSINFO", fixed(list(version.collect()))),
            ("BASH_VERSION", plain(text(RELEASE))),
            ("EUID", number(effective)),
            ("HOSTTYPE", plain(text(&host))),
            ("MACHTYPE", plain(text(&whole))),
            ("OPTERR", plain(text("1"))),
            ("OSTYPE", plain(text(&system))),
            ("PPID", number(sys::parent_id())),
            ("UID", number(real)),
        ];
        for (name, variable) in named {
            self.variables.insert(name.into(), variable);
        }
        let shown = Variable {
            export: true,
            ..plain(text(&level.to_string()))
        };
        self.variables.insert(b"SHLVL".to_vec(), shown);
        if !self.variables.contains_key(&b"COMP_WORDBREAKS"[..]) {
            self.set_default("COMP_WORDBREAKS", crate::complete::BREAKS);
        }
        if self.interactive && !self.variables.contains_key(&b"MAILCHECK"[..]) {
            self.set_default("MAILCHECK", b"60");
            self.variable(b"MAILCHECK").integer = true;
        }
        if !self.variables.contains_key(&b"HOSTNAME"[..]) {
            self.set_default("HOSTNAME", &crate::prompt::host_name());
        }
        if !self.variables.contains_key(&b"TERM"[..]) {
            self.set_default("TERM", b"dumb");
        }
        if !self.variables.contains_key(&b"SHELL"[..]) {
            let own = bu_sys::accounts::user_by_id(real).map(|user| user.shell);
            let own = own.filter(|shell| !shell.is_empty());
            self.set_default("SHELL", own.as_deref().unwrap_or(b"/bin/sh"));
        }
        let computed = [
            ("BASHOPTS", Own::BashOptions),
            ("BASHPID", Own::Process),
            ("BASH_ALIASES", Own::Aliases),
            ("BASH_ARGC", Own::ArgumentCounts),
            ("BASH_ARGV", Own::Arguments),
            ("BASH_ARGV0", Own::Argument0),
            ("BASH_CMDS", Own::Commands),
            ("BASH_COMMAND", Own::Command),
            ("BASH_LINENO", Own::CallLines),
            ("BASH_SOURCE", Own::Sources),
            ("BASH_SUBSHELL", Own::Subshell),
            ("DIRSTACK", Own::Directories),
            ("EPOCHREALTIME", Own::EpochRealTime),
            ("EPOCHSECONDS", Own::EpochSeconds),
            ("FUNCNAME", Own::Functions),
            ("HISTCMD", Own::HistoryNumber),
            ("GROUPS", Own::Groups),
            ("LINENO", Own::Line),
            ("PIPESTATUS", Own::Statuses),
            ("RANDOM", Own::Random),
            ("SECONDS", Own::Seconds),
            ("SHELLOPTS", Own::Options),
            ("SRANDOM", Own::StrongRandom),
            ("_", Own::LastWord),
        ];
        for (name, own) in computed {
            let old = self.variables.get(name.as_bytes());
            let list = name.starts_with("SHELLO") || name.starts_with("BASHO");
            let variable = Variable {
                export: list && old.is_some_and(|v| v.export),
                readonly: list,
                integer: matches!(
                    own,
                    Own::HistoryNumber
                        | Own::Process
                        | Own::Random
                        | Own::Seconds
                        | Own::StrongRandom
                ),
                own: Some(own),
                ..Variable::default()
            };
            self.variables.insert(name.into(), variable);
        }
    }

    /// Close the pipes to the coprocesses that have ended, and unset their
    /// variables. Those that are read-only stay, also where a coprocess could
    /// not have them, because a restricted shell counts on its own.
    pub fn drop_coprocesses(&mut self) {
        for own in std::mem::take(&mut self.coprocesses) {
            if self.jobs.runs(own.pid) {
                self.coprocesses.push(own);
                continue;
            }
            for fd in own.ends.into_iter().flatten() {
                sys::close(fd);
            }
            if !own.named {
                continue;
            }
            for name in [own.name.clone(), [&own.name[..], b"_PID"].concat()] {
                if self.variables.get(&name).is_some_and(|v| v.readonly) {
                    self.error_about(&name, "cannot unset: readonly variable");
                } else {
                    self.remove_variable(&name);
                }
            }
        }
    }

    /// The script closed a descriptor or gave it another file. If it was the
    /// end of a pipe to a coprocess, that has no number any more.
    pub fn forget_end(&mut self, fd: i32) {
        let mut found = None;
        for own in &mut self.coprocesses {
            for (end, index) in own.ends.iter_mut().zip(0..) {
                if *end == Some(fd) {
                    *end = None;
                    found = own.named.then(|| (own.name.clone(), index));
                }
            }
        }
        let Some((name, index)) = found.filter(|(name, _)| self.can_change(name)) else {
            return;
        };
        let variable = self.variables.get_mut(&name);
        if let Some(Value::List(list)) = variable.map(|variable| &mut variable.value) {
            list.insert(index, b"-1".to_vec());
        }
    }

    /// Run a command beside the shell, with a pipe to it and one from it.
    pub fn coprocess(&mut self, given: &[u8], body: &Rc<Command>) -> Flow {
        self.poll_jobs();
        self.drop_coprocesses();
        // A name reference stands for the variable that it is to.
        let (name, element) = self.follow(given);
        let name = &name[..];
        let (from, output) = self.pipe()?;
        let (input, to) = self.pipe()?;
        let mut job = self.new_job(self.text.clone());
        match self.spawn(Some((&mut job, false)))? {
            Fork::Child => {
                self.leave_coprocesses();
                drop((from, to));
                let _ = sys::replace(input.as_raw_fd(), 0);
                let _ = sys::replace(output.as_raw_fd(), 1);
                drop((input, output));
                self.finish_child(|shell| shell.command(body, true));
            }
            Fork::Parent(pid) => job.join(pid),
        }
        self.finish_background(job);
        let refused = element.is_some()
            || name != given && self.variables.get(name).is_some_and(|v| v.readonly);
        for own in self
            .coprocesses
            .iter_mut()
            .filter(|own| !refused && own.name == name)
        {
            own.named = false;
        }
        let pid = self.background.unwrap_or(0);
        let ends = [from, to].map(|end| sys::duplicate(end.as_raw_fd(), sys::FIRST_COPY));
        self.coprocesses.push(Coprocess {
            name: name.to_vec(),
            named: !refused,
            pid,
            ends: [&ends[0], &ends[1]].map(|end| end.as_ref().ok().copied()),
        });
        let mut items = Vec::new();
        for end in ends {
            match end {
                Ok(fd) => {
                    items.push(Item {
                        subscript: None,
                        append: false,
                        value: fd.to_string().into(),
                    });
                }
                Err(error) => {
                    self.error_about(b"coproc", &file_error(&error));
                    self.status = 1;
                    return Ok(());
                }
            }
        }
        // The coprocess runs, also where a variable cannot name it.
        let number = [name, b"_PID"].concat();
        if let Some(subscript) = element {
            let element = [b"`", name, b"[", &subscript, b"]'"].concat();
            self.error_about(&element, "not a valid identifier");
        } else if refused {
            self.error_about(given, "readonly variable");
        } else if self.can_change(name) {
            self.put_array(name, items, false)?;
            if self.can_change(&number) {
                self.assign(&number, pid.to_string().into())?;
            }
        }
        self.status = 0;
        Ok(())
    }
}

/// `let`: evaluate each operand.
pub fn let_(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let words = crate::builtins::operands(args);
    if words.len() == 1 {
        shell.error(b"let: expression expected");
        return Ok(1);
    }
    let mut last = 0;
    for word in &words[1..] {
        // An error here is the status of `let`, also for `set -e`.
        let excused = std::mem::replace(&mut shell.excused, true);
        let result = arith::evaluate(word, shell);
        shell.excused = excused;
        match result {
            Ok(value) => last = value,
            Err(message) if message.ends_with(arith::UNBOUND) => {
                return Err(shell.arithmetic_error(&message, b""));
            }
            Err(message) if message.is_empty() => {
                if let Some(unwind) = shell.failed_part.take() {
                    return Err(unwind);
                }
                shell.pass_error()?;
                return Ok(1);
            }
            Err(message) => {
                shell.error(&[b"let: ", &message[..]].concat());
                return Ok(1);
            }
        }
    }
    Ok((last == 0).into())
}

/// `builtin`: run a built-in, also if a function has its name.
pub fn builtin(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let words = crate::builtins::operands(args);
    if words.len() == 1 {
        return Ok(0);
    }
    if let Some(option) = words[1].strip_prefix(b"-").filter(|rest| !rest.is_empty()) {
        let reason = [&b"builtin: -"[..], &option[..1], b": invalid option"].concat();
        shell.error(&reason);
        return Ok(usage(shell, "builtin", "[shell-builtin [arg ...]]"));
    }
    shell.run_words(words[1..].to_vec(), &[], &[], Lookup::Builtins, false)?;
    Ok(shell.status)
}

/// `enable`: turn built-ins on and off.
pub fn enable(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let synopsis = "[-a] [-dnps] [-f filename] [name ...]";
    let (letters, names) = match letters(shell, args, b"adfnps", synopsis) {
        Ok(found) => found,
        Err(status) => return Ok(status),
    };
    let has = |letter| letters.contains(&letter);
    if (has(b'f') || has(b'd') || !names.is_empty() && !has(b'n')) && shell.refuses(b"enable") {
        return Ok(1);
    }
    if has(b'f') {
        shell.error(b"enable: -f: cannot load a built-in from a file, which is not supported");
        return Ok(1);
    }
    let mut status = 0;
    if names.is_empty() {
        let mut text = String::new();
        for (name, special) in table() {
            let off = shell.disabled.contains(name.as_bytes());
            if (has(b'a') || off == has(b'n')) && (special || !has(b's')) {
                let start = if off { "enable -n" } else { "enable" };
                text += &format!("{start} {name}\n");
            }
        }
        return write_out(shell, b"enable", text.as_bytes());
    }
    for name in names {
        let reason = if all_known(name, shell).is_none() {
            "not a shell builtin"
        } else if has(b'd') {
            "not dynamically loaded"
        } else {
            if has(b'n') {
                shell.disabled.insert(name.clone());
            } else {
                shell.disabled.remove(name);
            }
            continue;
        };
        shell.error_about(&[b"enable: ", &name[..]].concat(), reason);
        status = 1;
    }
    Ok(status)
}

/// `caller`: where the function that runs was called.
pub fn caller(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let words = crate::builtins::operands(args);
    let depth = match words.get(1) {
        None => None,
        Some(word) => match crate::builtins::number(word).and_then(|n| usize::try_from(n).ok()) {
            Some(depth) => Some(depth),
            None => {
                shell.error_about(&[b"caller: ", &word[..]].concat(), "invalid number");
                return Ok(usage(shell, "caller", "[expr]"));
            }
        },
    };
    let (lines, files) = (shell.call_lines(), shell.call_sources());
    let level = depth.unwrap_or(0);
    let Some(line) = lines.get(level) else {
        return Ok(1);
    };
    let file = files.get(level + 1);
    let text = match depth {
        None => {
            let file = file.map_or(&b"NULL"[..], |file| &file[..]);
            [&line[..], b" ", file, b"\n"].concat()
        }
        Some(level) => {
            let names = shell.all_call_names();
            let (Some(name), Some(file)) = (names.get(level + 1), file) else {
                return Ok(1);
            };
            [line, &b" "[..], name, b" ", file, b"\n"].concat()
        }
    };
    write_out(shell, b"caller", &text)
}

/// `mapfile` and `readarray`: read lines into an array.
pub fn mapfile(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const SYNOPSIS: &str = "[-d delim] [-n count] [-O origin] [-s count] [-t] [-u fd] \
                            [-C callback] [-c quantum] [array]";
    let command = String::from_utf8_lossy(&args[0]).into_owned();
    let (mut delimiter, mut strips, mut callback, mut from) = (b'\n', false, None, None);
    let (mut most, mut origin, mut skipped, mut quantum) = (0, None, 0, 5000);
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
            if letter == b't' {
                strips = true;
                continue;
            }
            if !b"dnOsuCc".contains(&letter) {
                let reason = [&b": -"[..], &[letter], b": invalid option"].concat();
                shell.error(&[command.as_bytes(), &reason].concat());
                return Ok(usage(shell, &command, SYNOPSIS));
            }
            let value = if !group.is_empty() {
                std::mem::take(&mut group)
            } else if let Some((value, after)) = rest.split_first() {
                rest = after;
                &value[..]
            } else {
                let reason = [&b": -"[..], &[letter], b": option requires an argument"].concat();
                shell.error(&[command.as_bytes(), &reason].concat());
                return Ok(usage(shell, &command, SYNOPSIS));
            };
            let number = std::str::from_utf8(value).ok();
            // The original has the same limit for each of them.
            let number = number.and_then(|n| n.trim().parse::<u32>().ok());
            let number = number.map(u64::from);
            let (valid, reason) = match letter {
                b'd' => {
                    delimiter = value.first().copied().unwrap_or(0);
                    (true, "")
                }
                b'C' => {
                    callback = Some(value);
                    (true, "")
                }
                b'n' => {
                    most = number.unwrap_or(0);
                    (number.is_some(), "invalid line count")
                }
                b's' => {
                    skipped = number.unwrap_or(0);
                    (number.is_some(), "invalid line count")
                }
                b'O' => {
                    origin = number;
                    (number.is_some(), "invalid array origin")
                }
                b'c' => {
                    quantum = number.unwrap_or(0);
                    (quantum > 0, "invalid callback quantum")
                }
                _ => {
                    from = number;
                    (number.is_some(), "invalid file descriptor specification")
                }
            };
            if !valid {
                let subject = [command.as_bytes(), b": ", value].concat();
                shell.error_about(&subject, reason);
                return Ok(1);
            }
        }
    }
    let name = rest.first().map_or(&b"MAPFILE"[..], |name| name);
    if !crate::parser::is_name(name) {
        shell.check_name(&command, name);
        return Ok(1);
    }
    let name = shell.follow(name).0;
    if shell.is_map(&name) {
        let subject = [command.as_bytes(), b": ", &name].concat();
        shell.error_about(&subject, "not an indexed array");
        return Ok(1);
    }
    if !shell.can_change(&name) {
        shell.pass_error()?;
        return Ok(1);
    }
    if let Some(from) = from {
        if !shell.take_number(&command, from) {
            return Ok(1);
        }
    }
    let variable = shell.variable(&name);
    variable.make_array(false);
    variable.reference = false;
    variable.bare = false;
    if origin.is_none() {
        variable.value = Value::List(Default::default());
    }
    let mut index = origin.unwrap_or(0);
    // A callback runs commands that can read the same input.
    let whole = most == 0 && callback.is_none();
    let mut buffer = Lines::new(whole);
    let mut taken = 0;
    loop {
        if most > 0 && taken == most {
            break;
        }
        let line = match buffer.next(shell, delimiter) {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                if shell.reads_on()? {
                    continue;
                }
                return Ok(128 + shell.traps.interrupting().unwrap_or(0));
            }
            Err(error) => {
                shell.error_about(
                    &[command.as_bytes(), b": read error"].concat(),
                    &file_error(&error),
                );
                return Ok(1);
            }
        };
        if skipped > 0 {
            skipped -= 1;
            continue;
        }
        taken += 1;
        let mut line = line;
        if strips && line.last() == Some(&delimiter) {
            line.pop();
        }
        // A variable has no NUL.
        if line.contains(&0) {
            let end = line.iter().position(|&b| b == 0);
            line.truncate(end.unwrap_or_default());
        }
        if let Some(callback) = callback.filter(|_| taken % quantum == 0) {
            let place = format!(" {index} ");
            let line = quote::always(&line, shell.charset());
            let text = [callback, place.as_bytes(), &line].concat();
            let own = shell.line.max(1);
            match shell.run(&mut crate::input::Input::text(text, own), "eval") {
                Ok(()) | Err(Unwind::Abort) => {}
                Err(unwind) => return Err(unwind),
            }
        }
        let variable = shell.variable(&name);
        if variable.integer || variable.letters.is_some() {
            if variable.integer {
                let number = shell.evaluate_text(&line, command.as_bytes())?;
                line = number.to_string().into();
            }
            let place = Place {
                name: name.clone(),
                key: Some(Key::Index(index)),
            };
            shell.put(&place, line, false)?;
        } else if let Value::List(list) = &mut variable.value {
            list.insert(index, line);
        }
        index += 1;
    }
    Ok(0)
}

/// The lines of the standard input. What they are not asked for stays there,
/// unless they are to have all of it.
struct Lines {
    whole: bool,
    /// What was read, and where the part starts that no line has yet.
    text: Bytes,
    start: usize,
    /// A line whose end was not read yet.
    line: Bytes,
    ended: bool,
}

impl Lines {
    fn new(whole: bool) -> Self {
        Self {
            whole,
            text: Vec::new(),
            start: 0,
            line: Vec::new(),
            ended: false,
        }
    }

    fn next(&mut self, shell: &Shell, delimiter: u8) -> io::Result<Option<Bytes>> {
        let stops = || shell.traps.interrupting().is_some();
        if !self.whole {
            let (line, end) = read_part(delimiter, usize::MAX, None, None, stops)?;
            self.line.extend(line);
            if end == End::Signal {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let line = std::mem::take(&mut self.line);
            return Ok((end == End::Delimiter || !line.is_empty()).then_some(line));
        }
        loop {
            let rest = &mut &self.text[self.start..];
            self.start += rest.read_until(delimiter, &mut self.line)?;
            if self.ended || self.line.last() == Some(&delimiter) {
                let line = std::mem::take(&mut self.line);
                return Ok((!line.is_empty()).then_some(line));
            }
            self.start = 0;
            self.text.resize(1 << 16, 0);
            let read = loop {
                match sys::read(0, &mut self.text) {
                    Err(error) if error.kind() == io::ErrorKind::Interrupted && !stops() => {}
                    result => break result,
                }
            };
            self.text.truncate(*read.as_ref().unwrap_or(&0));
            let count = read?;
            self.ended = count == 0;
        }
    }
}

/// `type` as bash has it.
pub fn type_(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (options, names) = match letters(shell, args, b"afptP", "[-afptP] name [name ...]") {
        Ok(found) => found,
        Err(status) => return Ok(status),
    };
    let has = |letter| options.contains(&letter);
    let mut status = 0;
    for name in names {
        let functions = !has(b'f') && !has(b'P');
        let mut meanings = shell.meanings(name, functions, has(b'a'));
        if has(b'P') {
            meanings.retain(|meaning| matches!(meaning, Meaning::File(_) | Meaning::Hashed(_)));
        }
        if has(b'a') {
            meanings.retain(|meaning| !matches!(meaning, Meaning::Hashed(_)));
        }
        if !has(b'a') {
            meanings.truncate(1);
        }
        if meanings.is_empty() {
            if !has(b't') && !has(b'p') && !has(b'P') {
                shell.error_about(&[b"type: ", &name[..]].concat(), "not found");
            }
            status = 1;
            continue;
        }
        let mut text = Vec::new();
        for meaning in meanings {
            if has(b't') {
                text.extend(meaning.kind().as_bytes());
                text.push(b'\n');
            } else if has(b'p') || has(b'P') {
                if let Meaning::File(path) | Meaning::Hashed(path) = meaning {
                    text.extend([&path[..], b"\n"].concat());
                }
            } else {
                text.extend(shell.told(name, &meaning));
            }
        }
        status = write_out(shell, b"type", &text)?.max(status);
    }
    Ok(status)
}

/// What a command name can be.
pub enum Meaning {
    Alias(Bytes),
    Keyword,
    Function,
    Builtin,
    /// A built-in that POSIX calls special, which comes before functions.
    Special,
    Hashed(Bytes),
    File(Bytes),
}

impl Meaning {
    fn kind(&self) -> &'static str {
        match self {
            Self::Alias(_) => "alias",
            Self::Keyword => "keyword",
            Self::Function => "function",
            Self::Builtin | Self::Special => "builtin",
            Self::Hashed(_) | Self::File(_) => "file",
        }
    }
}

impl Shell {
    /// Every meaning of a command name, the one that counts first.
    fn meanings(&mut self, name: &[u8], functions: bool, all: bool) -> Vec<Meaning> {
        use crate::{exec, input::Host};
        let mut list = Vec::new();
        list.extend(self.alias(name).map(Meaning::Alias));
        if crate::parser::is_keyword(name, true) {
            list.push(Meaning::Keyword);
        }
        let builtin = crate::builtins::known(name, self);
        let special = builtin.is_some_and(|b| b.special) && !self.lenient();
        list.extend(special.then_some(Meaning::Special));
        if functions && self.functions.contains_key(name) {
            list.push(Meaning::Function);
        }
        if builtin.is_some() && !special {
            list.push(Meaning::Builtin);
        }
        let hashed = self.remembered(name);
        let hashed = hashed.filter(|_| self.option(Opt::HashAll));
        list.extend(hashed.map(Meaning::Hashed));
        if name.contains(&b'/') {
            if exec::is_executable(name) {
                list.push(Meaning::File(name.to_vec()));
            }
            return list;
        }
        let path = self.value(b"PATH").unwrap_or_default();
        if !name.is_empty() {
            let mut found = self.commands_in(name, &path);
            if path.is_empty() {
                // The one here, with its folder. `-a` looks only into `PATH`.
                found.retain(|_| !all);
                let here = crate::directory::logical(self);
                if let (Some(path), Ok(here)) = (found.first_mut(), here) {
                    let slash: &[u8] = if here.ends_with(b"/") { b"" } else { b"/" };
                    *path = [&here[..], slash, name].concat();
                }
            }
            // Without `-a`, a file that cannot run counts when none can.
            if found.is_empty() && !path.is_empty() && !all && !self.option(Opt::Posix) {
                if let exec::Found::Denied(path) = self.search_path(name, &path) {
                    found.push(path);
                }
            }
            list.extend(found.into_iter().map(Meaning::File));
        }
        list
    }

    /// A line that says what a name is.
    fn told(&self, name: &[u8], meaning: &Meaning) -> Bytes {
        let says = |text: &[u8]| [name, b" is ", text, b"\n"].concat();
        match meaning {
            Meaning::Alias(value) => says(&[b"aliased to `", &value[..], b"'"].concat()),
            Meaning::Keyword => says(b"a shell keyword"),
            Meaning::Function => [says(b"a function"), self.function_text(name)].concat(),
            Meaning::Builtin => says(b"a shell builtin"),
            Meaning::Special => says(b"a special shell builtin"),
            Meaning::Hashed(path) => says(&[b"hashed (", &path[..], b")"].concat()),
            Meaning::File(path) => says(path),
        }
    }

    /// Read from another descriptor until the end of the command.
    pub fn take_number(&mut self, command: &str, from: u64) -> bool {
        let number = i32::try_from(from).unwrap_or(i32::MAX);
        if let Err(error) = sys::access(number) {
            let subject = format!("{command}: {from}: invalid file descriptor");
            self.error_about(subject.as_bytes(), &file_error(&error));
            return false;
        }
        self.duplicate(0, number.to_string().as_bytes())
    }
}

/// `hash` as bash has it.
pub fn hash(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const SYNOPSIS: &str = "[-lr] [-p pathname] [-dt] [name ...]";
    let mut path = None;
    let mut words = args.to_vec();
    // The value of -p is the word after it.
    let options = |word: &Bytes| word.starts_with(b"-") && word.len() > 1 && word != b"--";
    let count = words[1..].iter().take_while(|word| options(word)).count();
    if let Some(place) = (1..=count).find(|&i| words[i].ends_with(b"p")) {
        if place + 1 >= words.len() {
            shell.error(b"hash: -p: option requires an argument");
            return Ok(usage(shell, "hash", SYNOPSIS));
        }
        path = Some(words.remove(place + 1));
    }
    let (options, names) = match letters(shell, &words, b"dlprt", SYNOPSIS) {
        Ok(found) => found,
        Err(status) => return Ok(status),
    };
    let has = |letter| options.contains(&letter);
    if !shell.option(Opt::HashAll) {
        shell.error(b"hash: hashing disabled");
        return Ok(1);
    }
    if has(b'r') {
        shell.hashed.clear();
    }
    if let Some(path) = path {
        if path.contains(&b'/') && shell.refuses(&[b"hash: ", &path[..]].concat()) {
            return Ok(1);
        }
        if Path::new(OsStr::from_bytes(&path)).is_dir() {
            shell.error_about(&[b"hash: ", &path[..]].concat(), "Is a directory");
            return Ok(1);
        }
        for name in names {
            shell.hashed.insert(name.clone(), (path.clone(), 0));
        }
        return Ok(0);
    }
    let reusable =
        |name: &[u8], path: &[u8]| [b"builtin hash -p ", path, b" ", name, b"\n"].concat();
    if names.is_empty() && !has(b'r') {
        if has(b'd') || has(b't') {
            let letter = if has(b'd') { "-d" } else { "-t" };
            let subject = format!("hash: {letter}");
            shell.error_about(subject.as_bytes(), "option requires an argument");
            return Ok(1);
        }
        if shell.hashed.is_empty() {
            if shell.option(Opt::Posix) || has(b'l') && !shell.acts_as(50) {
                return Ok(0);
            }
            return write_out(shell, b"hash", b"hash: hash table empty\n");
        }
        let mut text = Vec::new();
        if !has(b'l') {
            text.extend(b"hits\tcommand\n");
        }
        for (name, (path, uses)) in &shell.hashed {
            if has(b'l') {
                text.extend(reusable(name, path));
            } else {
                text.extend([format!("{uses:4}\t").as_bytes(), path, b"\n"].concat());
            }
        }
        return write_out(shell, b"hash", &text);
    }
    let mut status = 0;
    let mut text = Vec::new();
    for name in names {
        let missing = |shell: &Shell| {
            shell.error_about(&[b"hash: ", &name[..]].concat(), "not found");
            1
        };
        if has(b'd') {
            if shell.hashed.remove(name).is_none() {
                status = missing(shell);
            }
        } else if has(b't') {
            let path = shell.remembered(name);
            if let Some((_, uses)) = shell.hashed.get_mut(name) {
                *uses += 1;
            }
            match path {
                Some(path) if has(b'l') => text.extend(reusable(name, &path)),
                Some(path) if names.len() > 1 => {
                    text.extend([&name[..], b"\t", &path, b"\n"].concat());
                }
                Some(path) => text.extend([&path[..], b"\n"].concat()),
                None => {
                    write_first(shell, b"hash", &mut text)?;
                    status = missing(shell);
                }
            }
        } else if !name.contains(&b'/')
            && crate::builtins::known(name, shell).is_none()
            && !shell.functions.contains_key(name)
        {
            shell.hashed.remove(name);
            if let crate::exec::Found::Path(path) = shell.look_up(name) {
                // Without a `PATH` only this remembers one.
                shell.hashed.entry(name.clone()).or_insert((path, 0)).1 = 0;
            } else {
                status = missing(shell);
            }
        }
    }
    Ok(write_out(shell, b"hash", &text)?.max(status))
}

/// `[` and `test` as bash has them, with its own operators.
pub fn test(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let mut words: Vec<&[u8]> = args[1..].iter().map(Vec::as_slice).collect();
    let name = String::from_utf8_lossy(&args[0]).into_owned();
    if name == "[" && words.pop() != Some(b"]") {
        shell.error(b"[: missing `]'");
        return Ok(TROUBLE.into());
    }
    // Only blanks can follow a number, as in the other places that take one.
    let compares = |word: &[u8]| {
        let operators = [b"-eq", b"-ne", b"-lt", b"-le", b"-gt", b"-ge"];
        operators.iter().any(|operator| word == *operator)
    };
    let loose = |word: &&&[u8]| number(word).is_none() && number(word.trim_ascii_end()).is_some();
    let mut compared = words.windows(3).filter(|words| compares(words[1]));
    if let Some(word) = compared.find_map(|words| [&words[0], &words[2]].into_iter().find(loose)) {
        let wrong = Wrong::Integer(word.to_vec());
        shell.error_about(name.as_bytes(), &told(&wrong, name == "["));
        return Ok(TROUBLE.into());
    }
    let mut unwind = None;
    let mut own = |operator: &[u8], word: &[u8]| match operator {
        b"-v" => match shell.has_value(word) {
            Ok(set) => Some(set),
            Err(error) => {
                unwind.get_or_insert(error);
                Some(false)
            }
        },
        b"-R" | b"-o" | b"-a" | b"-t" => Some(shell.unary(operator[1], word)),
        _ => None,
    };
    let result = test_expr::decide(&words, &mut own);
    if let Some(unwind) = unwind {
        return Err(unwind);
    }
    match result {
        Ok(value) => Ok((!value).into()),
        Err(wrong) => {
            shell.error_about(name.as_bytes(), &told(&wrong, name == "["));
            Ok(TROUBLE.into())
        }
    }
}

/// What bash says about an expression that is not one.
fn told(wrong: &Wrong, bracket: bool) -> String {
    let (word, reason) = match wrong {
        Wrong::Ends(_) => return "argument expected".into(),
        Wrong::Two(word, _) | Wrong::Unary(word) => (word, "unary operator expected"),
        Wrong::Binary(word) => (word, "binary operator expected"),
        Wrong::Integer(word) => (word, "integer expression expected"),
        Wrong::Extra(_) => return "too many arguments".into(),
        Wrong::Close(Some(word)) => {
            let word = String::from_utf8_lossy(word);
            return format!("`)' expected, found {word}");
        }
        Wrong::Close(None) if bracket => return "`)' expected, found ]".into(),
        Wrong::Close(None) => return "`)' expected".into(),
        Wrong::Length(_) | Wrong::Depth => return wrong.to_string(),
    };
    format!("{}: {reason}", String::from_utf8_lossy(word))
}
