//! The language of dash, the shell that is `/bin/sh` on Debian. The parser, the
//! expressions, and the built-in commands are its own, and the engine below
//! them is that of the other shells. What it does follows Debian's dash,
//! observed as a black box.
use crate::{
    ast::{Bytes, Target},
    edit,
    input::Input,
    parser::SyntaxError,
    script::Script,
    shell::{Flow, Opt, Shell, Unwind},
    traps::Session,
};
use bu_diag::file_error;
use bu_sys::shell::wait_again;
use std::{
    borrow::Cow, collections::VecDeque, ffi::OsStr, io, os::unix::ffi::OsStrExt, path::Path,
    time::Instant,
};

pub mod arith;
pub mod builtins;
mod format;
pub mod jobs;
pub mod options;
pub mod parser;
mod test;
pub mod text;

/// The status of a wrong use, of a redirection that fails, and of the errors
/// that end a script.
const ERROR: i32 = 2;

/// The number of the error about a closed descriptor.
const EBADF: i32 = 9;

/// How many functions can run inside each other, and what the next one says.
pub const MOST_CALLS: usize = 1000;
pub const TOO_DEEP: &[u8] = b"Maximum function recursion depth (1000) reached";

/// The path of a shell that finds no `PATH`.
pub const PATH: &[u8] = b"/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// How many ends of the input `set -I` ignores in a row.
const MOST_ENDS: usize = 50;

/// What the shell keeps only for dash.
#[derive(Default)]
pub struct State {
    /// What messages name after the line: the built-in that runs, or the file
    /// that `.` reads.
    pub place: Option<Cow<'static, [u8]>>,
    /// Whether this process is one compound command with `&`, whose
    /// redirections stay to its end.
    pub keeps: bool,
    /// Where the `command` that runs was called.
    pub around: Option<Cow<'static, [u8]>>,
    /// Whether nothing comes after the built-in that runs, so that a program that it starts can
    /// take the place of the shell.
    pub tail: bool,
    /// The programs that the parts of the pipeline that starts name.
    pub programs: VecDeque<Option<Bytes>>,
    /// The assignments of the command that a trace shows next.
    pub assignments: Bytes,
    /// The option `debug`, which changes nothing.
    pub debug: bool,
    /// The line that the parser has come to.
    pub read: usize,
    /// Whether the death of a job is no news.
    pub quiet: bool,
    /// The number of the word that `getopts` reads next, and the place of the
    /// next letter in the one before it, or 0. Each function has its own.
    pub getopts: (usize, usize),
    /// The start of a line whose end is not read yet.
    rest: Bytes,
    mail: Mail,
}

/// The sizes of the mail files at the last look.
#[derive(Default)]
struct Mail {
    last: Option<Instant>,
    sizes: Vec<(Bytes, u64)>,
}

/// Prompt for a line, and take it from what came with the last one if it is there. A
/// terminal gives one line at a time, and a pipe or a file as much as it has.
pub fn read_typed(shell: &mut Shell, first: bool) -> io::Result<Option<Bytes>> {
    if bu_sys::isatty_fd(0) {
        return shell.read_plain(first);
    }
    if first {
        before_prompt(shell);
    }
    let prompt = shell.plain_prompt(first);
    shell.error_text(&prompt);
    let mut text = std::mem::take(&mut shell.own.rest);
    if !text.contains(&b'\n') {
        shell.own.rest = text;
        text = read_block(shell)?.unwrap_or_default();
        let rest = std::mem::take(&mut shell.own.rest);
        text.extend(rest);
    }
    if let Some(end) = text.iter().position(|&b| b == b'\n') {
        shell.own.rest = text.split_off(end + 1);
    }
    if text.is_empty() {
        return Ok(None);
    }
    shell.entered(text).map(Some)
}

/// Read commands from the standard input, a block at once as dash does. So a
/// command that reads there too gets what comes after the block.
pub fn read_block(shell: &mut Shell) -> io::Result<Option<Bytes>> {
    let mut text = std::mem::take(&mut shell.own.rest);
    loop {
        let start = text.len();
        text.resize(start + 8192, 0);
        let read = bu_sys::shell::read(0, &mut text[start..]);
        text.truncate(start + *read.as_ref().unwrap_or(&0));
        match read {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                shell.attend()?;
                continue;
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock && wait_again(0) => {
                shell.error_text(b"sh: turning off NDELAY mode\n");
                continue;
            }
            // One that is closed has no commands. Any other error can be the loss of some.
            Err(error) if error.raw_os_error() != Some(EBADF) => return Err(error),
            Ok(0) | Err(_) => return Ok(Some(text).filter(|text| !text.is_empty())),
            Ok(_) => {}
        }
        if let Some(end) = text[start..].iter().rposition(|&b| b == b'\n') {
            shell.own.rest = text.split_off(start + end + 1);
            return Ok(Some(text));
        }
    }
}

/// Where `getopts` starts.
pub const START: (usize, usize) = (1, 0);

/// Follow a new value of `OPTIND`.
pub fn restart_getopts(shell: &mut Shell, value: &[u8]) -> Flow {
    let Some(index) = crate::builtins::number(value).and_then(|n| usize::try_from(n).ok()) else {
        shell.error(&[b"Illegal number: ", value].concat());
        return Err(shell.abort());
    };
    shell.own.getopts = (index.max(1), 0);
    Ok(())
}

/// The number of uses of a remembered path from before a change of the working
/// directory, which is looked for again.
pub const STALE: usize = usize::MAX;

/// Whether a word is what `<&` and `>&` take.
pub fn is_descriptor(text: &[u8]) -> bool {
    matches!(text, [b'-' | b'0'..=b'9'])
}

/// A message with the name of the shell and the line.
pub fn located(shell: &Shell, message: &[u8]) -> Bytes {
    let mut text = place(shell, shell.line);
    text.extend(message);
    text.push(b'\n');
    text
}

fn place(shell: &Shell, line: usize) -> Bytes {
    let mut text = shell.name.clone();
    text.extend(format!(": {line}: ").as_bytes());
    if let Some(name) = &shell.own.place {
        text.extend(&name[..]);
        text.extend(b": ");
    }
    text
}

pub fn syntax_error(shell: &Shell, error: &SyntaxError) {
    let start = place(shell, error.line);
    shell.error_text(&[&start[..], b"Syntax error: ", &error.message, b"\n"].concat());
}

/// Read and run commands to the end of the input.
pub fn run(shell: &mut Shell, input: &mut Input) -> Flow {
    let typed = shell.interactive && input.is_stdin();
    // The last line has a newline only if the text does.
    input.exact = true;
    loop {
        shell.count_turn();
        let command = parser::Parser::new(input, shell).complete_command();
        // The lines of a text are not those of the file that has it.
        if !input.is_text() || input.own {
            shell.own.read = input.line;
        }
        if let Some(unwind) = shell.unwind.take() {
            input.resume();
            return Err(unwind);
        }
        if let Some(error) = input.failed.take() {
            // A folder has no commands.
            if error.kind() != io::ErrorKind::IsADirectory {
                shell.line = input.line;
                shell.error_about(b"read error", &file_error(&error));
                return Err(shell.abort());
            }
            break;
        }
        match command {
            Ok(None) => {
                shell.settle_end(typed)?;
                break;
            }
            Ok(Some(list)) => {
                if shell.skips() || list.0.is_empty() {
                    continue;
                }
                input.ran = true;
                if typed {
                    // An end of the input that ended this command does not end the shell.
                    input.reopen();
                    shell.entries += 1;
                }
                shell.jobs.warned = shell.jobs.warned.saturating_sub(1);
                // The last command of `-c` does not take the shell's place, which
                // stays to tell how it died.
                match shell.list(&list, false) {
                    // What came with the command that failed is not run.
                    Err(Unwind::Abort) if typed => shell.own.rest.clear(),
                    result => result?,
                }
                if !typed {
                    shell.check_end()?;
                }
            }
            Err(error) => {
                input.discard_line();
                syntax_error(shell, &error);
                shell.status = ERROR;
                input.ran = true;
                if !typed {
                    return Err(Unwind::Abort);
                }
                shell.own.rest.clear();
                input.reopen();
            }
        }
    }
    if !input.ran {
        shell.status = 0;
    }
    Ok(())
}

/// Report a problem from before the first command.
fn refuse(shell: &Shell, message: &[u8]) -> i32 {
    shell.error(message);
    ERROR
}

/// Start the shell with the words after its name, and give its status.
pub fn start(shell: &mut Shell, mut words: Vec<Bytes>) -> i32 {
    let chosen = match options::start(shell, &words) {
        Ok(chosen) => chosen,
        Err(message) => return refuse(shell, &message),
    };
    if !crate::settle_privilege(shell) {
        return ERROR;
    }
    words.drain(..chosen.used);
    let login = chosen.login || shell.name.starts_with(b"-");
    shell.from_string = chosen.string;
    shell.from_stdin |= !chosen.string && words.is_empty();
    let talks = shell.from_stdin && bu_sys::isatty_fd(0) && bu_sys::isatty_fd(2);
    shell.interactive |= talks && !chosen.string;
    shell.start_environment();
    let (mut input, label) = if chosen.string {
        if words.is_empty() {
            return refuse(shell, b"-c requires an argument");
        }
        let text = words.remove(0);
        if !words.is_empty() {
            shell.name = words.remove(0);
        }
        (Input::text(text, 1), "-c")
    } else if shell.from_stdin {
        (Input::stdin(1), "")
    } else {
        let name = words.remove(0);
        match Script::open(&name) {
            Ok(script) => shell.scripts.push(script),
            Err(error) => {
                return refuse(
                    shell,
                    &[b"cannot open ", &name[..], b": ", reason(&error).as_bytes()].concat(),
                )
            }
        }
        shell.name = name;
        (Input::script(), "")
    };
    input.own = true;
    input.kept = true;
    shell.parameters = words.into();
    shell.session = shell.interactive;
    shell.traps.locked = !shell.interactive;
    shell.traps.enter(Session {
        interactive: shell.interactive,
        control: false,
        own: false,
    });
    let control = chosen.monitor.unwrap_or(shell.interactive);
    shell.set_option(Opt::Monitor as usize, control);
    options::control(shell, Some(control));
    if startup(shell, login).is_ok() {
        read_commands(shell, input, label);
    }
    shell.run_exit_trap();
    if shell.interactive {
        shell.leave_jobs();
    }
    shell.release_terminal();
    shell.status
}

const NO_CONTROL: &[u8] = b"can't access tty; job control turned off";

/// Run the files of a login shell, and the one that `ENV` names. An error
/// means that one of them ended the shell.
fn startup(shell: &mut Shell, login: bool) -> Flow {
    shell.starting = true;
    // With `-p`, files that the caller chose would run with the privilege.
    let raised = edit::raised();
    if login {
        run_file(shell, b"/etc/profile")?;
        if !raised {
            let home = shell.value(b"HOME").unwrap_or_default();
            run_file(shell, &[&home[..], b"/.profile"].concat())?;
        }
    }
    let name = shell.value(b"ENV").filter(|_| shell.interactive && !raised);
    if let Some(name) = name.filter(|name| !name.is_empty()) {
        if let Ok(name) = shell.expand_prompt(name) {
            run_file(shell, &name)?;
        }
    }
    shell.starting = false;
    Ok(())
}

/// Run a file before the first command, if it is there.
fn run_file(shell: &mut Shell, name: &[u8]) -> Flow {
    let Ok(script) = Script::open(name) else {
        return Ok(());
    };
    match read_file(shell, script, name) {
        Err(Unwind::Abort) if shell.interactive => Ok(()),
        result => result,
    }
}

/// Run the commands of a file in this shell, as `.` does.
fn read_file(shell: &mut Shell, script: Script, name: &[u8]) -> Flow {
    let outer = shell.own.place.replace(name.to_vec().into());
    let (line, read) = (shell.line, shell.own.read);
    // `set -e` counts in the file wherever it is run.
    let guarded = std::mem::replace(&mut shell.guarded, false);
    shell.returns += 1;
    shell.scripts.push(script);
    let result = shell.run_inside(&mut Input::script(), "");
    let result = result.and_then(|()| shell.check_end());
    shell.scripts.pop();
    shell.returns -= 1;
    shell.guarded = guarded;
    (shell.line, shell.own.read) = (line, read);
    shell.own.place = outer;
    match result {
        Err(Unwind::Return) => Ok(()),
        result => result,
    }
}

/// Run the commands of the input until it ends or one of them leaves the shell.
fn read_commands(shell: &mut Shell, mut input: Input, label: &str) {
    let (mut ends, mut entries) = (0, shell.entries);
    loop {
        let result = shell.run(&mut input, label);
        if matches!(result, Err(Unwind::Interrupt)) && (input.is_stdin() || !shell.interactive) {
            input.discard_line();
            shell.own.rest.clear();
            continue;
        }
        if shell.interactive
            && input.is_text()
            && matches!(result, Err(Unwind::Interrupt | Unwind::Abort))
        {
            // An interactive shell gives up the string of -c, and reads the
            // standard input from there on.
            input = Input::stdin(1);
            input.own = true;
            input.ran = true;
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
        if shell.option(Opt::IgnoreEof) && ends <= MOST_ENDS {
            shell.error_text(b"\nUse \"exit\" to leave shell.\n");
        } else if shell.may_leave() {
            shell.error_text(b"\n");
            break;
        }
        input = Input::stdin(input.line + 1);
        input.own = true;
        input.ran = true;
    }
}

/// Why a redirection failed, with the name of its file.
pub fn cannot_open(shell: &Shell, target: &Target, name: &[u8], error: &io::Error) -> Bytes {
    // What is not a regular file has no protection, and is only opened.
    let only_opens = shell.option(Opt::NoClobber)
        && matches!(target, Target::Write { clobber: false, .. })
        && error.get_ref().is_none()
        && Path::new(OsStr::from_bytes(name)).exists();
    let makes = matches!(
        target,
        Target::Write { .. } | Target::Append(_) | Target::ReadWrite(_)
    );
    let (verb, reason) = match (makes && !only_opens, error.kind()) {
        (true, io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {
            ("create", "Directory nonexistent".to_owned())
        }
        // Only the option that protects a file makes an error of our own.
        (true, _) if error.get_ref().is_some() => ("create", "File exists".to_owned()),
        (true, _) => ("create", file_error(error)),
        (false, _) => ("open", reason(error)),
    };
    [
        b"cannot ",
        verb.as_bytes(),
        b" ",
        name,
        b": ",
        reason.as_bytes(),
    ]
    .concat()
}

/// Why a file cannot be read, which is short for one that is not there.
fn reason(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => "No such file".to_owned(),
        _ => file_error(error),
    }
}

/// Show the assignments and the words of a command, for `set -x`.
pub fn trace_words(shell: &mut Shell, words: &[Bytes]) -> Flow {
    let mut text = std::mem::take(&mut shell.own.assignments);
    text.extend(words.join(&b' '));
    if words.is_empty() {
        text.pop();
    }
    shell.trace(&text)
}

impl Shell {
    /// The end of what a user types can be that of the terminal.
    fn settle_end(&mut self, typed: bool) -> Flow {
        if typed && (self.traps.is_hung_up() || crate::exec::terminal_is_gone()) {
            self.wait_for_hangup()?;
        }
        Ok(())
    }
}

/// Tell the user about the jobs and the mail before a prompt.
pub fn before_prompt(shell: &mut Shell) {
    let news = jobs::news(shell);
    shell.error_text(&news);
    look_for_mail(shell);
}

/// Say which files of `MAILPATH`, or that of `MAIL`, have grown.
fn look_for_mail(shell: &mut Shell) {
    let list = shell.value(b"MAILPATH");
    let Some(list) = list
        .or_else(|| shell.value(b"MAIL"))
        .filter(|list| !list.is_empty())
    else {
        return;
    };
    let wait = shell.value(b"MAILCHECK");
    let wait = wait.map_or(Some(600), |wait| {
        std::str::from_utf8(&wait).ok()?.parse().ok()
    });
    let Some(wait) = wait else {
        return;
    };
    let mail = &mut shell.own.mail;
    if mail
        .last
        .is_some_and(|last| last.elapsed().as_secs() < wait)
    {
        return;
    }
    // The first look only learns how the files are.
    let first = mail.last.replace(Instant::now()).is_none();
    let mut text = Bytes::new();
    let mut sizes = Vec::new();
    for entry in list.split(|&b| b == b':').filter(|entry| !entry.is_empty()) {
        let mut parts = entry.splitn(2, |&b| b == b'%');
        let name = parts.next().unwrap_or_default();
        let size = std::fs::metadata(std::path::Path::new(
            <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(name),
        ));
        let size = size.map_or(0, |file| file.len());
        let before = mail.sizes.iter().find(|(own, _)| own == name);
        if !first && size > before.map_or(0, |(_, size)| *size) {
            text.extend(parts.next().unwrap_or(b"you have mail"));
            text.push(b'\n');
        }
        sizes.push((name.to_vec(), size));
    }
    mail.sizes = sizes;
    shell.error_text(&text);
}
