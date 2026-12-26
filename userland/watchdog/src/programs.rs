//! Programs that test and repair, with an end to the time that each may take.
use crate::{
    log::{cause, say, DEBUG, ERR},
    path, Daemon, Down, FORK, KILLED, LATE,
};
use bu_sys::{
    process::kill,
    signal::{SIGKILL, SIGTERM},
};
use std::{
    fs::File,
    io,
    os::unix::{
        fs::{OpenOptionsExt, PermissionsExt},
        process::{CommandExt, ExitStatusExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

/// EACCES.
const REFUSED: i32 = 13;

/// Where the output of the programs goes while there is no terminal for it.
pub struct Outputs(pub PathBuf);
impl Outputs {
    fn file(&self, kind: &str, stream: &str) -> Stdio {
        File::options()
            .append(true)
            .create(true)
            .mode(0o640)
            .open(self.0.join(format!("{kind}-bin.{stream}")))
            .map_or_else(|_| Stdio::null(), Stdio::from)
    }
}

/// Whether there is no room for another process, as against a program that will not run.
pub fn no_process(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::OutOfMemory)
}

fn executable(program: &Path) -> bool {
    program.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// The programs of a test directory, in the order of their names.
pub fn directory(daemon: &Daemon, name: &[u8]) -> Vec<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt;
    let mut found = Vec::new();
    for entry in std::fs::read_dir(path(name)).into_iter().flatten().flatten() {
        let program = entry.path();
        let shown = program.as_os_str().as_bytes().to_vec();
        if entry.file_name().as_bytes().starts_with(b".") {
            say!(daemon.log, DEBUG, "skipping hidden file ", shown);
        } else if executable(&program) {
            found.push(shown);
        }
    }
    found.sort();
    if daemon.verbose() {
        found.iter().for_each(|p| say!(daemon.log, DEBUG, "adding ", p, " to list of auto-repair binaries"));
    }
    found
}

impl Daemon {
    /// Start a program. It gets no arguments but these, and `kind` names the files that its
    /// output goes to.
    pub fn start(&self, program: &[u8], words: &[&[u8]], kind: &str) -> io::Result<Child> {
        // A name without a slash is a file here, not a command to look for.
        let mut command = Command::new(Path::new(".").join(path(program)));
        command.arg0(path(program)).args(words.iter().map(|word| path(word)));
        if let Some(outputs) = &self.outputs {
            command
                .stdin(Stdio::null())
                .stdout(outputs.file(kind, "stdout"))
                .stderr(outputs.file(kind, "stderr"));
        }
        command.spawn()
    }

    /// Send a signal to a process and to all that descend from it, the farthest first.
    pub fn end_tree(&self, child: &Child, signal: i32) {
        let mut tree = vec![(child.id(), 4u32)];
        let all = self.proc.select(|_| true).unwrap_or_default();
        let mut next = 0;
        while let Some(&(parent, depth)) = tree.get(next) {
            let below = all.iter().filter(|s| s.ppid == parent).map(|s| (s.pid, depth.saturating_sub(1)));
            tree.extend(below);
            next += 1;
        }
        for (pid, depth) in tree.into_iter().rev() {
            if self.verbose() {
                let text = format!("sending signal {signal:2} to PID {pid} (depth {depth})");
                say!(self.log, DEBUG, text);
            }
            let _ = kill(pid as i32, signal);
        }
    }

    /// Repair what failed. The result is that of the program, or the reason for having none.
    pub fn repair(&mut self, program: &[u8], words: &[&[u8]]) -> Result<i32, Down> {
        match path(program).metadata() {
            Err(e) => {
                say!(self.log, ERR, "can't get status of ", program, " (", cause(&e), ")");
                return Ok(e.raw_os_error().unwrap_or(FORK));
            }
            Ok(_) if !executable(path(program)) => {
                say!(self.log, ERR, "program ", program, " is not executable");
                return Ok(REFUSED);
            }
            Ok(_) => (),
        }
        if self.verbose() {
            say!(self.log, DEBUG, "running ", program, ": ", [&[program], words].concat().join(&b' '));
        }
        let mut child = match self.start(program, words, "repair") {
            Ok(child) => child,
            Err(e) if no_process(&e) => {
                say!(self.log, ERR, "process fork failed with error = ", number_and_text(&e));
                return Ok(FORK);
            }
            Err(e) => return Ok(e.raw_os_error().unwrap_or(FORK)),
        };
        let limit = u64::try_from(self.config.repair_timeout).ok().filter(|&n| n > 0);
        let limit = limit.map(Duration::from_secs);
        let Some(status) = self.wait(&mut child, limit)? else {
            self.end_tree(&child, SIGTERM);
            if self.wait(&mut child, Some(Duration::from_secs(1)))?.is_none() {
                self.end_tree(&child, SIGKILL);
                let _ = child.wait();
            }
            say!(self.log, ERR, "child timed out (PID=", child.id().to_string(), ")");
            return Ok(LATE);
        };
        Ok(match status.code() {
            Some(code) => code,
            None => {
                if self.verbose() {
                    let signal = status.signal().unwrap_or_default();
                    let text = format!("child PID={} was terminated by signal {signal}", child.id());
                    say!(self.log, DEBUG, text);
                }
                KILLED
            }
        })
    }

    /// Wait for a program while the device is fed, or until the time is over, or until the
    /// daemon itself has to stop.
    pub fn wait(&mut self, child: &mut Child, limit: Option<Duration>) -> Result<Option<ExitStatus>, Down> {
        let start = Instant::now();
        loop {
            // The only reason for a failure is that nobody is there to wait for any more.
            if let Some(status) = child.try_wait().unwrap_or(Some(ExitStatus::default())) {
                return Ok(Some(status));
            }
            if self.stopped || limit.is_some_and(|limit| start.elapsed() >= limit) {
                return Ok(None);
            }
            self.nap(Duration::from_millis(20))?;
        }
    }
}

pub fn number_and_text(error: &io::Error) -> String {
    let number = error.raw_os_error().unwrap_or_default();
    format!("{number} = '{}'", bu_sys::errno::reason(error))
}
