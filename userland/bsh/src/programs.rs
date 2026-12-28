//! Programs: how they start, where their input and output go, and how the shell waits for them.
use crate::{
    session::{path, Shell, PATH},
    text::{shown, Bytes},
    traps::{Action, EXIT},
};
use bu_diag::{file_error, CANNOT_EXECUTE, NOT_FOUND};
use bu_jobs::{exit_status, path::Found, Job, State};
use bu_js::{Handle, Value, Vm};
use bu_sys::{
    check_access,
    screen::poll_input,
    shell::{self as sys, Fork},
    signal::{
        sigaction, signame, Sigaction, Signal, SignalSet, SIGCHLD, SIGHUP, SIGINT, SIGPIPE,
        SIGQUIT, SIGTERM, SIGTSTP, SIGTTIN, SIGTTOU, SIGWINCH, SIG_IGN,
    },
    terminal::poll_any,
    Access,
};
use std::{
    cell::{Cell, RefCell},
    ffi::{CStr, CString},
    io,
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, IntoRawFd, OwnedFd},
        unix::{fs::FileTypeExt, process::ExitStatusExt},
    },
    process::ExitStatus,
    rc::Rc,
    time::Duration,
};

/// execve(2) ENOEXEC and EAGAIN, whose numbers are the same on these systems.
const ENOEXEC: i32 = 8;
/// The longest wait that a signal just before it could make too long.
const LOOK: Duration = Duration::from_millis(100);
const CHUNK: usize = 1 << 16;

/// Where the output of a program goes.
#[derive(Clone, Debug, PartialEq)]
pub enum To {
    /// To the script.
    Script,
    /// To where that of the shell goes.
    Same,
    Null,
    /// To a file, at its end if asked.
    File(Bytes, bool),
    /// Standard error, to where standard output goes.
    Output,
}
#[derive(Clone, Debug, PartialEq)]
pub enum From {
    Same,
    Null,
    Text(Bytes),
    File(Bytes),
}

/// A file for one descriptor of a program.
pub enum Opened {
    File(OwnedFd),
    /// The one that another descriptor has by then.
    Same(i32),
    /// One by its name, and how to write there, or nothing to read. The program's own process
    /// opens it: a FIFO, because that can wait for somebody else, and what comes after a FIFO,
    /// because that must not be emptied before.
    Later(Bytes, Option<bool>),
}
impl Opened {
    /// The file that a program reads. It comes after others, of which one can be a FIFO.
    pub fn input(name: &[u8], after_fifo: bool) -> io::Result<Self> {
        match after_fifo || waits(name, Access::READ) {
            true => Ok(Self::Later(name.to_vec(), None)),
            false => open_input(name).map(Self::File),
        }
    }
    /// The file that a program writes, at its end if asked.
    pub fn output(name: &[u8], append: bool, after_fifo: bool) -> io::Result<Self> {
        match after_fifo || waits(name, Access::WRITE) {
            true => Ok(Self::Later(name.to_vec(), Some(append))),
            false => open_output(name, append).map(Self::File),
        }
    }
    fn is_later(&self) -> bool {
        matches!(self, Self::Later(..))
    }
}
/// The files of a program that the options of a call name, and those of its line. The latter count
/// more, so they come to their descriptors last, but they were opened first.
type Files<'a> = [&'a [(i32, Opened)]; 2];
/// Open what `Opened::Later` names.
fn open_later(name: &[u8], append: Option<bool>) -> io::Result<OwnedFd> {
    match append {
        Some(append) => open_output(name, append),
        None => open_input(name),
    }
}
/// Whether to open a file can wait for somebody else. A FIFO that is not for us fails at once.
fn waits(name: &[u8], mode: u32) -> bool {
    std::fs::metadata(path(name)).is_ok_and(|about| about.file_type().is_fifo())
        && check_access(name, mode).is_ok()
}
pub struct Stage {
    pub words: Vec<Bytes>,
    /// The descriptors that differ from those of the shell, in this order.
    pub files: Vec<(i32, Opened)>,
}
impl Stage {
    pub fn new(words: Vec<Bytes>) -> Self {
        Self {
            words,
            files: Vec::new(),
        }
    }
    /// Whether one of its files is for the program's own process to open.
    pub fn opens_later(&self) -> bool {
        self.files.iter().any(|(_, file)| file.is_later())
    }
}

/// Programs to start, with a pipe from each one to the next.
pub struct Order {
    pub stages: Vec<Stage>,
    pub input: From,
    pub output: To,
    pub errors: To,
    pub directory: Option<Bytes>,
    pub variables: Option<Rc<Vec<CString>>>,
    /// The command as the list of jobs shows it.
    pub text: Bytes,
    /// Whether the terminal is for these from the start.
    pub front: bool,
    /// Whether the script lets them run and goes on.
    pub background: bool,
    /// What the last program can read from a descriptor above the standard ones.
    pub values: Option<(i32, Bytes)>,
}
impl Order {
    pub fn new(stages: Vec<Stage>) -> Self {
        let words = |stage: &Stage| stage.words.join(&b' ');
        let text = stages
            .iter()
            .map(words)
            .collect::<Vec<_>>()
            .join(&b" | "[..]);
        Self {
            stages,
            input: From::Same,
            output: To::Same,
            errors: To::Same,
            directory: None,
            variables: None,
            text,
            front: true,
            background: false,
            values: None,
        }
    }
}

/// How programs ended.
#[derive(Clone, Debug, Default)]
pub struct Ended {
    pub status: i32,
    pub signal: Option<&'static str>,
    /// What came from standard output and from standard error.
    pub texts: [Bytes; 2],
}

struct Feed {
    pipe: OwnedFd,
    text: Bytes,
    at: usize,
}

/// Programs that were started.
pub struct Run {
    pub pid: i32,
    pub background: bool,
    /// Whether the script gets bytes, and no strings.
    pub raw: Cell<bool>,
    /// The promise that the script has.
    pub promise: RefCell<Option<Handle>>,
    pub ended: RefCell<Option<Ended>>,
    /// The job, unless it is in the list, where it has this number.
    job: RefCell<Option<Job>>,
    pub number: Cell<usize>,
    pipes: RefCell<[Option<OwnedFd>; 2]>,
    texts: RefCell<[Bytes; 2]>,
    feeds: RefCell<Vec<Feed>>,
}

impl Run {
    pub fn is_done(&self) -> bool {
        self.ended.borrow().is_some()
    }
    /// Neither give it input nor take its output any more.
    pub fn let_go(&self) {
        self.feeds.take();
        self.pipes.take();
    }
    /// Whether some of its input has not gone to it.
    pub fn has_feed(&self) -> bool {
        !self.feeds.borrow().is_empty()
    }
    fn has_pipes(&self) -> bool {
        self.pipes.borrow().iter().any(Option::is_some)
    }
}

/// Why the shell stopped to wait.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Broken {
    /// Ctrl-C ended the program, or came to the shell.
    Interrupted,
    /// Ctrl-Z stopped it, and it is in the list of jobs.
    Stopped,
}

fn open(name: &[u8], flags: u32) -> io::Result<OwnedFd> {
    let name = CString::new(name).map_err(|_| io::Error::other("the name has a NUL"))?;
    sys::open(&name, flags)
}
pub fn open_output(name: &[u8], append: bool) -> io::Result<OwnedFd> {
    let how = if append { sys::O_APPEND } else { sys::O_TRUNC };
    open(name, sys::O_WRONLY | sys::O_CREAT | how)
}
pub fn open_input(name: &[u8]) -> io::Result<OwnedFd> {
    open(name, sys::O_RDONLY)
}

/// A status as wait(2) gives it.
fn status_of(code: u8) -> ExitStatus {
    ExitStatus::from_raw(i32::from(code) << 8)
}

impl Shell {
    // Starting.

    /// The directories in `PATH`. Without the variable they are the usual ones, because an empty
    /// list would be the current directory.
    pub fn search_list(&self) -> Bytes {
        self.variable(b"PATH").unwrap_or_else(|| PATH.to_vec())
    }
    /// Where a program is, by the directories in `PATH`.
    pub fn find_program(&self, name: &[u8]) -> Found {
        bu_jobs::path::search(name, &self.search_list())
    }

    /// Start programs. An error is one of the files, or of the system.
    pub fn start(&self, mut order: Order) -> Result<Rc<Run>, String> {
        let told =
            |name: &[u8], error: io::Error| format!("{}: {}", shown(name), file_error(&error));
        let failed = |error: io::Error| format!("cannot start a program: {}", file_error(&error));
        self.flush();
        let mut feeds = Vec::new();
        let mut feed = |text| {
            let (read, write) = io::pipe().map_err(failed)?;
            let pipe = OwnedFd::from(write);
            bu_sys::nonblocking(pipe.as_fd()).map_err(failed)?;
            feeds.push(Feed { pipe, text, at: 0 });
            Ok::<_, String>(OwnedFd::from(read))
        };
        if let (Some((fd, text)), Some(last)) = (order.values.take(), order.stages.last_mut()) {
            // The number that it has here must not be one that the program gets.
            let read = sys::duplicate_owned(feed(text)?.as_fd()).map_err(failed)?;
            last.files.push((fd, Opened::File(read)));
        }
        // What one program opens stays in order. Several do not wait for each other, and share the
        // file for their errors, so the shell opens that.
        let single = order.stages.len() == 1;
        let later = order.stages.first().is_some_and(Stage::opens_later);
        let mut input = match order.input {
            From::Same => None,
            From::Null => Some(Opened::File(open_input(b"/dev/null").map_err(failed)?)),
            From::File(name) => Some(Opened::input(&name, later).map_err(|e| told(&name, e))?),
            From::Text(text) => Some(Opened::File(feed(text)?)),
        };
        let mut later = order.stages.last().is_some_and(Stage::opens_later)
            || single && input.as_ref().is_some_and(Opened::is_later);
        let mut pipes = [None, None];
        let mut takes = |to: &To, which: usize, later: bool| -> Result<Option<Opened>, String> {
            Ok(Some(match to {
                To::Same => return Ok(None),
                To::Null => Opened::File(open_output(b"/dev/null", true).map_err(failed)?),
                To::File(name, append) => {
                    Opened::output(name, *append, later).map_err(|e| told(name, e))?
                }
                To::Output => Opened::Same(1),
                To::Script => {
                    let (read, write) = io::pipe().map_err(failed)?;
                    let read = OwnedFd::from(read);
                    bu_sys::nonblocking(read.as_fd()).map_err(failed)?;
                    pipes[which] = Some(read);
                    Opened::File(write.into())
                }
            }))
        };
        let mut output = takes(&order.output, 0, later)?;
        later = single && (later || output.as_ref().is_some_and(Opened::is_later));
        let errors = takes(&order.errors, 1, later)?;
        let variables = order
            .variables
            .unwrap_or_else(|| self.variables.borrow_mut().copy());
        let mut job = Job::new(order.text.into());
        job.terminal = order.front && self.control.get() && {
            let terminal = self.terminal.borrow();
            terminal.has_group(sys::own_group())
        };
        let count = order.stages.len();
        for (i, stage) in order.stages.into_iter().enumerate() {
            let mut files = Vec::new();
            if let Some(input) = input.take() {
                files.push((0, input));
            }
            if i + 1 < count {
                let (read, write) = io::pipe().map_err(failed)?;
                input = Some(Opened::File(read.into()));
                files.push((1, Opened::File(write.into())));
            } else {
                files.extend(output.take().map(|file| (1, file)));
            }
            match &errors {
                Some(Opened::File(file)) => {
                    let copy = file.try_clone().map_err(failed)?;
                    files.push((2, Opened::File(copy)));
                }
                Some(Opened::Same(fd)) => files.push((2, Opened::Same(*fd))),
                Some(Opened::Later(name, how)) => {
                    files.push((2, Opened::Later(name.clone(), *how)));
                }
                None => {}
            }
            let files: Files = [&files, &stage.files];
            let place = order.directory.as_deref();
            match self.start_one(&stage.words, files, place, &variables, &mut job) {
                Ok(pid) => job.join(pid),
                Err((message, status)) => {
                    // It goes to where the program would have written it.
                    let last = |own: i32| {
                        let mut all = files.into_iter().flatten().rev();
                        all.find(|(fd, _)| *fd == own)
                    };
                    let start = last(2);
                    let fd = match start {
                        Some((_, Opened::File(file))) => file.as_raw_fd(),
                        Some((_, Opened::Same(1))) => match last(1) {
                            Some((_, Opened::File(file))) => file.as_raw_fd(),
                            _ => 1,
                        },
                        Some((_, Opened::Same(fd))) => *fd,
                        Some((_, Opened::Later(..))) | None => 2,
                    };
                    let _ = crate::session::write_all(fd, format!("bsh: {message}\n").as_bytes());
                    job.processes.push(bu_jobs::Process {
                        pid: 0,
                        state: State::Ended(Some(status_of(status))),
                    });
                }
            }
        }
        let run = Rc::new(Run {
            pid: job.last(),
            background: order.background,
            raw: Cell::new(false),
            promise: RefCell::new(None),
            ended: RefCell::new(None),
            job: RefCell::new(Some(job)),
            number: Cell::new(0),
            pipes: RefCell::new(pipes),
            texts: RefCell::default(),
            feeds: RefCell::new(feeds),
        });
        self.runs.borrow_mut().push(run.clone());
        // Most input fits into the pipe at once.
        self.move_feeds(&run);
        Ok(run)
    }

    /// Start one program. An error is a message, and the status that goes with it.
    fn start_one(
        &self,
        words: &[Bytes],
        files: Files,
        place: Option<&[u8]>,
        variables: &[CString],
        job: &mut Job,
    ) -> Result<i32, (String, u8)> {
        let name = shown(&words[0]);
        // The variables can be others than those of the shell, and `PATH` one of them.
        let mut list = variables.iter().map(|own| own.to_bytes());
        let list = list.find_map(|own| own.strip_prefix(b"PATH="));
        let list = list.unwrap_or(PATH);
        let own = match bu_jobs::path::search_from(place.unwrap_or_default(), &words[0], list) {
            Found::Path(own) => own,
            Found::Denied(own) => {
                let own = shown(&own);
                return Err((format!("{own}: Permission denied"), CANNOT_EXECUTE));
            }
            Found::Nothing => return Err((format!("{name}: command not found"), NOT_FOUND)),
        };
        let strings: Result<Vec<_>, _> = words.iter().cloned().map(CString::new).collect();
        let (Ok(words), Ok(own)) = (strings, CString::new(own)) else {
            return Err((format!("{name}: an argument has a NUL"), CANNOT_EXECUTE));
        };
        // Only a copy of the shell can go to another directory: the way back could be closed.
        let direct = sys::STARTS
            && !self.interactive.get()
            && place.is_none()
            && !self.ignores_children()
            && !files
                .into_iter()
                .flatten()
                .any(|(fd, file)| *fd > 2 || file.is_later());
        let result = if direct {
            self.start_here(&own, &words, files, variables)
        } else {
            self.start_copy(&own, &words, files, place, variables, job)
        };
        result.map_err(|error| why(&own, &error))
    }

    /// Start a program without a copy of the shell, which lends it its own descriptors.
    fn start_here(
        &self,
        own: &CStr,
        words: &[CString],
        files: Files,
        variables: &[CString],
    ) -> io::Result<i32> {
        let Ok(standard) = self.copies() else {
            // One of them is closed, and only a copy of the shell can start with it closed.
            let mut job = Job::new([].into());
            return self.start_copy(own, words, files, None, variables, &mut job);
        };
        let mut set = SignalSet::default();
        if !self.ignores_pipe.get() {
            set.insert(Signal::PIPE);
        }
        let moved = put(&open_rest(files).0);
        let endings = self.endings();
        let start = |own: &CStr, words: &[CString]| sys::start(own, words, variables, set, endings);
        let result = moved.and_then(|()| match start(own, words) {
            Err(error) if error.raw_os_error() == Some(ENOEXEC) => {
                let words = [&[c"sh".to_owned(), own.to_owned()], &words[1..]].concat();
                start(c"/bin/sh", &words)
            }
            result => result,
        });
        for (fd, _) in files.into_iter().flatten() {
            // The shell had it, so it can have it again.
            let _ = sys::replace(standard[*fd as usize].as_raw_fd(), *fd);
        }
        result
    }
    /// Copies of the standard descriptors, for the way back.
    fn copies(&self) -> io::Result<Rc<[OwnedFd; 3]>> {
        if let Some(own) = &*self.standard.borrow() {
            return Ok(own.clone());
        }
        let own = sys::duplicate_number;
        let made = Rc::new([own(0)?, own(1)?, own(2)?]);
        *self.standard.borrow_mut() = Some(made.clone());
        Ok(made)
    }
    /// Do something in the shell itself while its standard descriptors are these files.
    pub fn with_files<T>(&self, files: &[(i32, Opened)], f: impl FnOnce() -> T) -> io::Result<T> {
        if files.is_empty() {
            return Ok(f());
        }
        self.flush();
        let old = self.copies()?;
        // A higher number can be one that the shell uses, so none of them changes.
        let mut places: Vec<(i32, i32)> = Vec::new();
        let mut later = Vec::new();
        for (fd, file) in files {
            let from = match file {
                Opened::File(file) => file.as_raw_fd(),
                Opened::Later(name, how) => {
                    let file = open_later(name, *how).map_err(|error| {
                        let why = file_error(&error);
                        io::Error::other(format!("{}: {why}", shown(name)))
                    })?;
                    later.push(file);
                    later[later.len() - 1].as_raw_fd()
                }
                Opened::Same(of) => {
                    let known = places.iter().rev().find(|(own, _)| own == of);
                    // Whether a higher one is open was seen when the line was read.
                    let first = || old.get(*of as usize).map_or(*of, |own| own.as_raw_fd());
                    known.map_or_else(first, |(_, from)| *from)
                }
            };
            places.push((*fd, from));
        }
        let mut moved = Ok(());
        for fd in 0..=2 {
            if let Some((_, from)) = places.iter().rev().find(|(own, _)| *own == fd) {
                moved = moved.and_then(|()| sys::replace(*from, fd));
            }
        }
        // A program that starts meanwhile comes back to these, and not to the old ones.
        self.standard.take();
        let failed = self.out.set_failed(false);
        let result = moved.map(|()| f());
        self.flush();
        self.out.set_failed(failed);
        for (own, fd) in old.iter().zip(0..) {
            // The shell had it, so it can have it again.
            let _ = sys::replace(own.as_raw_fd(), fd);
        }
        self.standard.replace(Some(old));
        result
    }

    /// Start a program in a copy of the shell, which can choose its process group first.
    fn start_copy(
        &self,
        own: &CStr,
        words: &[CString],
        files: Files,
        place: Option<&[u8]>,
        variables: &[CString],
        job: &mut Job,
    ) -> io::Result<i32> {
        let control = self.control.get();
        let mut waits = SignalSet::default();
        let trapped = self.trapped();
        let usual = [SIGINT, SIGTERM, SIGTSTP, SIGCHLD, SIGHUP];
        let numbers = usual.iter().chain(&trapped);
        numbers
            .filter_map(|number| Signal::from_number(*number))
            .for_each(|signal| waits.insert(signal));
        // A signal between the copy and its own actions waits.
        let old = waits.block()?;
        let result = sys::fork();
        if let (true, Ok(fork)) = (control, &result) {
            // Both sides do this, so neither can be too early.
            let pid = match fork {
                Fork::Child => std::process::id() as i32,
                Fork::Parent(pid) => *pid,
            };
            let group = *job.group.get_or_insert(pid);
            let _ = sys::set_group(pid, group);
            if job.terminal {
                self.terminal.borrow().give_to(group);
            }
        }
        let child = match result {
            Ok(Fork::Child) => own,
            result => {
                old.restore()?;
                return result.map(|fork| match fork {
                    Fork::Parent(pid) => pid,
                    Fork::Child => 0,
                });
            }
        };
        let known = [
            SIGINT, SIGQUIT, SIGTERM, SIGTSTP, SIGTTIN, SIGTTOU, SIGCHLD, SIGWINCH, SIGHUP,
        ];
        for number in known.into_iter().chain(trapped).filter(|own| *own != EXIT) {
            // What the user or the caller of a script chose to ignore stays so. A session chose for
            // itself. A function of the shell would take the signal from the program.
            let chosen = matches!(self.trap(number).as_deref(), Some(Action::Ignore));
            let own = self.interactive.get() && number != SIGHUP && !chosen;
            let mut now = Sigaction::default_action();
            let known = sigaction(number, None, Some(&mut now));
            if number == SIGCHLD && chosen {
                let _ = sigaction(number, Some(&Sigaction::ignore()), None);
            } else if own || known.is_ok() && now.handler != SIG_IGN {
                let _ = sigaction(number, Some(&Sigaction::default_action()), None);
            }
        }
        if !self.ignores_pipe.get() {
            let _ = sigaction(SIGPIPE, Some(&Sigaction::default_action()), None);
        }
        let _ = old.restore();
        // Before the program changes to its directory, because the names are from here.
        let (files, failed) = open_rest(files);
        if let Some((name, error)) = failed {
            let _ = put(&files);
            let message = format!("bsh: {}: {}\n", shown(name), file_error(&error));
            let _ = crate::session::write_all(2, message.as_bytes());
            std::process::exit(1);
        }
        if let Some(Err(error)) = place.map(|place| std::env::set_current_dir(path(place))) {
            let place = shown(place.unwrap_or_default());
            let message = format!("bsh: {place}: {}\n", file_error(&error));
            let _ = put(&files);
            let _ = crate::session::write_all(2, message.as_bytes());
            std::process::exit(CANNOT_EXECUTE.into());
        }
        let error = match put(&files) {
            Ok(()) => sys::execute(child, words, variables),
            Err(error) => error,
        };
        let error = if error.raw_os_error() == Some(ENOEXEC) {
            let words = [&[c"sh".to_owned(), own.to_owned()], &words[1..]].concat();
            sys::execute(c"/bin/sh", &words, variables)
        } else {
            error
        };
        let (message, status) = why(own, &error);
        let _ = crate::session::write_all(2, format!("bsh: {message}\n").as_bytes());
        std::process::exit(status.into())
    }

    /// Let a program take the place of the shell. This comes back only if it cannot.
    pub fn become_program(&self, words: Vec<Bytes>) -> i32 {
        self.flush();
        let (message, status) = match self.find_program(&words[0]) {
            Found::Path(own) => {
                let strings: Result<Vec<_>, _> = words.iter().cloned().map(CString::new).collect();
                match (strings, CString::new(own)) {
                    (Ok(words), Ok(own)) => {
                        let variables = self.variables.borrow_mut().copy();
                        let error = sys::execute(&own, &words, &variables);
                        if error.raw_os_error() == Some(ENOEXEC) {
                            let words = [&[c"sh".to_owned(), own], &words[1..]].concat();
                            why(c"/bin/sh", &sys::execute(c"/bin/sh", &words, &variables))
                        } else {
                            why(&own, &error)
                        }
                    }
                    _ => ("argument contains NUL".into(), CANNOT_EXECUTE),
                }
            }
            Found::Denied(own) => {
                let message = format!("{}: Permission denied", shown(&own));
                (message, CANNOT_EXECUTE)
            }
            Found::Nothing => {
                let message = format!("{}: command not found", shown(&words[0]));
                (message, NOT_FOUND)
            }
        };
        self.complain(&message);
        status.into()
    }

    // Waiting.

    /// Do something with the job of these programs, wherever it is.
    pub fn with_job<T>(&self, run: &Run, f: impl FnOnce(&mut Job) -> T) -> Option<T> {
        if let Some(job) = &mut *run.job.borrow_mut() {
            return Some(f(job));
        }
        let mut jobs = self.jobs.borrow_mut();
        let index = jobs.index(run.number.get())?;
        jobs.list.get_mut(index).map(f)
    }
    pub fn state(&self, run: &Run) -> State {
        self.with_job(run, |job| job.state())
            .unwrap_or(State::Ended(None))
    }
    /// Put the job in the list, where the user can name it.
    pub fn list_job(&self, run: &Run) -> usize {
        if let Some(job) = run.job.borrow_mut().take() {
            run.number.set(self.jobs.borrow_mut().add(job));
        }
        run.number.get()
    }

    /// Take the news of children that ended or stopped.
    pub fn look_at(&self, run: &Run) {
        self.reap(run);
        self.move_pipes(run);
        self.finish(run);
    }
    fn reap(&self, run: &Run) {
        let running = self.with_job(run, |job| job.running()).unwrap_or_default();
        for pid in running {
            let state = match sys::wait(pid, false, self.control.get()) {
                Ok(None) => continue,
                Ok(Some((_, status))) => State::new(status),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => State::Ended(None),
            };
            self.note(run, pid, state);
        }
    }
    fn note(&self, run: &Run, pid: i32, state: State) {
        self.with_job(run, |job| {
            let before = job.state();
            job.note(pid, state);
            // The programs of a pipeline do not all stop at once, which is one piece of news.
            job.changed |= job.state() != before;
        });
    }
    /// See whether all is over, and keep the result.
    fn finish(&self, run: &Run) {
        if run.is_done() || run.has_pipes() {
            return;
        }
        let State::Ended(status) = self.state(run) else {
            return;
        };
        // Nobody reads the rest of its input.
        run.feeds.take();
        let status = status.unwrap_or(status_of(NOT_FOUND));
        *run.ended.borrow_mut() = Some(Ended {
            status: exit_status(status),
            signal: status.signal().map(signame),
            texts: run.texts.take(),
        });
    }

    /// Move what waits in the pipes of these programs. The result says whether anything moved.
    fn move_pipes(&self, run: &Run) -> bool {
        let mut moved = false;
        let room = &mut *self.room.borrow_mut();
        for (pipe, text) in run
            .pipes
            .borrow_mut()
            .iter_mut()
            .zip(&mut *run.texts.borrow_mut())
        {
            while let Some(fd) = pipe.as_ref() {
                room.resize(CHUNK, 0);
                match sys::read(fd.as_raw_fd(), room) {
                    Ok(0) => *pipe = None,
                    Ok(count) => text.extend(&room[..count]),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(_) => *pipe = None,
                }
                moved = true;
            }
        }
        moved | self.move_feeds(run)
    }
    fn move_feeds(&self, run: &Run) -> bool {
        let mut moved = false;
        run.feeds.borrow_mut().retain_mut(|own| {
            while own.at < own.text.len() {
                match sys::write(own.pipe.as_raw_fd(), &own.text[own.at..]) {
                    Ok(count) => {
                        own.at += count;
                        moved = true;
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    // What does not wait here is over: the program wants no more.
                    Err(error) => return error.kind() == io::ErrorKind::WouldBlock,
                }
            }
            false
        });
        moved
    }

    /// Look after all programs once: move their texts, and see which ended. Without any news
    /// this waits for some, for a key if `keys` is there, or until the time is over. The result
    /// says whether a key came. A trap that is due does not shorten the wait, because not everybody
    /// who waits runs it.
    pub fn serve(&self, limit: Option<Duration>, keys: Option<BorrowedFd>) -> io::Result<bool> {
        let runs = self.runs.borrow().clone();
        let mut news = false;
        // A signal just before the wait does not end it.
        let mut quick = self.looks_for_signals();
        for run in runs.iter().filter(|run| !run.is_done()) {
            let state = self.state(run);
            news |= self.move_pipes(run);
            self.reap(run);
            self.finish(run);
            news |= run.is_done() || self.state(run) != state;
            // What somebody else holds open says nothing when a key comes.
            let over = matches!(self.state(run), State::Ended(_));
            quick |= self.control.get() || !run.has_pipes() || over;
        }
        let mut live = runs.iter().filter(|run| !run.is_done());
        if let (false, None, None, Some(run), None) = (news, limit, keys, live.next(), live.next())
        {
            if !quick && !run.has_pipes() && !run.has_feed() {
                self.wait_once(run);
                return Ok(false);
            }
        }
        let limit = if news {
            Some(Duration::ZERO)
        } else if quick {
            Some(limit.unwrap_or(LOOK).min(LOOK))
        } else {
            limit
        };
        let pipes: Vec<_> = runs.iter().map(|run| run.pipes.borrow()).collect();
        let feeds: Vec<_> = runs.iter().map(|run| run.feeds.borrow()).collect();
        let mut readers: Vec<BorrowedFd> = keys.into_iter().collect();
        readers.extend(
            pipes
                .iter()
                .flat_map(|p| p.iter().flatten())
                .map(AsFd::as_fd),
        );
        let writers = feeds
            .iter()
            .flat_map(|feeds| feeds.iter())
            .map(|feed| feed.pipe.as_fd());
        let writers: Vec<_> = writers.collect();
        // A little more than asked, because a timer that is not due yet would only wait again.
        let time = limit.map_or(-1, |time| {
            let whole = time.as_nanos().div_ceil(1_000_000);
            i32::try_from(whole).unwrap_or(i32::MAX)
        });
        if readers.is_empty() && writers.is_empty() {
            if time > 0 {
                // The end of a child interrupts this.
                let _ = poll_any(&[], &[], time);
            }
            return Ok(false);
        }
        match poll_any(&readers, &writers, time) {
            Err(error) if error.kind() != io::ErrorKind::Interrupted => return Err(error),
            _ => {}
        }
        match keys {
            Some(keys) => match poll_input(Some(keys), Duration::ZERO) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(false),
                result => result,
            },
            None => Ok(false),
        }
    }

    /// Give the terminal to a job that the user waits for, and let it go on if it asked for the
    /// terminal before.
    pub fn bring_forward(&self, run: &Run) {
        if !self.control.get() {
            return;
        }
        self.with_job(run, |job| {
            let Some(group) = job.group.filter(|_| !job.ended()) else {
                return;
            };
            if !job.terminal {
                let terminal = self.terminal.borrow();
                job.terminal = terminal.has_group(sys::own_group());
                if job.terminal {
                    terminal.give_to(group);
                }
            }
            if let State::Stopped(SIGTTIN | SIGTTOU) = job.state() {
                if job.terminal {
                    let _ = job.resume();
                }
            }
        });
    }
    pub fn take_back(&self, run: &Run) {
        let interactive = self.interactive.get();
        self.with_job(run, |job| {
            self.terminal.borrow_mut().take_back(job, interactive);
        });
    }

    /// See whether a key ended or stopped programs that somebody waits for.
    pub fn check_keys(&self, run: &Run) -> Result<(), Broken> {
        match self.state(run) {
            State::Stopped(SIGTTIN | SIGTTOU) => {
                self.bring_forward(run);
                Ok(())
            }
            State::Stopped(_) => {
                self.take_back(run);
                let number = self.list_job(run);
                let jobs = self.jobs.borrow();
                if let Some(job) = jobs.index(number).and_then(|at| jobs.list.get(at)) {
                    let line = [b"\n", &jobs.line(job, false)[..]].concat();
                    self.error_text(&line);
                }
                drop(jobs);
                self.with_job(run, |job| job.changed = false);
                Err(Broken::Stopped)
            }
            state if run.is_done() => {
                self.take_back(run);
                if !state.is_interrupted() {
                    return Ok(());
                }
                // Outside a session, only a key that reached the shell too was one.
                if self.control.get() || self.is_interrupted() {
                    return Err(Broken::Interrupted);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Wait until one of these programs ends or stops, or a signal comes.
    fn wait_once(&self, run: &Run) {
        let running = self.with_job(run, |job| job.running()).unwrap_or_default();
        let Some(&pid) = running.first() else {
            return;
        };
        match sys::wait(pid, true, self.control.get()) {
            Ok(Some((_, status))) => self.note(run, pid, State::new(status)),
            Ok(None) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => self.note(run, pid, State::Ended(None)),
        }
    }

    /// Wait until these programs end.
    pub fn wait_for(&self, run: &Run) -> Result<(), Broken> {
        self.flush();
        if run.is_done() {
            return self.check_keys(run);
        }
        self.bring_forward(run);
        let mut over = false;
        loop {
            self.move_pipes(run);
            self.reap(run);
            self.finish(run);
            self.check_keys(run)?;
            if self.last_signal().is_some() {
                return Err(Broken::Interrupted);
            }
            if !run.is_done() && matches!(self.state(run), State::Ended(_)) {
                // A program that it left behind still has the pipe, and keys are for the shell.
                let interrupted = self.state(run).is_interrupted();
                if !std::mem::replace(&mut over, true) {
                    self.take_back(run);
                    if !interrupted && !self.control.get() {
                        self.forget_interrupt();
                    }
                }
                if self.is_interrupted() || interrupted && self.control.get() {
                    return Err(Broken::Interrupted);
                }
            }
            if run.is_done() {
                // Without job control, Ctrl-C was for the program if that did not end by it.
                if !self.control.get() {
                    self.forget_interrupt();
                }
                return Ok(());
            }
            let feeds = run.has_feed();
            let others = self.runs.borrow().iter().any(|other| other.has_pipes());
            if !others && !feeds {
                self.wait_once(run);
            } else if self.serve(None, None).is_err() {
                return Ok(());
            }
        }
    }

    /// Forget programs whose result nobody asks for any more.
    pub fn forget(&self, run: &Rc<Run>) {
        self.runs.borrow_mut().retain(|own| !Rc::ptr_eq(own, run));
        let number = run.number.get();
        let state = self.state(run);
        let mut jobs = self.jobs.borrow_mut();
        if run.background && run.is_done() {
            // The script has its number, and can ask later.
            jobs.past.retain(|(pid, _)| *pid != run.pid);
            jobs.keep(run.pid, state);
        }
        if let Some(index) = jobs.index(number).filter(|_| number != 0) {
            jobs.take(index);
        }
    }

    /// End the programs whose output was for a script that is over. Those in the background are
    /// to go on without it.
    pub fn end_programs(&self) {
        for run in &*self.runs.borrow() {
            if !run.background && !run.is_done() {
                // One that ended meanwhile needs no signal.
                let _ = self.signal(run, SIGTERM);
            }
        }
    }

    /// End what a line started, when Ctrl-C ended the line.
    pub fn interrupt_all(&self, before: &[Rc<Run>]) {
        for run in &*self.runs.borrow() {
            let old = before.iter().any(|own| Rc::ptr_eq(own, run));
            if !old && !run.background && run.number.get() == 0 && !run.is_done() {
                // One that ended meanwhile needs no signal.
                let _ = self.signal(run, SIGINT);
                if let State::Ended(_) = self.state(run) {
                    // Nobody waits for what others still write.
                    run.pipes.take();
                    self.finish(run);
                }
            }
        }
    }

    /// The promise of these programs in the script, if it is still waiting.
    pub fn run_of(&self, vm: &Vm, v: Value) -> Option<Rc<Run>> {
        let runs = self.runs.borrow();
        let own = |run: &&Rc<Run>| {
            let promise = run.promise.borrow();
            promise.as_ref().is_some_and(|handle| vm.kept(handle) == v)
        };
        runs.iter().find(own).cloned()
    }
}

/// Open what `Opened::Later` names, in the order that the user wrote. The result has the descriptors
/// that the program is to have, each with the one that it is a copy of, and the first file that
/// failed. None is opened after that.
fn open_rest(files: Files<'_>) -> (Vec<(i32, i32)>, Option<(&Bytes, io::Error)>) {
    let mut failed = None;
    let mut out = [Vec::new(), Vec::new()];
    for part in [1, 0] {
        for (fd, file) in files[part] {
            let from = match file {
                Opened::File(file) => file.as_raw_fd(),
                Opened::Same(from) => *from,
                Opened::Later(..) if failed.is_some() => continue,
                Opened::Later(name, how) => {
                    let file = open_later(name, *how);
                    // Its number must not be one that another file gets.
                    match file.and_then(|file| sys::duplicate_owned(file.as_fd())) {
                        // The program does not get this one, so nobody has to close it.
                        Ok(file) => file.into_raw_fd(),
                        Err(error) => {
                            failed = Some((name, error));
                            continue;
                        }
                    }
                }
            };
            out[part].push((*fd, from));
        }
    }
    (out.concat(), failed)
}
/// Put files at the descriptors that a program is to have.
fn put(files: &[(i32, i32)]) -> io::Result<()> {
    files
        .iter()
        .try_for_each(|(fd, from)| sys::replace(*from, *fd))
}

/// Why a program did not start, and the status that says so.
fn why(own: &CStr, error: &io::Error) -> (String, u8) {
    let name = own.to_bytes();
    let file = path(name);
    let missing = error.kind() == io::ErrorKind::NotFound;
    let reason = if file.is_dir() {
        "Is a directory".to_owned()
    } else if missing && file.exists() {
        // The interpreter that the file names is not there.
        "cannot execute: required file not found".to_owned()
    } else {
        file_error(error)
    };
    let status = if missing { NOT_FOUND } else { CANNOT_EXECUTE };
    (format!("{}: {reason}", shown(name)), status)
}
