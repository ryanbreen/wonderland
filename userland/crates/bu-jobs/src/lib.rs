//! What the shells know of the programs that they start: where one is, how it ended, the list
//! of jobs with their IDs (POSIX.1-2024 XCU 2.11), and whose turn at the terminal it is.
pub mod input;
pub mod limits;
pub mod names;
pub mod path;
pub mod stack;
pub mod umask;

use bu_diag::NOT_FOUND;
pub use bu_prompt::terminal::change_modes;
use bu_sys::{
    shell as sys,
    signal::{self, kill as send, signame, Signal, SIGCONT, SIGINT, SIGTSTP, SIGTTIN},
    terminal_attributes, Termios,
};
use std::{
    collections::VecDeque,
    fs::File,
    io,
    os::{
        fd::{AsFd, AsRawFd},
        unix::process::ExitStatusExt,
    },
    process::ExitStatus,
    rc::Rc,
};

/// The shell's number for how a child ended.
pub fn exit_status(status: ExitStatus) -> i32 {
    status
        .code()
        .or_else(|| status.signal().map(|signal| 128 + signal))
        .unwrap_or(1)
}

/// Ended jobs stay until a script asks for their status. With this many jobs
/// the oldest one that ended goes.
const MOST_JOBS: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Running,
    Stopped(i32),
    /// Without a status, something else took the process away.
    Ended(Option<ExitStatus>),
}

impl State {
    pub fn new(status: ExitStatus) -> Self {
        match status.stopped_signal() {
            Some(signal) => Self::Stopped(signal),
            None if status.code().is_none() && status.signal().is_none() => Self::Running,
            None => Self::Ended(Some(status)),
        }
    }

    pub fn status(self) -> i32 {
        match self {
            Self::Running => 0,
            Self::Stopped(signal) => 128 + signal,
            Self::Ended(status) => status.map_or(NOT_FOUND.into(), exit_status),
        }
    }

    /// Whether SIGINT ended the process.
    pub fn is_interrupted(self) -> bool {
        matches!(self, Self::Ended(Some(status)) if status.signal() == Some(SIGINT))
    }

    pub fn text(self) -> String {
        match self {
            Self::Running => "Running".into(),
            Self::Stopped(SIGTSTP) => "Stopped".into(),
            Self::Stopped(signal) => format!("Stopped ({})", signame(signal)),
            Self::Ended(Some(status)) if status.signal().is_some() => death(status),
            ended => match ended.status() {
                0 => "Done".into(),
                status => format!("Done({status})"),
            },
        }
    }
}

/// How a signal ended a command, in words.
pub fn death(status: ExitStatus) -> String {
    let core = if status.core_dumped() {
        " (core dumped)"
    } else {
        ""
    };
    signal::describe(status.signal().unwrap_or_default()) + core
}

/// Whether Ctrl-C, Ctrl-\, or Ctrl-Z can have done this to a command.
pub fn by_key(state: State) -> bool {
    match state {
        State::Stopped(_) => true,
        State::Ended(Some(status)) => {
            let keys = [Signal::INT, Signal::QUIT].map(Signal::number);
            status.signal().is_some_and(|signal| keys.contains(&signal))
        }
        _ => false,
    }
}

pub struct Process {
    pub pid: i32,
    pub state: State,
}

/// The processes that the shell started for one pipeline or list.
pub struct Job {
    /// 0 until the job is in the list.
    pub number: usize,
    /// Its process group, with job control.
    pub group: Option<i32>,
    pub processes: Vec<Process>,
    /// The first line of the command.
    pub text: Rc<[u8]>,
    /// The directory of the shell when the job came to the list, for bash.
    pub place: Vec<u8>,
    pub pipefail: bool,
    /// Whether it has the terminal.
    pub terminal: bool,
    /// The terminal's modes when the job stopped.
    pub modes: Option<Termios>,
    /// Whether its state changed since the user heard of it.
    pub changed: bool,
    /// Whether the user heard of its end. It leaves the list at the next
    /// prompt, so that `wait` still finds it before that.
    pub told: bool,
    /// Whether `wait` had its end in a script. `kill` and `jobs` still find it
    /// by its ID.
    pub waited: bool,
    /// A process substitution, which is a job only to `wait`.
    pub hidden: bool,
    /// The rest of a pipeline that the shell left, which `wait` leaves alone.
    pub left: bool,
    /// Whether `disown -h` keeps the end of the session from it.
    pub kept: bool,
    /// Whether `kill` continued it, and no job changed since. It still stands before the jobs
    /// that run, and when that signal ended it, until the user has heard of that.
    pub held: bool,
    /// The line of a stopped job that `kill` had a signal for, until the user has it once more.
    pub again: Option<Vec<u8>>,
}

/// The number of the first hidden job. The numbers of others are below it.
const FIRST_HIDDEN: usize = usize::MAX / 2;

impl Job {
    pub fn new(text: Rc<[u8]>) -> Self {
        Self {
            number: 0,
            group: None,
            processes: Vec::new(),
            text,
            place: Vec::new(),
            pipefail: false,
            terminal: false,
            modes: None,
            changed: false,
            told: false,
            waited: false,
            hidden: false,
            left: false,
            kept: false,
            held: false,
            again: None,
        }
    }
    pub fn state(&self) -> State {
        let states = || self.processes.iter().map(|process| process.state);
        // One process that stops suspends the job, also if others still run.
        let stopped = states().rfind(|state| matches!(state, State::Stopped(_)));
        if let Some(state) = stopped.or(states().find(|state| *state == State::Running)) {
            return state;
        }
        let failed = states().rfind(|state| self.pipefail && state.status() != 0);
        failed.unwrap_or(self.last_state())
    }
    /// How the last process is, which is what bash shows of a job.
    pub fn last_state(&self) -> State {
        let last = self.processes.last();
        last.map_or(State::Ended(None), |process| process.state)
    }
    pub fn shown_state(&self) -> State {
        match self.state() {
            State::Ended(_) => self.last_state(),
            state => state,
        }
    }
    pub fn ended(&self) -> bool {
        matches!(self.state(), State::Ended(_))
    }
    /// Add a process that was just started.
    pub fn join(&mut self, pid: i32) {
        self.processes.push(Process {
            pid,
            state: State::Running,
        });
    }
    /// The process whose number `$!` has after `bg`, and after `&` without job
    /// control.
    pub fn last(&self) -> i32 {
        self.processes.last().map_or(0, |process| process.pid)
    }
    /// The process whose number `$!` has after `&`. With job control it leads
    /// the group, so that a script can signal the whole job.
    pub fn id(&self) -> i32 {
        self.group.unwrap_or(self.last())
    }
    /// Whether `$!` had this number for the job.
    pub fn is(&self, pid: i32) -> bool {
        [self.id(), self.last()].contains(&pid)
    }
    /// Whether one of its processes has this number.
    pub fn has(&self, pid: i32) -> bool {
        self.processes.iter().any(|process| process.pid == pid)
    }
    /// The number that stands for it in `jobs -p`.
    pub fn first(&self) -> i32 {
        self.group.unwrap_or(self.leader())
    }
    pub fn leader(&self) -> i32 {
        self.processes.first().map_or(0, |process| process.pid)
    }
    /// Send a signal to the group, or to each process without one.
    pub fn signal(&self, signal: i32) -> io::Result<()> {
        if let Some(group) = self.group {
            return send(-group, signal);
        }
        let running = self
            .processes
            .iter()
            .filter(|process| !matches!(process.state, State::Ended(_)));
        let sent: Vec<_> = running.map(|process| send(process.pid, signal)).collect();
        sent.into_iter().collect()
    }
    pub fn running(&self) -> Vec<i32> {
        let running = self.processes.iter().filter(|p| p.state == State::Running);
        running.map(|process| process.pid).collect()
    }
    /// The status of each process, for `PIPESTATUS`.
    pub fn statuses(&self) -> Vec<i32> {
        let states = self.processes.iter().map(|process| process.state);
        states.map(State::status).collect()
    }
    pub fn note(&mut self, pid: i32, state: State) {
        for process in self.processes.iter_mut().filter(|p| p.pid == pid) {
            process.state = state;
        }
    }
    pub fn resume(&mut self) -> io::Result<()> {
        self.signal(SIGCONT)?;
        self.resumed(None);
        self.changed = false;
        Ok(())
    }
    /// Expect news of a stopped process, or of each one, after a signal
    /// that ends the stop.
    pub fn resumed(&mut self, pid: Option<i32>) {
        for process in &mut self.processes {
            let chosen = pid.is_none_or(|pid| process.pid == pid);
            if chosen && matches!(process.state, State::Stopped(_)) {
                process.state = State::Running;
                self.held = true;
            }
        }
    }
}

#[derive(Default)]
pub struct Jobs {
    pub list: Vec<Job>,
    /// The numbers and the statuses of jobs that ended and are not in the
    /// list any more, which `wait` of bash still knows.
    pub past: VecDeque<(i32, i32)>,
    /// Jobs that ended and that a script has heard of. In bash the next `wait`
    /// still finds one by its number or name, until a process starts.
    pub told: Vec<Job>,
    /// The numbers, from the first used to the last.
    pub recent: Vec<usize>,
    /// Processes that `disown` took away, whose ends the system still tells.
    pub gone: Vec<i32>,
    /// A subshell can list the jobs of its parent, but they are not its own.
    pub inherited: bool,
    /// How many processes ended since the action for SIGCHLD ran, or was set.
    pub ends: usize,
    /// While that action runs, the processes that ran before it. Its own do
    /// not count.
    pub only: Option<Vec<i32>>,
    /// The processes that this shell started and whose end nobody has collected.
    pub own: Vec<i32>,
    /// Those of them that run a substitution, and so are in no job.
    pub apart: Vec<i32>,
    /// News of some of those that are not in the list, until who waits for them asks.
    pub early: Vec<(i32, State)>,
    /// Whether Ctrl-C ended the process in the foreground that ended last.
    pub by_key: bool,
    /// Whether the user turned job control off, and with it the news.
    pub quiet: bool,
    /// Above 0 if `exit` warned about jobs in this command or the one before
    /// it.
    pub warned: u8,
}

pub enum Missing {
    Job,
    Ambiguous,
}

impl Jobs {
    /// In bash the warning about jobs counts until another built-in runs, and
    /// who has just seen the list needs none.
    pub fn asks_again(&mut self, builtin: &[u8]) {
        match builtin {
            b"exit" | b"logout" => {}
            b"jobs" => self.warned = 2,
            _ => self.warned = 0,
        }
    }

    /// Whether a process has not ended yet.
    pub fn runs(&self, pid: i32) -> bool {
        self.list.iter().any(|job| job.running().contains(&pid))
    }

    /// Use a job, which makes it the current one.
    pub fn touch(&mut self, number: usize) {
        self.recent.retain(|&n| n != number);
        self.recent.push(number);
        self.release();
    }

    /// Let the running job with the highest number be the last one used.
    pub fn sort_running(&mut self) {
        let runs = |n: &usize| self.index(*n).map(|i| self.list[i].state()) == Some(State::Running);
        let (mut order, stopped): (Vec<_>, Vec<_>) = self.recent.iter().partition(|&n| runs(n));
        order.sort_unstable();
        order.extend(stopped);
        self.recent = order;
        self.release();
    }

    /// Let no job that runs stand before the others any more.
    pub fn release(&mut self) {
        self.list.iter_mut().for_each(|job| job.held &= job.ended());
    }

    pub fn add(&mut self, mut job: Job) -> usize {
        self.disown();
        for process in &mut job.processes {
            while let Some(state) = self.take_early(process.pid) {
                process.state = state;
                if let State::Ended(_) = state {
                    self.count_end(process.pid);
                }
            }
        }
        if self.list.len() >= MOST_JOBS {
            if let Some(index) = self.list.iter().position(Job::ended) {
                self.remove(index);
            }
        }
        if job.number == 0 {
            let first = if job.hidden { FIRST_HIDDEN } else { 0 };
            let alike = self.list.iter().filter(|other| other.hidden == job.hidden);
            job.number = alike.map(|job| job.number).max().unwrap_or(first) + 1;
        }
        let number = job.number;
        if !job.hidden {
            self.touch(number);
        }
        // The system can use a number again.
        self.past.retain(|(pid, _)| !job.has(*pid));
        let place = self.list.partition_point(|other| other.number < number);
        self.list.insert(place, job);
        number
    }

    pub fn remove(&mut self, index: usize) -> Job {
        let job = self.take(index);
        if job.ended() && !job.hidden {
            self.keep(job.last(), job.last_state());
        }
        job
    }

    pub fn take(&mut self, index: usize) -> Job {
        let job = self.list.remove(index);
        self.recent.retain(|&n| n != job.number);
        job
    }

    /// Put the jobs that a script has heard of back into the list, and return
    /// their numbers.
    pub fn recall(&mut self) -> Vec<usize> {
        let told = std::mem::take(&mut self.told).into_iter();
        self.put_back(told.collect())
    }

    /// The same, for those that `wait` told of.
    pub fn recall_waited(&mut self) -> Vec<usize> {
        let waited = self.told.extract_if(.., |job| job.waited).collect();
        self.put_back(waited)
    }

    /// At the end of the shell, only the list has jobs.
    pub fn forget_waited(&mut self) {
        self.told.clear();
    }

    /// Take jobs that were recalled out of the list again.
    pub fn dismiss(&mut self, recalled: &[usize]) {
        for &number in recalled {
            if let Some(index) = self.index(number) {
                let job = self.take(index);
                self.told.push(job);
            }
        }
    }

    pub fn put_back(&mut self, jobs: Vec<Job>) -> Vec<usize> {
        let back = jobs.into_iter().map(|job| {
            let number = job.number;
            let place = self.list.partition_point(|other| other.number < number);
            self.list.insert(place, job);
            let place = self.recent.iter().position(|&other| other > number);
            self.recent
                .insert(place.unwrap_or(self.recent.len()), number);
            number
        });
        back.collect()
    }

    /// Keep how a process ended for `wait`.
    pub fn keep(&mut self, pid: i32, state: State) {
        self.past.push_front((pid, state.status()));
        self.past.truncate(MOST_JOBS);
    }

    /// Count the end of a process for the action for SIGCHLD.
    pub fn count_end(&mut self, pid: i32) {
        if self.only.as_ref().is_none_or(|only| only.contains(&pid)) {
            self.ends += 1;
        }
    }

    /// From now on, count only the processes that run now.
    pub fn count_only_running(&mut self) {
        let all = self.list.iter().flat_map(|job| &job.processes);
        let running = all.filter(|process| !matches!(process.state, State::Ended(_)));
        let running = running.map(|process| process.pid);
        self.only = Some(running.chain(self.gone.iter().copied()).collect());
    }

    /// Remember a process that the shell started.
    pub fn started(&mut self, pid: i32) {
        // The system can use a number again.
        self.early.retain(|(own, _)| *own != pid);
        self.own.push(pid);
    }

    /// Whether the shell started a process and has not heard of its end. It has now, if
    /// `state` says so.
    pub fn collected(&mut self, pid: i32, state: State) -> bool {
        // It is often the last one.
        let place = self.own.iter().rposition(|own| *own == pid);
        if let (Some(place), State::Ended(_)) = (place, state) {
            self.own.swap_remove(place);
            self.apart.retain(|own| *own != pid);
        }
        place.is_some()
    }

    fn take_early(&mut self, pid: i32) -> Option<State> {
        let place = self.early.iter().position(|(own, _)| *own == pid)?;
        Some(self.early.remove(place).1)
    }

    /// What is new about one process, or nothing if a signal came first, or if it runs on
    /// and `hang` is false.
    pub fn look(&mut self, pid: i32, hang: bool, changes: bool) -> Option<State> {
        while let Some(state) = self.take_early(pid) {
            if changes || matches!(state, State::Ended(_)) {
                return Some(state);
            }
        }
        let state = match sys::wait(pid, hang, changes) {
            Ok(status) => State::new(status?.1),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return None,
            Err(_) => State::Ended(None),
        };
        self.collected(pid, state);
        Some(state)
    }

    /// Note what is new about any process that nobody waits for now. The result says whether
    /// a job in the list changed.
    ///
    /// The shell also has children that it did not start: those of the program whose place it
    /// took, and as the first process of a system or a container each one whose parent has
    /// ended. They would stay as zombies if nobody collected them.
    pub fn note(&mut self, pid: i32, state: State) -> bool {
        let ended = matches!(state, State::Ended(_));
        if !self.collected(pid, state) {
            return false;
        }
        if let Some(place) = self.gone.iter().position(|own| *own == pid) {
            if ended {
                self.gone.remove(place);
                self.keep(pid, state);
                self.count_end(pid);
            }
            return false;
        }
        let all = self.list.iter_mut();
        let mut all = all.flat_map(|job| job.processes.iter().position(|p| p.pid == pid).map(|at| (job, at)));
        let Some((job, at)) = all.next() else {
            self.early.push((pid, state));
            return false;
        };
        if !ended && job.group.is_none() {
            return false;
        }
        let before = job.state();
        job.processes[at].state = state;
        let changed = job.state() != before;
        job.held |= job.ended() && matches!(before, State::Stopped(_));
        job.changed |= changed;
        let stopped = matches!(job.state(), State::Stopped(_));
        let number = job.number;
        if ended {
            self.count_end(pid);
        }
        // Also a job that stopped by itself is the last one that stopped, which is the current one.
        if changed && stopped {
            self.touch(number);
        }
        changed
    }

    /// See which of the processes that `disown` took away have ended.
    pub fn poll_gone(&mut self) {
        for pid in std::mem::take(&mut self.gone) {
            match sys::wait(pid, false, false) {
                Ok(None) => self.gone.push(pid),
                Ok(Some((_, status))) => {
                    self.keep(pid, State::new(status));
                    self.count_end(pid);
                }
                Err(_) => {}
            }
        }
    }

    /// Take a job out of the list, with only how its processes end left.
    pub fn let_go(&mut self, number: usize) {
        let Some(index) = self.index(number) else {
            return;
        };
        let job = self.list.remove(index);
        self.recent.retain(|&own| own != number);
        for Process { pid, state } in job.processes {
            if let State::Ended(_) = state {
                self.keep(pid, state);
            } else {
                self.gone.push(pid);
            }
        }
    }

    /// Forget the parent's jobs.
    pub fn disown(&mut self) {
        if std::mem::take(&mut self.inherited) {
            self.past.clear();
            self.gone.clear();
            self.list.clear();
            self.recent.clear();
        }
    }

    /// Enter a subshell. The one of parentheses in bash knows no jobs.
    pub fn nest(&mut self, forgets: bool) {
        self.inherited = true;
        self.told.clear();
        if forgets {
            self.disown();
            self.inherited = true;
        }
    }

    pub fn index(&self, number: usize) -> Option<usize> {
        self.list.iter().position(|job| job.number == number)
    }

    /// The current job and the previous one. Suspended jobs come first.
    pub fn order(&self) -> [Option<usize>; 2] {
        let suspended = |number: &usize| {
            let job = self.index(*number).map(|i| &self.list[i]);
            job.is_some_and(|job| job.held || matches!(job.state(), State::Stopped(_)))
        };
        let newest = || self.recent.iter().rev().copied();
        let mut order = newest()
            .filter(suspended)
            .chain(newest().filter(|number| !suspended(number)));
        [order.next(), order.next()]
    }

    /// Find a job by its ID, as XBD 3.182 defines it.
    pub fn find(&self, id: &[u8], text: impl Fn(&Job) -> Vec<u8>) -> Result<usize, Missing> {
        let name = id.strip_prefix(b"%").unwrap_or(id);
        let [current, previous] = self.order();
        let by_number = |n: Option<usize>| n.and_then(|n| self.index(n)).ok_or(Missing::Job);
        match name {
            b"" | b"%" | b"+" => return by_number(current),
            b"-" => return by_number(previous),
            _ => {}
        }
        if name.iter().all(u8::is_ascii_digit) {
            return by_number(std::str::from_utf8(name).ok().and_then(|n| n.parse().ok()));
        }
        let matches = |job: &Job| match (text(job), name.strip_prefix(b"?")) {
            (text, Some(part)) => part.is_empty() || text.windows(part.len()).any(|w| w == part),
            (text, None) => text.starts_with(name),
        };
        let mut found = (0..self.list.len()).filter(|&i| matches(&self.list[i]));
        match (found.next(), found.next()) {
            (Some(index), None) => Ok(index),
            (None, _) => Err(Missing::Job),
            _ => Err(Missing::Ambiguous),
        }
    }

    pub fn any_stopped(&self) -> bool {
        let stopped = |job: &Job| matches!(job.state(), State::Stopped(_));
        !self.inherited && self.list.iter().any(stopped)
    }

    pub fn mark(&self, job: &Job) -> char {
        let [current, previous] = self.order();
        match Some(job.number) {
            number if number == current => '+',
            number if number == previous => '-',
            _ => ' ',
        }
    }

    pub fn line(&self, job: &Job, long: bool) -> Vec<u8> {
        let mark = self.mark(job);
        let id = if long {
            format!("{} ", job.first())
        } else {
            String::new()
        };
        let state = job.state().text();
        let start = format!("[{}] {mark} {id}{state} ", job.number);
        [start.as_bytes(), &job.text, b"\n"].concat()
    }
}

/// The terminal of a shell with job control.
#[derive(Default)]
pub struct Terminal {
    /// Out of the way of the numbers that scripts use.
    pub file: Option<File>,
    /// The group to go back to when the shell ends.
    pub original: Option<i32>,
    /// The modes for the shell itself.
    pub modes: Option<Termios>,
    /// While a command runs for the editor, which keeps the terminal: the
    /// usual modes, and those of the editor.
    pub edited: Option<(Termios, Termios)>,
}

impl Terminal {
    pub fn has_group(&self, group: i32) -> bool {
        let file = self.file.as_ref();
        file.is_some_and(|file| sys::foreground_group(file.as_raw_fd()) == group)
    }
    pub fn give_to(&self, group: i32) {
        if let Some(file) = &self.file {
            // The terminal can be gone, and the job still runs.
            let _ = sys::give_terminal(file.as_raw_fd(), group);
        }
    }
    pub fn modes_now(&self) -> Option<Termios> {
        terminal_attributes(self.file.as_ref()?.as_fd()).ok()
    }
    pub fn set_modes(&self, modes: Option<Termios>) {
        if let (Some(file), Some(modes)) = (&self.file, modes) {
            let _ = change_modes(file.as_fd(), &modes);
        }
    }
    /// Bring an interactive shell to the front, in a group of its own. It waits in the
    /// background until the user brings it forward. An orphaned group does not stop.
    pub fn enter(&mut self) -> bool {
        let mut tries = 0;
        while !self.has_group(sys::own_group()) {
            tries += 1;
            if tries > 16 || send(0, SIGTTIN).is_err() {
                self.file = None;
                return false;
            }
        }
        let (original, own) = (sys::own_group(), std::process::id() as i32);
        if original != own && sys::set_group(0, 0).is_err() {
            self.file = None;
            return false;
        }
        self.give_to(own);
        self.original = Some(original);
        let usual = self.edited.map(|(usual, _)| usual);
        self.modes = usual.or_else(|| self.modes_now());
        true
    }
    /// Give the terminal back to the group that started the shell.
    pub fn release(&mut self) {
        if let Some(original) = self.original.take() {
            if original != sys::own_group() && sys::set_group(0, original).is_ok() {
                self.give_to(original);
            }
        }
        self.file = None;
    }
    /// Take the terminal back from a job that stopped or ended.
    pub fn take_back(&mut self, job: &mut Job, interactive: bool) {
        if !std::mem::take(&mut job.terminal) {
            return;
        }
        self.give_to(sys::own_group());
        if !interactive {
            return;
        }
        match job.state() {
            // What a command like stty(1) set is for the shell too.
            State::Ended(Some(status)) if status.signal().is_none() => {
                if self.edited.is_none() {
                    self.modes = self.modes_now();
                }
            }
            // Those of the editor are not for the shell or the job.
            _ if self.edited.is_some() => {
                let modes = self.edited.map(|(_, modes)| modes);
                self.set_modes(modes);
            }
            state => {
                if let State::Stopped(_) = state {
                    job.modes = self.modes_now();
                }
                self.set_modes(self.modes);
            }
        }
    }
}

pub fn open_terminal() -> Option<File> {
    let file = match sys::open(c"/dev/tty", sys::O_RDWR) {
        Ok(tty) => Ok(File::from(tty)),
        Err(error) => [io::stderr().as_fd(), io::stdin().as_fd()]
            .into_iter()
            .find(|fd| sys::foreground_group(fd.as_raw_fd()) != -1)
            .ok_or(error)
            .and_then(|fd| fd.try_clone_to_owned())
            .map(File::from),
    };
    sys::duplicate_owned(file.ok()?.as_fd())
        .ok()
        .map(File::from)
}
