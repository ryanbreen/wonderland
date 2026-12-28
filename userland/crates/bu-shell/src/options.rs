//! Option settings, for `set` and for the shell's own command line.
use crate::{
    ast::Bytes,
    builtins::{failed, write_out},
    history::Stage,
    shell::{Flow, Opt, Options, Shell, Strings, Variable, IGNORED_ENDS, OPTIONS},
    toggles::{self, Toggle},
};
use bu_diag::TROUBLE;

const SYNOPSIS: &str = "[-abCefhmnuvx] [-o option-name] [--] [arg ...]";
const BASH_SYNOPSIS: &str = "[-abefhkmnptuvxBCEHPT] [-o option-name] [--] [-] [arg ...]";

/// What the options said besides their settings.
#[derive(Default)]
pub struct Parsed {
    /// The number of words that were options.
    pub used: usize,
    /// `--` was among them, so even no operands replace the parameters.
    pub ended: bool,
    /// `-o` or `+o` without a name asks for a list.
    pub list: Option<bool>,
    /// `-O` or `+O` without a name.
    pub toggles: Option<bool>,
    /// The options that went off.
    pub off: Vec<usize>,
    /// Letters only the command line has: `c`, `i`, `l`, and `s`.
    pub invocation: Bytes,
    /// The last setting of job control, which then starts or stops.
    pub monitor: Option<bool>,
}

/// Apply option words. An error is a message without the shell's name.
pub fn parse(shell: &mut Shell, words: &[Bytes], known: &[u8]) -> Result<Parsed, Bytes> {
    let mut parsed = Parsed::default();
    while let Some(word) = words.get(parsed.used) {
        let (on, letters) = match word.split_first() {
            Some((b'-', letters)) => (true, letters),
            Some((b'+', letters)) => (false, letters),
            _ => break,
        };
        if letters.is_empty() && on {
            // A lone hyphen also ends the options, and stops tracing.
            parsed.used += 1;
            if known.is_empty() {
                shell.set_option(Opt::Verbose as usize, false);
                shell.set_option(Opt::XTrace as usize, false);
            }
            break;
        }
        if letters.is_empty() {
            break;
        }
        parsed.used += 1;
        if word == b"--" {
            parsed.ended = true;
            break;
        }
        for &letter in letters {
            if letter == b'o' {
                let Some(name) = words.get(parsed.used) else {
                    parsed.list = Some(on);
                    continue;
                };
                parsed.used += 1;
                set_named(shell, name, on, &mut parsed)?;
            } else if letter == b'O' && shell.bash && known.contains(&letter) {
                let Some(name) = words.get(parsed.used) else {
                    parsed.toggles = Some(on);
                    continue;
                };
                parsed.used += 1;
                toggles::set_named(shell, name, on)?;
            } else if letter == b'D' && shell.bash && on && !known.is_empty() {
                list_strings(shell, Strings::Plain);
            } else if letter == b'r' && shell.bash && (on || !shell.restricted) {
                // One that starts waits until its startup files have run.
                if on && known.is_empty() {
                    shell.restrict();
                } else if on {
                    shell.toggles.set(Toggle::Restricted, true);
                }
            } else if known.contains(&letter) {
                if on || letter != b'c' {
                    parsed.invocation.push(letter);
                }
            } else {
                let index = shell
                    .known_options()
                    .iter()
                    .position(|(own, _)| *own == letter && letter != 0);
                let Some(index) = index else {
                    let sign = &word[..1];
                    return Err([sign, &[letter], b": invalid option"].concat());
                };
                change(shell, index, on, &mut parsed)?;
            }
        }
    }
    Ok(parsed)
}

/// Only list the strings for translations, and run nothing.
pub fn list_strings(shell: &mut Shell, how: Strings) {
    if shell.strings != Some(Strings::Catalog) {
        shell.strings = Some(how);
    }
}

/// The names of the options that are on, for `SHELLOPTS`.
pub fn option_names(shell: &Shell) -> Bytes {
    let options = shell.known_options().iter().enumerate();
    let on = options.filter(|(index, _)| shell.is_set(*index));
    let mut names: Vec<_> = on.map(|(_, (_, name))| *name).collect();
    names.sort_unstable();
    names.join(":").into()
}

fn index_of(shell: &Shell, name: &[u8]) -> Option<usize> {
    let mut options = shell.known_options().iter();
    options.position(|(_, own)| own.as_bytes() == name)
}

pub fn set_named(
    shell: &mut Shell,
    name: &[u8],
    on: bool,
    parsed: &mut Parsed,
) -> Result<(), Bytes> {
    let Some(index) = index_of(shell, name) else {
        return Err([name, b": invalid option name"].concat());
    };
    change(shell, index, on, parsed)
}

/// Turn POSIX mode on or off, and the variable that stands for it.
pub fn set_posix(shell: &mut Shell, on: bool) {
    if on {
        let variable = shell.variables.entry(b"POSIXLY_CORRECT".to_vec());
        variable.or_insert_with(|| Variable::new(b"y".to_vec()));
    } else {
        shell.variables.remove(&b"POSIXLY_CORRECT"[..]);
    }
    turn_posix(shell, on);
}

/// Follow the variable that stands for POSIX mode.
pub fn turn_posix(shell: &mut Shell, on: bool) {
    shell.set_option(Opt::Posix as usize, on);
    let toggles = &mut shell.toggles;
    toggles.set(Toggle::ExpandAliases, on || shell.interactive);
    toggles.set(Toggle::ShiftVerbose, on);
    if on {
        // It stays when POSIX mode ends.
        toggles.set(Toggle::InheritErrExit, true);
    }
}

fn change(shell: &mut Shell, index: usize, on: bool, parsed: &mut Parsed) -> Result<(), Bytes> {
    if index == Opt::Privileged as usize && !on {
        // A privilege that `-p` kept ends with it.
        crate::drop_privilege().map_err(|error| Bytes::from(bu_diag::file_error(&error)))?;
    }
    if !on {
        parsed.off.push(index);
    } else if index == Opt::Vi as usize {
        parsed.off.push(Opt::Emacs as usize);
    }
    if index == Opt::Monitor as usize {
        parsed.monitor = Some(on);
        shell.jobs.quiet = shell.bash && !on && !shell.starting;
    }
    if index == Opt::Posix as usize {
        set_posix(shell, on);
    }
    if shell.bash && index == Opt::IgnoreEof as usize {
        if on {
            let value = Variable::new(b"10".to_vec());
            shell.variables.insert(IGNORED_ENDS.to_vec(), value);
        } else {
            shell.variables.remove(IGNORED_ENDS);
        }
    }
    if index == Opt::Vi as usize || index == Opt::Emacs as usize {
        shell.choose_mode(index == Opt::Vi as usize, on);
    } else if index == Opt::Comments as usize {
        shell.toggles.set(Toggle::Comments, on);
    }
    // An interactive shell that ran no commands could not be left.
    if index != Opt::NoExec as usize || !shell.interactive {
        shell.set_option(index, on);
    }
    if on && index == Opt::History as usize && shell.bash {
        shell.past.keeps = true;
        // There is no name for the file yet.
        if shell.past.stage != Stage::Options {
            shell.load_history();
        }
    }
    Ok(())
}

/// Start or stop job control if an option of `set` asked for that.
fn control(shell: &mut Shell, parsed: &Parsed) -> bool {
    match parsed.monitor {
        Some(false) => shell.stop_control(),
        Some(true) if !shell.start_control() => {
            shell.set_option(Opt::Monitor as usize, false);
            shell.error(b"set: no terminal for job control");
            return false;
        }
        _ => {}
    }
    true
}

/// One setting, as a row of the table or as the command that restores it.
fn line(name: &str, on: bool, table: bool) -> String {
    if table {
        format!("{name:<15}\t{}\n", if on { "on" } else { "off" })
    } else {
        format!("set {}o {name}\n", if on { '-' } else { '+' })
    }
}

/// `shopt -o`, which has the options of `set` for its own.
pub fn shopt(shell: &mut Shell, names: &[Bytes], how: &Shown) -> Flow<i32> {
    let mut status = 0;
    let mut text = String::new();
    let change = how.set || how.unset;
    if names.is_empty() {
        for (name, on) in settings(shell) {
            if !(how.set && !on || how.unset && on) {
                text += &line(name, on, !how.print);
            }
        }
    }
    for name in names {
        let mut parsed = Parsed::default();
        let result = match index_of(shell, name) {
            None => Err([name, &b": invalid option name"[..]].concat()),
            Some(_) if change => set_named(shell, name, how.set, &mut parsed),
            Some(index) => {
                let on = shell.is_set(index);
                text += &line(OPTIONS[index].1, on, !how.print);
                status |= i32::from(!on);
                Ok(())
            }
        };
        match result {
            Ok(()) => status |= i32::from(!control(shell, &parsed)),
            Err(message) => {
                shell.error(&[b"shopt: ", &message[..]].concat());
                status = 1;
            }
        }
    }
    if how.quiet {
        return Ok(status);
    }
    Ok(write_out(shell, b"shopt", text.as_bytes())?.max(status))
}

/// The letters of `shopt` that say what to do with the names.
pub struct Shown {
    pub set: bool,
    pub unset: bool,
    pub print: bool,
    pub quiet: bool,
}

/// The assignment that gives a variable its value, as a line, or nothing if
/// it has none.
pub fn assignment_line(shell: &Shell, name: &[u8]) -> Option<Bytes> {
    let charset = shell.charset();
    let variable = shell.variables.get(name)?;
    let (array, value) = if variable.reference {
        (None, variable.text().cloned())
    } else {
        let array = shell.with_variable(name, |v| v.is_array().then(|| v.written(charset)));
        let array = array.filter(|_| shell.bash);
        (array.flatten(), shell.value(name))
    };
    let value = match array {
        Some(list) => list?,
        None => {
            let value = value?;
            if value.is_empty() {
                value
            } else {
                shell.quoted(&value)
            }
        }
    };
    Some([name, b"=", &value, b"\n"].concat())
}

/// `set` without operands: every variable, and in bash every function.
pub fn list_all(shell: &mut Shell, command: &str) -> Flow<i32> {
    let given = shell.given.command;
    let text = shell.without_given(given, |shell| assignment_lines(shell));
    write_out(shell, command.as_bytes(), &text)
}

fn assignment_lines(shell: &Shell) -> Bytes {
    let mut names: Vec<_> = shell.names().cloned().collect();
    names.sort_unstable();
    let mut text = Vec::new();
    for name in names {
        text.extend(assignment_line(shell, &name).unwrap_or_default());
    }
    if shell.lenient() {
        let mut names: Vec<_> = shell.functions.keys().cloned().collect();
        names.sort_unstable();
        for name in names {
            text.extend(shell.function_text(&name));
        }
    }
    text
}

/// Refuse a letter that `set` does not know, before any other counts.
fn check_letters(shell: &Shell, words: &[Bytes]) -> Result<(), Bytes> {
    let known = |letter: u8| {
        letter == b'o'
            || letter == b'r' && shell.bash
            || letter != 0 && shell.known_options().iter().any(|(own, _)| *own == letter)
    };
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let letters = match word.split_first() {
            Some((b'-' | b'+', letters)) if !letters.is_empty() && word != b"--" => letters,
            _ => break,
        };
        if let Some(letter) = letters.iter().find(|&&letter| !known(letter)) {
            return Err([&word[..1], &[*letter], b": invalid option"].concat());
        }
        for _ in letters.iter().filter(|&&letter| letter == b'o') {
            words.next();
        }
    }
    Ok(())
}

pub fn set(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    if args.len() == 1 {
        return list_all(shell, "set");
    }
    let checked = check_letters(shell, &args[1..]);
    let parsed = match checked.and_then(|()| parse(shell, &args[1..], b"")) {
        Ok(parsed) => parsed,
        Err(message) => {
            shell.error(&[b"set: ", &message[..]].concat());
            if message.ends_with(b": invalid option") {
                let synopsis = if shell.bash { BASH_SYNOPSIS } else { SYNOPSIS };
                shell.error_text(format!("set: usage: set {synopsis}\n").as_bytes());
                let kept = shell.restricted && message.starts_with(b"+r");
                return failed(shell, if kept { 1 } else { TROUBLE });
            }
            return failed(shell, TROUBLE);
        }
    };
    if !control(shell, &parsed) {
        return Ok(1);
    }
    let rest = &args[1 + parsed.used..];
    if parsed.ended || !rest.is_empty() {
        shell.parameters = rest.to_vec().into();
        shell.replaced = true;
    }
    match parsed.list {
        Some(table) => list(shell, table),
        None => Ok(0),
    }
}

/// Go back to earlier settings. Job control starts or stops with its own.
pub fn restore(shell: &mut Shell, options: Options) {
    let control = options[Opt::Monitor as usize];
    let changed = shell.option(Opt::Monitor) != control;
    shell.options = options;
    if changed && !control {
        shell.stop_control();
    } else if changed && !shell.start_control() {
        shell.set_option(Opt::Monitor as usize, false);
    }
}

fn settings(shell: &Shell) -> Vec<(&'static str, bool)> {
    let options = shell.known_options().iter().enumerate();
    let mut settings: Vec<_> = options
        .map(|(index, (_, name))| (*name, shell.is_set(index)))
        .collect();
    settings.sort_unstable();
    settings
}

/// List the settings as a table, or as commands that restore them.
pub fn list(shell: &mut Shell, table: bool) -> Flow<i32> {
    let lines = settings(shell).into_iter();
    let text: String = lines.map(|(name, on)| line(name, on, table)).collect();
    write_out(shell, b"set", text.as_bytes())
}
