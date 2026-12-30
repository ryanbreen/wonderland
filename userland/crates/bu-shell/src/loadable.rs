//! What the built-ins of `enable -f` are made with. They are a table of the program, so that a
//! shell without them does not carry them.
use crate::{
    exec::Lookup,
    help::{for_builtin, topic, Topic},
    jobs::Job,
    traps::Session,
};
use bu_sys::shell::{self as sys, Fork};
use std::{
    ffi::CString,
    io::{self, Write},
    os::fd::{AsRawFd, IntoRawFd, OwnedFd},
};

pub use crate::{
    ast::Bytes,
    builtins::{number, read_options, usage, write_formatted, write_out, write_out_to, Builtin},
    shell::{write_all, Flow, Opt, Shell, Unwind},
    variables::{Item, Key, Value},
};

/// A built-in that `enable -f` turns on.
pub struct Loadable {
    pub(crate) builtin: Builtin,
    pub(crate) topic: Topic,
    /// Whether `--help` shows the topic. Otherwise it is an operand.
    pub(crate) explains: bool,
}

/// A built-in with its command line, what it does in one sentence, and the rest of its help.
pub const fn loadable(
    name: &'static str,
    run: fn(&mut Shell, &[Bytes]) -> Flow<i32>,
    line: &'static str,
    short: &'static str,
    text: &'static str,
) -> Loadable {
    Loadable {
        builtin: crate::builtins::regular(name, run),
        topic: topic(name, line, short, text),
        explains: true,
    }
}

impl Loadable {
    /// The same without options, so that `--help` is an operand.
    pub const fn plain(self) -> Self {
        Self {
            explains: false,
            ..self
        }
    }
}

/// Write to a descriptor, or to what stands for standard output. The error is
/// `ErrorKind::Interrupted` if a signal ends the built-in.
pub fn put(shell: &mut Shell, mut text: &[u8], to: i32) -> Flow<io::Result<()>> {
    if let Some(sink) = shell.sink.borrow_mut().as_mut().filter(|_| to == 1) {
        sink.extend_from_slice(text);
        return Ok(Ok(()));
    }
    while !text.is_empty() {
        // Output without end is stopped here too.
        if !shell.works_on()? {
            return Ok(Err(io::ErrorKind::Interrupted.into()));
        }
        match sys::write(to, text) {
            Ok(0) => return Ok(Err(io::ErrorKind::WriteZero.into())),
            Ok(count) => text = &text[count..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Ok(Err(error)),
        }
    }
    Ok(Ok(()))
}

/// Read once. The error is `ErrorKind::Interrupted` if a signal ends the built-in.
pub fn take(shell: &mut Shell, from: i32, bytes: &mut [u8]) -> Flow<io::Result<usize>> {
    loop {
        if !shell.works_on()? {
            return Ok(Err(io::ErrorKind::Interrupted.into()));
        }
        match sys::read(from, bytes) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            done => return Ok(done),
        }
    }
}

/// Open a file with the flags of open(2), above the numbers of the standard streams, which can
/// be closed.
pub fn open(shell: &mut Shell, name: &[u8], flags: u32) -> Flow<io::Result<OwnedFd>> {
    let Ok(name) = CString::new(name) else {
        return Ok(Err(io::ErrorKind::InvalidInput.into()));
    };
    loop {
        if !shell.works_on()? {
            return Ok(Err(io::ErrorKind::Interrupted.into()));
        }
        return Ok(match sys::open(&name, flags) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Ok(file) if file.as_raw_fd() < 3 => sys::duplicate_number(file.as_raw_fd()),
            done => done,
        });
    }
}

/// The status after the end of the output, with a message about an error.
pub fn finish(shell: &Shell, name: &[u8], result: io::Result<()>) -> i32 {
    let Err(error) = result else { return 0 };
    if let Some(number) = shell.traps.interrupting() {
        // The shell is silent about SIGPIPE too, which ends it.
        return 128 + number;
    }
    shell.error_about(name, &bu_diag::write_error(&error));
    1
}

/// Standard output as a writer. What unwinds the shell meanwhile waits for `finish`.
pub struct Output<'a> {
    shell: &'a mut Shell,
    unwind: Option<Unwind>,
}
impl<'a> Output<'a> {
    pub fn new(shell: &'a mut Shell) -> Self {
        Self {
            shell,
            unwind: None,
        }
    }
    pub fn finish(self, name: &[u8], result: io::Result<()>) -> Flow<i32> {
        match self.unwind {
            Some(unwind) => Err(unwind),
            None => Ok(finish(self.shell, name, result)),
        }
    }
}
impl Write for Output<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match put(self.shell, bytes, 1) {
            // `write_all` would go on after the kind `Interrupted`.
            Ok(Err(error)) if error.kind() == io::ErrorKind::Interrupted => {
                Err(io::Error::other(error))
            }
            Ok(done) => done.map(|()| bytes.len()),
            Err(unwind) => {
                self.unwind = Some(unwind);
                Err(io::Error::other("unwound"))
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Give a variable these elements and no others, whatever it was before. False after a message.
pub fn put_list(shell: &mut Shell, name: &[u8], elements: Vec<Bytes>) -> Flow<bool> {
    let name = shell.follow(name).0;
    if !shell.can_change(&name) {
        shell.pass_error()?;
        return Ok(false);
    }
    let variable = shell.variable(&name);
    variable.reference = false;
    variable.bare = false;
    variable.value = Value::List((0..).zip(elements).collect());
    shell.notice(&name);
    Ok(true)
}

/// Add to the elements of an associative array, which the variable becomes. False after a
/// message.
pub fn put_map(shell: &mut Shell, name: &[u8], elements: Vec<(&str, Bytes)>) -> Flow<bool> {
    let name = shell.follow(name).0;
    if !shell.can_change(&name) {
        shell.pass_error()?;
        return Ok(false);
    }
    let variable = shell.variable(&name);
    if matches!(variable.value, Value::List(_)) {
        let reason = "cannot convert indexed to associative array";
        shell.error_about(&name, reason);
        return Ok(false);
    }
    variable.make_array(true);
    variable.reference = false;
    variable.bare = false;
    if let Value::Map(map) = &mut variable.value {
        for (key, value) in elements {
            map.insert(key.into(), value);
        }
    }
    shell.notice(&name);
    Ok(true)
}

/// Show the help of a built-in. Gives the status of a command that was asked for it.
pub fn explain(shell: &Shell, name: &[u8]) -> Flow<i32> {
    for_builtin(shell, name).unwrap_or(Ok(2))
}

/// The text of `echo -e`, and whether `\c` ended it.
pub fn expand_echo(shell: &Shell, text: &[u8]) -> (Bytes, bool) {
    printf::expand_echo(text, shell.charset())
}

/// Run the program that a path names, and wait for it.
pub fn run_program(shell: &mut Shell, words: Vec<Bytes>) -> Flow<i32> {
    shell.run_words(words, &[], &[], Lookup::NoFunctions, false)?;
    Ok(shell.status)
}

/// Let the interrupt key pass this process, or let it act again. Gives what was before.
pub fn ignore_interrupt(shell: &mut Shell, on: bool) -> bool {
    shell.traps.ignore_interrupt(on)
}

/// The number of a file for the commands of a script, which programs get too.
pub fn give(file: OwnedFd) -> io::Result<i32> {
    let number = match file.as_raw_fd() {
        ..3 => sys::duplicate(file.as_raw_fd(), 3)?,
        _ => file.into_raw_fd(),
    };
    if let Err(error) = sys::replace(number, number) {
        sys::close(number);
        return Err(error);
    }
    Ok(number)
}

/// Start a copy of the shell, and wait until it ends. The copy goes on with the next line of what
/// the shell reads now, up to its end. That of a file has nothing to read, and ends at once.
pub fn push(shell: &mut Shell) -> Flow<i32> {
    let (interactive, control, parent) = (shell.interactive, shell.control, shell.pid);
    let counts = (shell.loops, shell.redirected);
    let mut job: Job = shell.new_job(shell.text.clone());
    if let Fork::Parent(pid) = shell.spawn(Some((&mut job, true)))? {
        job.join(pid);
        shell.hand_over(&job);
        shell.finish_foreground(job)?;
        return Ok(shell.status);
    }
    shell.status = 0;
    shell.pushed = true;
    // The copy leaves the commands around this one as the shell would.
    (shell.loops, shell.redirected) = counts;
    shell.pid = std::process::id();
    shell.interactive = interactive;
    let level = shell.value(b"SHLVL").and_then(|level| number(&level));
    let level = level.unwrap_or(0).saturating_add(1).to_string();
    for (name, value) in [("SHLVL", level), ("PPID", parent.to_string())] {
        shell.variable(name.as_bytes()).value = Value::Text(value.into());
    }
    shell.traps.enter(Session {
        interactive,
        control: false,
        own: true,
    });
    if control {
        let on = shell.start_control();
        shell.set_option(Opt::Monitor as usize, on);
    }
    // The rest of the line is for the shell that waits.
    shell.interrupted = false;
    Err(Unwind::Interrupt)
}
