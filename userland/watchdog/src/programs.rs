//! Programs that test and repair, with an end to the time that each may take.
use crate::{
    log::{cause, say, DEBUG, ERR},
    path, Daemon, Down, FORK, KILLED, LATE,
};
use bu_proc::{Proc, Stat};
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

// Fields of proc_pid_stat(5): the process group, the session, and the time of the start.
const GROUP: usize = 5;
const SESSION: usize = 6;
const START: usize = 22;

/// A process, which its number alone does not tell from a later one.
type Known = (u32, Option<i128>);
fn known(stat: &Stat) -> Known {
    (stat.pid, stat.field(START))
}
fn in_group(stat: &Stat, id: u32) -> bool {
    stat.field(GROUP) == Some(id.into())
}

/// The process group of a test. POSIX lets nobody else have its number while a process is in
/// it, so it is still the same group as long as one of those from the last look is there.
pub struct Group {
    pub id: u32,
    pub members: Vec<Known>,
}
impl Group {
    /// What is left in the group of a test that was waited for just now.
    fn left(proc: &Proc, id: u32) -> Option<Self> {
        // Most tests leave nothing, and to ask for that costs less than to look at every process.
        kill(-(id as i32), 0).ok()?;
        let session = bu_sys::shell::session_of(0).ok()?;
        let is_ours = |stat: &Stat| in_group(stat, id) && stat.field(SESSION) == Some(session.into());
        let members: Vec<_> = proc.select(is_ours).ok()?.iter().map(known).collect();
        // With a new process of that number, it is no longer the group of the test.
        let is_old = !members.is_empty() && members.iter().all(|&(pid, _)| pid != id);
        is_old.then_some(Self { id, members })
    }
    /// Whether something of the test still runs in it, among all these processes.
    pub fn runs(&mut self, all: &[Stat]) -> bool {
        let found: Vec<_> = all.iter().filter(|stat| in_group(stat, self.id)).collect();
        if !found.iter().any(|stat| self.members.contains(&known(stat))) {
            return false;
        }
        self.members = found.iter().map(|stat| known(stat)).collect();
        found.iter().any(|stat| stat.state != b'Z')
    }
    fn signal(&self, signal: i32) {
        let _ = kill(-(self.id as i32), signal);
    }
}

/// A test that was started, for the rounds and for its clock.
pub struct Trial {
    pub child: Child,
    pub ended: Option<ExitStatus>,
    pub late: bool,
    pub left: Option<Group>,
}
impl Trial {
    pub fn new(child: Child) -> Self {
        Self { child, ended: None, late: false, left: None }
    }
    /// Whether it has ended. What it left is looked for at once, while the number of its group
    /// cannot be another's yet.
    pub fn ended(&mut self, proc: &Proc) -> bool {
        if self.ended.is_none() {
            self.ended = self.child.try_wait().ok().flatten();
            if self.ended.is_some() {
                self.left = Group::left(proc, self.child.id());
            }
        }
        self.ended.is_some()
    }
    /// Wait for it after SIGKILL.
    pub fn reap(&mut self, proc: &Proc) {
        soon(|| self.ended(proc));
    }
}

/// The only reason for a failure is that nobody is there to wait for any more.
fn ended(child: &mut Child) -> bool {
    !matches!(child.try_wait(), Ok(None))
}
/// Wait for a program that got SIGKILL, but not for one that a dead disk or server holds.
fn soon(mut ended: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ended() && start.elapsed() < Duration::from_millis(200) {
        std::thread::sleep(Duration::from_millis(2));
    }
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
        // What a test leaves is found by its group. What a repair leaves is often a service.
        if kind == "test" {
            command.process_group(0);
        }
        if let Some(outputs) = &self.outputs {
            command
                .stdin(Stdio::null())
                .stdout(outputs.file(kind, "stdout"))
                .stderr(outputs.file(kind, "stderr"));
        }
        self.spawn(command)
    }
    /// Start what must not have the blocked signals and the privileges of this daemon.
    pub fn spawn(&self, mut command: Command) -> io::Result<Child> {
        bu_sys::launch::ordinary(&mut command, self.blocked, self.score);
        command.spawn()
    }

    pub fn processes(&self) -> Vec<Stat> {
        self.proc.select(|_| true).unwrap_or_default()
    }
    /// Send a signal to a process that was not waited for yet, to all that descend from it, the
    /// farthest first, and to the group that it leads. This gives all of them.
    pub fn end_tree(&self, child: &Child, signal: i32) -> Vec<Known> {
        let mut tree = vec![(child.id(), 4u32)];
        let all = self.processes();
        let mut found: Vec<_> = all.iter().filter(|stat| stat.pid == child.id()).map(known).collect();
        let mut next = 0;
        while let Some(&(parent, depth)) = tree.get(next) {
            for stat in all.iter().filter(|stat| stat.ppid == parent) {
                tree.push((stat.pid, depth.saturating_sub(1)));
                found.push(known(stat));
            }
            next += 1;
        }
        // One whose own parent has ended is only in the group.
        for stat in all.iter().filter(|stat| in_group(stat, child.id())) {
            if !found.contains(&known(stat)) {
                tree.push((stat.pid, 3));
                found.push(known(stat));
            }
        }
        for (pid, depth) in tree.into_iter().rev() {
            if self.verbose() {
                let text = format!("sending signal {signal:2} to PID {pid} (depth {depth})");
                say!(self.log, DEBUG, text);
            }
            let _ = kill(pid as i32, signal);
        }
        found
    }

    /// Ask programs and groups to end, and kill what is left of them after a second.
    pub fn finish(&mut self, children: &mut [&mut Child], mut groups: Vec<Group>) {
        let all = self.processes();
        groups.retain_mut(|group| group.runs(&all));
        groups.iter().for_each(|group| group.signal(SIGTERM));
        let mut trees = Vec::new();
        for child in children.iter() {
            let members = self.end_tree(child, SIGTERM);
            trees.extend_from_slice(&members);
            groups.push(Group { id: child.id(), members });
        }
        // The number of one that has ended may already be another's.
        let runs = |stat: &Stat| stat.state != b'Z' && trees.contains(&known(stat));
        let end = Instant::now() + Duration::from_secs(1);
        loop {
            let mut waits = false;
            for child in children.iter_mut() {
                waits |= !ended(child);
            }
            let all = self.processes();
            groups.retain_mut(|group| group.runs(&all));
            if !waits && groups.is_empty() && !all.iter().any(runs) {
                return;
            }
            if Instant::now() >= end {
                groups.iter().for_each(|group| group.signal(SIGKILL));
                for stat in all.iter().filter(|stat| runs(stat)) {
                    let _ = kill(stat.pid as i32, SIGKILL);
                }
                break;
            }
            // A signal to stop the daemon counts here too.
            let _ = self.nap(Duration::from_millis(20));
        }
        for child in children {
            if !ended(child) {
                self.end_tree(child, SIGKILL);
                soon(|| ended(child));
            }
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
        let status = match self.wait(&mut child, limit) {
            Ok(Some(status)) => status,
            result => {
                self.finish(&mut [&mut child], Vec::new());
                result?;
                if !self.stopped {
                    say!(self.log, ERR, "child timed out (PID=", child.id().to_string(), ")");
                }
                return Ok(LATE);
            }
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
