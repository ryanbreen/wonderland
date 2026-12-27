//! What only the user can say: passwords, passphrases, and whether a new host is the right one.
//! An answer comes from the terminal, or from a program that asks, and never from the command line.
use bu_sys::{
    accounts::session::{wait_ready, Ready},
    handlers::caught,
    signal::{self, sigaction, Sigaction, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP},
    terminal::{lflag, TCSADRAIN, TCSAFLUSH},
};
use std::{
    env,
    ffi::OsString,
    fs::File,
    io::{self, ErrorKind, Read, Write},
    ops::Deref,
    os::fd::{AsFd, BorrowedFd},
    process::{Child, ChildStdout, Command, ExitStatus, Stdio},
    time::Duration,
};

/// The program that asks when SSH_ASKPASS names none, as on Debian.
const USUAL: &str = "/usr/bin/ssh-askpass";
/// The longest answer. The buffer never grows, so that no copy of a secret stays behind.
const MOST: usize = 4096;

/// An answer, or something else that does not stay in memory after this.
pub struct Secret(pub Vec<u8>);
impl Drop for Secret {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.0);
    }
}
impl Deref for Secret {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}

/// Why a question has no answer. Neither is an empty one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Silence {
    /// Standard input ended before one.
    End,
    /// The user did not want to, or nobody could be asked: the program failed, the terminal, or
    /// standard input.
    Refused,
}

/// Ask, and give the line that comes back. `shown` lets the user see what the keys do. None means
/// that nobody can be asked.
pub fn ask(prompt: &str, shown: bool) -> Option<Vec<u8>> {
    asked(prompt, shown, false).ok()
}
/// Ask for a passphrase. Without a terminal and without a program that asks, standard input has it.
pub fn ask_or_read(prompt: &str) -> Result<Secret, Silence> {
    asked(prompt, false, true).map(Secret)
}
fn asked(prompt: &str, shown: bool, reads: bool) -> Result<Vec<u8>, Silence> {
    let wish = env::var_os("SSH_ASKPASS_REQUIRE").unwrap_or_default();
    let program = program();
    if let Some(program) = program
        .as_ref()
        .filter(|_| wish == "force" || wish == "prefer")
    {
        return other(program, prompt).ok_or(Silence::Refused);
    }
    let answer = match File::options().read(true).write(true).open("/dev/tty") {
        Ok(terminal) => typed(&terminal, prompt, shown).ok().flatten(),
        Err(_) => match program {
            Some(program) => other(&program, prompt),
            None if reads => {
                let _ = io::stderr().write_all(prompt.as_bytes());
                return read_line();
            }
            None => None,
        },
    };
    answer.ok_or(Silence::Refused)
}
/// The program that asks, if there is a display for it, or if SSH_ASKPASS_REQUIRE wants it anyway.
fn program() -> Option<OsString> {
    let wish = env::var_os("SSH_ASKPASS_REQUIRE").unwrap_or_default();
    let set = |name: &str| env::var_os(name).is_some_and(|value| !value.is_empty());
    let display = set("DISPLAY") || set("WAYLAND_DISPLAY");
    let asks = wish == "force" || display && wish != "never";
    asks.then(|| env::var_os("SSH_ASKPASS").unwrap_or_else(|| USUAL.into()))
}
/// The next line of standard input, without its end, and none of what is behind it: the next one
/// who reads can want that. An input that cannot be read has not ended.
pub fn read_line() -> Result<Vec<u8>, Silence> {
    let input = io::stdin().as_fd().try_clone_to_owned();
    let answer = input.and_then(|input| next_line(File::from(input)));
    answer
        .map_err(|error| {
            let why = bu_diag::file_error(&error);
            crate::log::error(&format!("standard input: {why}"));
            Silence::Refused
        })?
        .ok_or(Silence::End)
}
fn next_line(mut input: impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut answer = Vec::with_capacity(MOST);
    let mut key = [0];
    loop {
        match input.read(&mut key) {
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => {
                bu_sys::wipe(&mut answer);
                return Err(e);
            }
            Ok(0) if answer.is_empty() => return Ok(None),
            Ok(0) => break,
            Ok(_) if key[0] == b'\n' => break,
            Ok(_) if answer.len() < MOST => answer.push(key[0]),
            Ok(_) => {}
        }
    }
    bu_sys::wipe(&mut key);
    if answer.last() == Some(&b'\r') {
        answer.pop();
    }
    Ok(Some(answer))
}
/// Whether the user lets something happen, by the program alone: whoever asks may have no
/// terminal, or one that a session has. Without the program, or a display for it, that is a no.
pub fn confirm(prompt: &str) -> bool {
    Question::new(prompt).is_some_and(|question| allows(question.wait()))
}
fn allows(answer: Option<Vec<u8>>) -> bool {
    answer.is_some_and(|answer| answer.is_empty() || answer.eq_ignore_ascii_case(b"yes"))
}
/// The answer of a program, which shows the prompt in its own way.
fn other(program: &OsString, prompt: &str) -> Option<Vec<u8>> {
    Question::of(program, prompt, None)?.wait()
}

/// A question that a program has on the screen. It goes away with this.
pub struct Question {
    child: Child,
    /// Where the answer comes from, until its end.
    out: Option<ChildStdout>,
    answer: Secret,
    /// Whether some of the answer could not be read.
    lost: bool,
}
impl Drop for Question {
    fn drop(&mut self) {
        // One that has ended stays as it is.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Question {
    /// Ask whether the user lets something happen.
    pub fn new(prompt: &str) -> Option<Self> {
        Self::of(&program()?, prompt, Some("confirm"))
    }
    /// `kind` tells the program that the prompt is no question for a secret.
    fn of(program: &OsString, prompt: &str, kind: Option<&str>) -> Option<Self> {
        let mut command = Command::new(program);
        if let Some(kind) = kind {
            command.env("SSH_ASKPASS_PROMPT", kind);
        }
        match command.arg(prompt).stdout(Stdio::piped()).spawn() {
            Ok(mut child) => Some(Self {
                out: child.stdout.take(),
                child,
                answer: Secret(Vec::with_capacity(MOST)),
                lost: false,
            }),
            Err(error) => {
                let program = program.display();
                let why = bu_diag::file_error(&error);
                crate::log::error(&format!("ssh_askpass: exec({program}): {why}"));
                None
            }
        }
    }
    /// What has something to read once there is more of the answer. After its end, nothing does,
    /// and the program can still run.
    pub fn input(&self) -> Option<BorrowedFd<'_>> {
        self.out.as_ref().map(AsFd::as_fd)
    }
    /// Read what is there, and say whether the user allows it once the program has ended. This
    /// never waits.
    pub fn allowed(&mut self) -> Option<bool> {
        while let Some(input) = self.input() {
            let mut ready = [Ready::new(input, true, false)];
            if !matches!(wait_ready(&mut ready, Some(Duration::ZERO)), Ok(1..)) {
                return None;
            }
            self.read();
        }
        let status = self.child.try_wait().transpose()?;
        Some(allows(self.end(status)))
    }
    fn wait(mut self) -> Option<Vec<u8>> {
        while self.out.is_some() {
            self.read();
        }
        let status = self.child.wait();
        self.end(status)
    }
    /// Read once. Without an end, an answer that is too long ends here.
    fn read(&mut self) {
        let mut part = [0; 256];
        let room = (MOST - self.answer.0.len()).min(part.len());
        match self.out.as_mut().map(|out| out.read(&mut part[..room])) {
            Some(Ok(read @ 1..)) => self.answer.0.extend(&part[..read]),
            Some(Err(error)) if error.kind() == ErrorKind::Interrupted => {}
            end => {
                self.lost |= matches!(end, Some(Err(_)));
                self.out = None;
            }
        }
        bu_sys::wipe(&mut part);
    }
    /// The first line of the answer, if the program ended well.
    fn end(&mut self, status: io::Result<ExitStatus>) -> Option<Vec<u8>> {
        if self.lost || !status.is_ok_and(|status| status.success()) {
            return None;
        }
        let mut answer = std::mem::take(&mut self.answer.0);
        let end = answer.iter().position(|b| matches!(b, b'\r' | b'\n'));
        let end = end.unwrap_or(answer.len());
        bu_sys::wipe(&mut answer[end..]);
        answer.truncate(end);
        Some(answer)
    }
}

const CAUGHT: [i32; 5] = [SIGINT, SIGQUIT, SIGTERM, SIGHUP, SIGTSTP];
/// The answer of whoever is at the terminal. A signal takes effect after the terminal is as it
/// was, and the user is asked again if it did not end the program.
fn typed(terminal: &File, prompt: &str, shown: bool) -> io::Result<Option<Vec<u8>>> {
    loop {
        let seen = CAUGHT.map(caught);
        let mut before = [Sigaction::default(); 5];
        for (signal, before) in CAUGHT.into_iter().zip(&mut before) {
            sigaction(signal, Some(&Sigaction::counted()), Some(before))?;
        }
        let old = bu_sys::terminal_attributes(terminal.as_fd())?;
        let mut hidden = old;
        if !shown {
            hidden.c_lflag &= !(lflag::ECHO | lflag::ECHOE | lflag::ECHOK | lflag::ECHONL);
        }
        // What was typed ahead of a question is no answer to it.
        let action = if shown { TCSADRAIN } else { TCSAFLUSH };
        bu_sys::set_terminal_attributes(terminal.as_fd(), action, &hidden)?;
        let came = || {
            let mut all = CAUGHT.into_iter().zip(seen);
            all.find(|(signal, seen)| caught(*signal) != *seen)
        };
        let answer = line(terminal, prompt, || came().is_some());
        bu_sys::set_terminal_attributes(terminal.as_fd(), TCSADRAIN, &old)?;
        if !shown {
            (&*terminal).write_all(b"\n")?;
        }
        for (signal, before) in CAUGHT.into_iter().zip(&before) {
            sigaction(signal, Some(before), None)?;
        }
        let Some((signal, _)) = came() else {
            return answer;
        };
        signal::kill(std::process::id() as i32, signal)?;
        // Whoever counts the signals has to learn of this one before the user can go on.
        let own = CAUGHT.iter().position(|one| *one == signal);
        if own.is_some_and(|at| before[at].handler == Sigaction::counted().handler) {
            return Ok(None);
        }
    }
}
/// Show the prompt, and read a line without its end. Nothing means that the input ended.
fn line(
    mut terminal: &File,
    prompt: &str,
    stopped: impl Fn() -> bool,
) -> io::Result<Option<Vec<u8>>> {
    terminal.write_all(b"\r")?;
    terminal.write_all(prompt.as_bytes())?;
    let mut answer = Vec::with_capacity(MOST);
    let mut key = [0];
    loop {
        // A signal can come just before the wait.
        let mut ready = [Ready::new(terminal.as_fd(), true, false)];
        let waited = wait_ready(&mut ready, Some(Duration::from_secs(1)));
        if stopped() {
            bu_sys::wipe(&mut answer);
            return Ok(None);
        }
        match waited {
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
            Ok(0) => continue,
            Ok(_) => {}
        }
        match terminal.read(&mut key) {
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
            Ok(0) if answer.is_empty() => return Ok(None),
            Ok(0) => break,
            Ok(_) if matches!(key[0], b'\r' | b'\n') => break,
            Ok(_) if answer.len() < MOST => answer.push(key[0]),
            Ok(_) => {}
        }
    }
    bu_sys::wipe(&mut key);
    Ok(Some(answer))
}

#[test]
fn an_error_is_not_the_end_of_the_input() {
    assert_eq!(next_line(&b"one\r\ntwo"[..]).unwrap().unwrap(), b"one");
    assert_eq!(next_line(&b"one"[..]).unwrap().unwrap(), b"one");
    assert!(next_line(&b""[..]).unwrap().is_none());
    // A folder opens, and cannot be read.
    let broken = || File::open("/").unwrap();
    assert!(next_line(broken()).is_err());
    assert!(next_line(b"one".chain(broken())).is_err());
}
