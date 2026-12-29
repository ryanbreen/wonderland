//! The programs that a module of the daemon runs around a copy: `early exec`, `pre-xfer exec`, `post-xfer exec`, and the
//! `name converter`. They run with the rights of the daemon, and what a client has said reaches them only as the value
//! of a variable.
use crate::{
    access::Peer,
    conf::{filled, variable, Values},
    daemon::reason,
    say::Say,
};
use bu_sys::shell::{fork, wait, Fork};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::{fd::OwnedFd, unix::{net::UnixStream, process::ExitStatusExt}},
    process::{Command, ExitStatus, Stdio},
    sync::OnceLock,
};

/// What of the text of `pre-xfer exec` a client hears.
const MOST_TEXT: u64 = 4096;

/// The device without content. A daemon opens it ahead of the steps behind which there may be none.
pub fn null() -> io::Result<File> {
    static NULL: OnceLock<File> = OnceLock::new();
    if NULL.get().is_none() {
        let _ = NULL.set(File::options().read(true).write(true).open("/dev/null")?);
    }
    NULL.get().ok_or(io::ErrorKind::NotFound)?.try_clone()
}

fn set(name: &str, value: &[u8]) {
    // None of them can have a NUL in it.
    std::env::set_var(name, bu_sys::os_str(value.split(|b| *b == 0).next().unwrap_or_default()));
}
/// Take out the variables that begin with `RSYNC_` and one of these NAMES.
fn forget(names: &[&[u8]]) {
    let all: Vec<_> = std::env::vars_os().map(|(name, _)| name).collect();
    for name in all {
        if name.as_encoded_bytes().strip_prefix(b"RSYNC_").is_some_and(|name| names.iter().any(|one| name.starts_with(one))) {
            std::env::remove_var(name);
        }
    }
}
/// Tell the programs of whom they are for. What is left from another daemon is taken out.
pub fn describe(module: &[u8], peer: &Peer) {
    forget(&[b"ARG", b"REQUEST", b"USER_NAME", b"MODULE_PATH", b"EXIT_STATUS", b"RAW_STATUS"]);
    set("RSYNC_MODULE_NAME", module);
    set("RSYNC_HOST_ADDR", peer.address.as_bytes());
    set("RSYNC_HOST_NAME", peer.name.as_bytes());
    set("RSYNC_PID", std::process::id().to_string().as_bytes());
}
/// TEXT with its variables, as a command for a shell. A value of this program that a shell would not take for a plain
/// word is refused, since a client can have a part in it.
pub fn command(text: &[u8]) -> Result<Vec<u8>, String> {
    let wrong = std::cell::RefCell::new(None);
    let value = |name: &str| {
        let value = variable(name)?;
        let plain = |b: &u8| !b.is_ascii_control() && !b" \"'`$\\;&|<>()*?[]#!~{}".contains(b);
        if name.starts_with("RSYNC_") && !value.iter().all(plain) {
            wrong.borrow_mut().get_or_insert(format!("refusing to run shell hook: %{name}% holds a shell metacharacter"));
        }
        Some(value)
    };
    let command = filled(text, &value);
    wrong.into_inner().map_or(Ok(command), Err)
}
fn shell(command: &[u8]) -> Command {
    let shell = variable("RSYNC_SHELL").filter(|shell| !shell.is_empty()).unwrap_or_else(|| b"/bin/sh".to_vec());
    let mut child = Command::new(bu_sys::os_str(&shell));
    child.arg("-c").arg(bu_sys::os_str(command)).stdin(null().map_or_else(|_| Stdio::null(), Stdio::from));
    child
}
/// Start the program that converts names. Gives the way to it, and the way back.
pub fn converter(command: &[u8]) -> io::Result<(File, File)> {
    let mut child = shell(command).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    let ends = child.stdin.take().map(OwnedFd::from).zip(child.stdout.take().map(OwnedFd::from));
    ends.map(|(to, from)| (to.into(), from.into())).ok_or_else(|| io::ErrorKind::BrokenPipe.into())
}
fn is_off() -> bool {
    variable("RSYNC_NO_XFER_EXEC").is_some()
}
/// Run `early exec` with INPUT, and say what went wrong.
pub fn early(values: &Values, input: &[u8]) -> Option<String> {
    let text = values.written("early exec");
    if text.is_empty() || is_off() {
        return None;
    }
    let run = || -> Result<ExitStatus, String> {
        let mut child = shell(&command(text)?).env("RSYNC_REQUEST", "(NONE)").stdin(Stdio::piped()).spawn().map_err(|e| reason(&e))?;
        // It need not read any of it.
        drop(child.stdin.take().map(|mut to| to.write_all(input)));
        child.wait().map_err(|e| reason(&e))
    };
    match run() {
        Ok(status) if status.success() => None,
        Ok(status) => Some(format!("early exec returned failure ({})", status.into_raw())),
        Err(what) => Some(format!("early exec failed: {what}")),
    }
}

/// A process beside the one that serves the client. It keeps the rights of the daemon for what is to be run then.
pub struct Watcher {
    pid: i32,
    pipe: UnixStream,
    /// The commands.
    before: Vec<u8>,
    after: Vec<u8>,
}
/// The process that serves the client.
pub struct Worker(UnixStream);
pub enum Side {
    Worker(Worker),
    Watcher(Watcher),
}
/// Divide this process if the module runs something before or after a copy.
pub fn watch(values: &Values) -> Result<Option<Side>, String> {
    let [before, after] = ["pre-xfer exec", "post-xfer exec"].map(|name| command(values.written(name)));
    let (before, after) = (before?, after?);
    if before.is_empty() && after.is_empty() || is_off() {
        return Ok(None);
    }
    let (here, there) = UnixStream::pair().map_err(|e| reason(&e))?;
    Ok(Some(match fork().map_err(|e| reason(&e))? {
        Fork::Child => Side::Worker(Worker(there)),
        Fork::Parent(pid) => Side::Watcher(Watcher { pid, pipe: here, before, after }),
    }))
}
fn tell(pipe: &mut UnixStream, text: &[u8]) -> io::Result<()> {
    pipe.write_all(&u32::try_from(text.len()).map_err(io::Error::other)?.to_le_bytes())?;
    pipe.write_all(text)
}
fn hear(pipe: &mut UnixStream) -> io::Result<Vec<u8>> {
    let mut size = [0; 4];
    pipe.read_exact(&mut size)?;
    let mut text = Vec::new();
    let size = u64::from(u32::from_le_bytes(size));
    match pipe.take(size).read_to_end(&mut text)? as u64 == size {
        true => Ok(text),
        false => Err(io::ErrorKind::UnexpectedEof.into()),
    }
}
impl Worker {
    /// Have `pre-xfer exec` run for what the client has asked for. An error is what the client hears.
    pub fn ask(&mut self, request: &[u8], words: &[Vec<u8>]) -> Result<(), String> {
        let mut ask = || {
            tell(&mut self.0, request)?;
            tell(&mut self.0, &words.join(&0))?;
            hear(&mut self.0)
        };
        match ask() {
            Ok(wrong) if wrong.is_empty() => Ok(()),
            Ok(wrong) => Err(String::from_utf8_lossy(&wrong).into_owned()),
            Err(_) => Err("pre-xfer exec failed".into()),
        }
    }
}
impl Watcher {
    /// Run what there is to run, and give the status of the process that serves the client.
    pub fn run(mut self, say: &Say) -> u8 {
        if let (Ok(request), Ok(words)) = (hear(&mut self.pipe), hear(&mut self.pipe)) {
            set("RSYNC_REQUEST", &request);
            set("RSYNC_ARG0", b"rsyncd");
            for (n, word) in words.split(|b| *b == 0).enumerate() {
                set(&format!("RSYNC_ARG{}", n + 1), word);
            }
            let wrong = self.before().err().unwrap_or_default();
            let _ = tell(&mut self.pipe, wrong.as_bytes());
        }
        forget(&[b"ARG", b"REQUEST"]);
        let status = loop {
            match wait(self.pid, true, false) {
                Ok(Some((_, status))) => break status,
                Err(e) if e.kind() != io::ErrorKind::Interrupted => break ExitStatus::from_raw(14 << 8),
                _ => {}
            }
        };
        set("RSYNC_EXIT_STATUS", status.code().unwrap_or(-1).to_string().as_bytes());
        set("RSYNC_RAW_STATUS", status.into_raw().to_string().as_bytes());
        if !self.after.is_empty() {
            match shell(&self.after).status() {
                Ok(status) if status.success() => {}
                Ok(status) => say.log(format!("post-xfer exec returned failure ({})", status.into_raw()).as_bytes()),
                Err(e) => say.log(format!("post-xfer exec failed: {}", reason(&e)).as_bytes()),
            }
        }
        status.code().and_then(|code| u8::try_from(code).ok()).unwrap_or(16)
    }
    fn before(&self) -> Result<(), String> {
        if self.before.is_empty() {
            return Ok(());
        }
        let failed = |e: io::Error| format!("pre-xfer exec failed: {}", reason(&e));
        let mut child = shell(&self.before).stdout(Stdio::piped()).spawn().map_err(failed)?;
        let mut text = Vec::new();
        if let Some(mut out) = child.stdout.take() {
            let _ = out.by_ref().take(MOST_TEXT).read_to_end(&mut text);
            // It can say more, which nobody needs.
            let _ = io::copy(&mut out, &mut io::sink());
        }
        let status = child.wait().map_err(failed)?;
        let text = text.trim_ascii_end();
        match status.into_raw() {
            0 => Ok(()),
            raw if text.is_empty() => Err(format!("pre-xfer exec returned failure ({raw})")),
            raw => Err(format!("pre-xfer exec returned failure ({raw}):\n{}", String::from_utf8_lossy(&crate::say::tame(text)))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::command;
    #[test]
    fn no_value_becomes_an_order() {
        std::env::set_var("RSYNC_TEST_GOOD", "a/b-1.2:c");
        std::env::set_var("RSYNC_TEST_BAD", "a;b");
        assert_eq!(command(b"x %RSYNC_TEST_GOOD% %RSYNC_TEST_NONE%").unwrap(), b"x a/b-1.2:c %RSYNC_TEST_NONE%");
        assert_eq!(command(b"x %RSYNC_TEST_BAD%").unwrap_err(), "refusing to run shell hook: %RSYNC_TEST_BAD% holds a shell metacharacter");
    }
}
