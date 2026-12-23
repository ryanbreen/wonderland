//! One supervised directory: its files, its process, and what it should do.
use crate::{Fatal, Name};
use bu_service::{
    status::{State, Status},
    tai::Time,
};
use bu_sys::signal::{
    SIGALRM, SIGCONT, SIGHUP, SIGINT, SIGKILL, SIGQUIT, SIGSTOP, SIGTERM, SIGUSR1, SIGUSR2,
};
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, PipeReader, PipeWriter, Read, Write},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::{
            fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
            process::ExitStatusExt,
        },
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus},
    time::{Duration, Instant},
};

/// ./run starts at most once in this time.
const PAUSE: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Goal {
    Up,
    Down,
    Exit,
}

pub struct Service {
    dir: PathBuf,
    control: File,
    /// These stay open: a writer, so the control pipe never reports its end,
    /// a reader that tells sv and svok that runsv is here, and the lock.
    _held: [File; 3],
    state: State,
    child: Option<Child>,
    pub goal: Goal,
    /// Told to start once, which `Goal::Down` alone would not do.
    once: bool,
    paused: bool,
    term: bool,
    since: Time,
    started: Option<Instant>,
}

/// Make supervise/. A link there may point to a directory that is yet to be
/// made, for a service directory on a read-only file system.
fn make_directory(path: &Path) -> io::Result<()> {
    let make = |path: &Path| match DirBuilder::new().mode(0o700).create(path) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        result => result,
    };
    make(path)?;
    match fs::read_link(path) {
        Ok(target) => make(&path.parent().unwrap_or(Path::new(".")).join(target)),
        Err(_) => Ok(()),
    }
}

impl Service {
    pub fn open(dir: &Path) -> Result<Self, Fatal> {
        let place = dir.join("supervise");
        // Messages leave out the leading "./".
        let shown = |name: &str| {
            let path = place.join(name);
            path.strip_prefix(".")
                .unwrap_or(&path)
                .display()
                .to_string()
        };
        let fatal = |what: &str, name: &str, e| Fatal(format!("{what} {}", shown(name)), e);
        make_directory(&place).map_err(|e| fatal("unable to create", "", e))?;
        let lock = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(place.join("lock"))
            .map_err(|e| fatal("unable to open", "lock", e))?;
        bu_sys::lock_exclusive(lock.as_fd()).map_err(|e| fatal("unable to lock", "lock", e))?;
        let pipe = |name: &str, write: bool| {
            let path = place.join(name);
            match bu_sys::make_node(&path, bu_sys::S_IFIFO | 0o600, 0) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => {
                    return Err(fatal("unable to create", name, e))
                }
                _ => (),
            }
            OpenOptions::new()
                .read(!write)
                .write(write)
                .custom_flags(bu_sys::OpenFlags::NONBLOCK as i32)
                .open(path)
                .map_err(|e| fatal("unable to open", name, e))
        };
        // The reader comes first: opening the writer needs one.
        let control = pipe("control", false)?;
        let held = [pipe("control", true)?, pipe("ok", false)?, lock];
        let goal = match dir.join("down").exists() {
            true => Goal::Down,
            false => Goal::Up,
        };
        Ok(Self {
            dir: dir.into(),
            control,
            _held: held,
            state: State::Down,
            child: None,
            goal,
            once: false,
            paused: false,
            term: false,
            since: Time::now(),
            started: None,
        })
    }

    pub fn control(&self) -> BorrowedFd<'_> {
        self.control.as_fd()
    }

    /// The command characters that arrived.
    pub fn commands(&mut self) -> Vec<u8> {
        let mut bytes = [0; 64];
        match self.control.read(&mut bytes) {
            Ok(n) => bytes[..n].to_vec(),
            Err(_) => Vec::new(),
        }
    }

    fn is_log(&self) -> bool {
        self.dir != Path::new(".")
    }

    /// The name of a program here, as messages show it.
    fn shown(&self, program: &str) -> String {
        match self.is_log() {
            true => format!("log/{program}"),
            false => program.into(),
        }
    }

    /// Whether the service has nothing left to do.
    pub fn ended(&self) -> bool {
        self.goal == Goal::Exit && self.state == State::Down
    }

    fn wanted(&self) -> bool {
        self.state == State::Down && (self.goal == Goal::Up || self.once)
    }

    /// When ./run should start next.
    pub fn due(&self) -> Option<Instant> {
        self.wanted()
            .then(|| self.started.map_or_else(Instant::now, |at| at + PAUSE))
    }

    /// Write the status files. Each is replaced whole, so a reader never sees
    /// half of one.
    pub fn record(&self, name: &Name) {
        let pid = self.child.as_ref().map_or(0, Child::id);
        let status = Status {
            since: self.since,
            pid,
            paused: self.paused,
            want: match self.goal {
                Goal::Up => b'u',
                Goal::Down | Goal::Exit => b'd',
            },
            term: self.term,
            state: self.state,
        };
        let mut text = String::from(match self.state {
            State::Down => "down",
            State::Run => "run",
            State::Finish => "finish",
        });
        if self.paused {
            text += ", paused";
        }
        if self.term {
            text += ", got TERM";
        }
        if self.state != State::Down {
            text += match self.goal {
                Goal::Up => "",
                Goal::Down => ", want down",
                Goal::Exit => ", want exit",
            };
        }
        text.push('\n');
        let number = match pid {
            0 => String::new(),
            pid => format!("{pid}\n"),
        };
        let files = [
            ("pid", number.as_bytes()),
            ("stat", text.as_bytes()),
            ("status", &status.pack()),
        ];
        for (file, bytes) in files {
            let path = self.dir.join("supervise").join(file);
            let new = path.with_extension("new");
            let written = File::create(&new)
                .and_then(|mut out| {
                    out.set_permissions(fs::Permissions::from_mode(0o644))?;
                    out.write_all(bytes)
                })
                .and_then(|()| fs::rename(&new, &path));
            if let Err(e) = written {
                name.warning(
                    &format!(
                        "unable to write {}",
                        self.shown(&format!("supervise/{file}"))
                    ),
                    &e,
                );
            }
        }
    }

    fn enter(&mut self, state: State, name: &Name) {
        self.state = state;
        self.since = Time::now();
        self.paused = false;
        self.term = false;
        self.record(name);
    }

    /// Take an ended process, and start what comes next.
    pub fn advance(
        &mut self,
        name: &Name,
        input: Option<&PipeReader>,
        output: Option<&PipeWriter>,
    ) {
        while let Some(child) = &mut self.child {
            let ended = match child.try_wait() {
                Ok(Some(status)) => status,
                Ok(None) => return,
                Err(e) => {
                    name.warning("unable to wait for a process", &e);
                    return;
                }
            };
            self.child = None;
            if self.state == State::Run {
                let code = ended.code().unwrap_or(-1);
                self.finish(name, [code, wait_byte(ended)], output);
            } else {
                self.enter(State::Down, name);
            }
        }
        if self.started.is_none() && !self.wanted() {
            // The first look at a service that stays down.
            self.record(name);
        }
        if self.due().is_some_and(|at| at <= Instant::now()) {
            self.once = false;
            self.run(name, input, output);
        }
    }

    fn command_for(&self, program: &str, output: Option<&PipeWriter>) -> io::Result<Command> {
        let mut cmd = Command::new(program);
        cmd.current_dir(&self.dir);
        if let Some(output) = output {
            cmd.stdout(output.try_clone()?);
        }
        Ok(cmd)
    }

    fn run(&mut self, name: &Name, input: Option<&PipeReader>, output: Option<&PipeWriter>) {
        self.custom(b'u', name);
        self.started = Some(Instant::now());
        let started = self.command_for("./run", output).and_then(|mut cmd| {
            if let Some(input) = input {
                cmd.stdin(input.try_clone()?);
            }
            cmd.spawn()
        });
        match started {
            Ok(child) => {
                self.child = Some(child);
                self.enter(State::Run, name);
            }
            Err(e) => {
                name.fatal(&format!("unable to start {}", self.shown("./run")), &e);
                self.finish(name, [111, 0], output);
            }
        }
    }

    fn finish(&mut self, name: &Name, ended: [i32; 2], output: Option<&PipeWriter>) {
        if !self.dir.join("finish").exists() {
            return self.enter(State::Down, name);
        }
        let started = self.command_for("./finish", output).and_then(|mut cmd| {
            cmd.args(ended.map(|n| n.to_string()));
            cmd.spawn()
        });
        match started {
            Ok(child) => {
                self.child = Some(child);
                self.enter(State::Finish, name);
            }
            Err(e) => {
                name.fatal(&format!("unable to start {}", self.shown("./finish")), &e);
                self.enter(State::Down, name);
            }
        }
    }

    /// Run control/C, and tell whether it took the command over.
    fn custom(&self, command: u8, name: &Name) -> bool {
        let program = format!("control/{}", char::from(command));
        let runnable =
            |found: fs::Metadata| found.is_file() && found.permissions().mode() & 0o111 != 0;
        if self.is_log() || !fs::metadata(&program).is_ok_and(runnable) {
            return false;
        }
        match Command::new(format!("./{program}")).status() {
            Ok(status) => status.success(),
            Err(e) => {
                name.warning(&format!("unable to run ./{program}"), &e);
                false
            }
        }
    }

    fn signal(&mut self, signal: i32, name: &Name) {
        let running = self.child.as_ref().filter(|_| self.state == State::Run);
        // KILL also ends a ./finish that hangs, which nothing else would.
        let running = running.or(self.child.as_ref().filter(|_| signal == SIGKILL));
        // The child isn't waited for yet, so its number is still its own.
        if let Some(child) = running {
            match bu_sys::process::kill(child.id() as i32, signal) {
                Ok(()) => self.term |= signal == SIGTERM,
                Err(e) => name.warning("unable to send a signal", &e),
            }
        }
    }

    /// Stop ./run for the commands d and x.
    fn stop(&mut self, command: u8, name: &Name) {
        if self.state == State::Run {
            if !self.custom(b't', name) {
                self.signal(SIGTERM, name);
            }
            self.signal(SIGCONT, name);
            self.paused = false;
            self.custom(command, name);
        }
    }

    pub fn command(&mut self, command: u8, name: &Name) {
        let running = self.state == State::Run;
        let signal = match command {
            b'a' => SIGALRM,
            b'h' => SIGHUP,
            b'i' => SIGINT,
            b'q' => SIGQUIT,
            b'1' => SIGUSR1,
            b'2' => SIGUSR2,
            b't' => SIGTERM,
            b'k' => SIGKILL,
            b'p' => SIGSTOP,
            b'c' => SIGCONT,
            b'u' if self.goal != Goal::Exit => {
                self.goal = Goal::Up;
                return self.record(name);
            }
            b'o' if self.goal != Goal::Exit => {
                self.goal = Goal::Down;
                self.once |= self.state == State::Down;
                return self.record(name);
            }
            b'd' | b'x' => {
                self.goal = match command {
                    // An exit that has begun isn't taken back.
                    b'd' if self.goal != Goal::Exit => Goal::Down,
                    _ => Goal::Exit,
                };
                self.once = false;
                self.stop(command, name);
                return self.record(name);
            }
            _ => return,
        };
        if running && self.custom(command, name) {
            return;
        }
        self.signal(signal, name);
        if running {
            match command {
                b'p' => self.paused = true,
                b'c' => self.paused = false,
                _ => (),
            }
        }
        self.record(name);
    }
}

/// The low byte of the status word: the signal that ended the process, with
/// 128 added for a core dump.
fn wait_byte(status: ExitStatus) -> i32 {
    status.into_raw() & 0xff
}
