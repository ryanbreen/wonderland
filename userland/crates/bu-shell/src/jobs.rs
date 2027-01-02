//! Jobs and job control, POSIX.1-2024 XCU 2.11, and the built-ins `bg`,
//! `fg`, `jobs`, `kill`, and `wait`.
use crate::{
    ast::Bytes,
    builtins::{letters, number, operands, set_reference, usage, write_first, write_out},
    declare::{check_reference, unset},
    exec::Lookup,
    parser::is_name,
    prompt::shown_name,
    shell::{Flow, Opt, Shell, Unwind},
    toggles::Toggle,
    traps::{self, Session, Traps, ERR},
};
use bu_diag::{file_error, NOT_FOUND};
use bu_jobs::{by_key, death, open_terminal, Missing, Process, State};
pub use bu_jobs::{Job, Jobs, Terminal};
use bu_sys::{
    handlers::caught,
    shell::{self as sys, Fork},
    signal::{
        self, kill as send, Signal, SignalSet, SIGCONT, SIGHUP, SIGINT, SIGKILL, SIGSTOP, SIGTERM,
        SIGTSTP, SIGTTIN, SIGTTOU,
    },
};
use std::{
    io::{self, Read},
    os::unix::process::ExitStatusExt,
    rc::Rc,
};

impl Shell {
    /// Put each job in a process group of its own from now on. An interactive
    /// shell needs a terminal for it.
    pub fn start_control(&mut self) -> bool {
        if self.control {
            return true;
        }
        self.terminal.file = open_terminal();
        if self.interactive {
            if self.terminal.file.is_none() {
                return false;
            }
            if !self.terminal.enter() {
                return false;
            }
            self.traps.enter(Session {
                interactive: true,
                control: true,
                own: self.bash,
            });
        }
        self.control = true;
        true
    }

    pub fn has_terminal(&self) -> bool {
        self.terminal.file.is_some()
    }

    pub fn stop_control(&mut self) {
        if self.control {
            self.release_terminal();
            self.control = false;
            let interactive = self.interactive;
            self.traps.enter(Session {
                interactive,
                control: false,
                own: self.bash && self.subshells == 0,
            });
        }
    }

    /// Give the terminal back to the group that started the shell.
    pub fn release_terminal(&mut self) {
        self.terminal.release();
    }

    /// Look at the jobs before another process starts. A subshell can list them, but it
    /// cannot wait for them.
    pub fn poll_before_start(&mut self) {
        self.poll_jobs();
        self.jobs.told.clear();
    }

    /// Copy the shell. The process joins a job, or stays with the shell.
    pub fn spawn(&mut self, job: Option<(&mut Job, bool)>) -> Flow<Fork> {
        // The group of a job is there only as long as nobody has collected its first process,
        // so nothing is collected until the others have joined it.
        if job.as_ref().is_none_or(|(job, _)| job.processes.is_empty()) {
            self.poll_before_start();
        }
        // The process of a substitution is in no job that `fg` could resume, so a key that
        // stops jobs does not stop it.
        let apart = job.is_none() && self.control;
        let mut muted = false;
        // The keys that end the shell are also for the new process.
        let mut endings = self.traps.endings();
        let mut place = None;
        if let Some((job, foreground)) = job {
            muted = !foreground && !self.control;
            if muted || self.control {
                endings = SignalSet::default();
            }
            if self.control {
                job.terminal |= foreground && self.terminal.has_group(sys::own_group());
                place = Some(job);
            }
        }
        // A signal between the fork and the child's own actions waits.
        let mut waits = self.traps.handled();
        for signal in [Signal::HUP, Signal::INT, Signal::QUIT] {
            waits.insert(signal);
        }
        if self.interactive {
            // The shell ignores these, and a child does not.
            waits.insert(Signal::TERM);
            waits.insert(Signal::TSTP);
        }
        let old = waits.block().ok();
        // Ctrl-C while a job starts is for all of it, when its last process is there.
        let starts = self.gate.is_some();
        if self.interactive && !starts && self.traps.interrupting() == Some(SIGINT) {
            if let Some(old) = old {
                let _ = old.restore();
            }
            self.run_traps()?;
            return Err(Unwind::Interrupt);
        }
        // The processes of a job wait for `hand_over`. If one took the terminal itself, it could
        // do so after a stop had given it back to the shell.
        if place.as_ref().is_some_and(|job| job.terminal) && !starts {
            self.gate = io::pipe().ok();
        }
        let result = sys::fork();
        if let (Some(job), Ok(fork)) = (place, &result) {
            let pid = match fork {
                Fork::Child => std::process::id() as i32,
                Fork::Parent(pid) => *pid,
            };
            let group = *job.group.get_or_insert(pid);
            // Both sides do this, so neither can be too early. It fails after the child has run
            // a program, which did it first.
            let _ = sys::set_group(pid, group);
        }
        match result {
            Ok(Fork::Child) => {
                if let Some((mut shell, own)) = self.gate.take() {
                    drop(own);
                    let _ = shell.read_to_end(&mut Vec::new());
                }
                self.jobs.own.clear();
                self.jobs.apart.clear();
                self.jobs.early.clear();
                self.traps.apart |= apart;
                self.enter_child(muted);
            }
            Ok(Fork::Parent(pid)) => {
                self.jobs.started(pid);
                if let Some(old) = old {
                    sys::pass_endings(pid, endings, old);
                }
            }
            Err(_) => {}
        }
        if let Some(old) = old {
            let _ = old.restore();
        }
        result.map_err(|error| self.cannot_fork(&error))
    }

    /// Run something in a copy of the shell that the user never hears of: it is in no job, its end
    /// starts no trap, and `$?` and `$!` stay. It has no terminal, and leads a group of its own,
    /// whose number is the result.
    ///
    /// The child of the shell ends at once, and its own child does the work. So the shell has
    /// nobody to wait for when a dead disk holds that one, which not even SIGKILL ends then.
    /// With `heeds`, a signal that waits is a reason not to start it.
    pub fn start_apart(&mut self, heeds: bool, run: impl FnOnce(&mut Self)) -> Option<i32> {
        // A shell that ignores the end of its children has no status of them.
        self.traps.watch_children();
        let mut waits = self.traps.handled();
        for signal in [
            Signal::HUP,
            Signal::INT,
            Signal::QUIT,
            Signal::TERM,
            Signal::TSTP,
            Signal::CHLD,
        ] {
            waits.insert(signal);
        }
        let old = waits.block().ok()?;
        if heeds && self.traps.interrupting().is_some() {
            // Ctrl-C from before is for the line, which then shows it.
            let _ = old.restore();
            return None;
        }
        let waited = self.traps.child_waits();
        let result = sys::fork();
        if let Ok(Fork::Child) = result {
            let second = bu_sys::process::setsid().and_then(|_| sys::fork());
            if let Ok(Fork::Child) = second {
                self.jobs.own.clear();
                self.jobs.apart.clear();
                self.jobs.early.clear();
                let interactive = self.interactive;
                self.enter_child(false);
                // The words are still those of a session.
                self.interactive = interactive;
                let _ = old.restore();
                run(self);
            }
            // The status tells the shell whether the second one has started.
            std::process::exit(second.is_err().into());
        }
        let started = |pid: &i32| loop {
            match sys::wait(*pid, true, false) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                ended => break matches!(ended, Ok(Some((_, status))) if status.success()),
            }
        };
        let pid = match result {
            Ok(Fork::Parent(pid)) => Some(pid).filter(started),
            _ => None,
        };
        let _ = old.restore();
        // Its SIGCHLD has come now, and can stand for that of a job too. Then there is news of one.
        let seen = caught(signal::SIGCHLD);
        if !self.hear_others() && !waited {
            self.traps.drop_child(seen);
        }
        pid
    }

    /// Note what is new about the children of the shell, and say whether there was anything.
    fn hear_others(&mut self) -> bool {
        let changes = self.control || self.jobs.list.iter().any(|job| job.group.is_some());
        let mut any = false;
        while let Ok(Some((pid, status))) = sys::wait(-1, false, changes) {
            self.note(pid, State::new(status));
            any = true;
        }
        any
    }

    /// Give the terminal to a job whose processes are all there, and let them begin. Until then
    /// the keys come to the shell, so that none reaches only a part of the job.
    pub fn hand_over(&mut self, job: &Job) {
        let gate = self.gate.take();
        if let Some(group) = job.group.filter(|_| job.terminal) {
            self.terminal.give_to(group);
            self.pass_keys(group);
        }
        drop(gate);
    }

    /// Say why there is no other process.
    pub fn cannot_fork(&mut self, error: &io::Error) -> Unwind {
        if self.dash {
            self.error(b"Cannot fork");
            self.status = 2;
            return Unwind::Abort;
        }
        self.error_about(b"cannot fork", &file_error(error));
        self.status = 254;
        Unwind::Abort
    }

    /// Ctrl-C or Ctrl-Z from just before a job had the terminal is for the job.
    pub fn pass_keys(&mut self, group: i32) {
        if self.traps.take_stop() {
            // It fails if the job has ended.
            let _ = send(-group, SIGTSTP);
        }
        if self.interactive && self.traps.interrupting() == Some(SIGINT) {
            // The shell has it no more, as if the job alone had been there for the key.
            self.traps.pass_interrupt();
            let _ = send(-group, SIGINT);
        }
    }

    pub fn new_job(&self, text: Rc<[u8]>) -> Job {
        Job {
            pipefail: self.option(Opt::PipeFail),
            ..Job::new(text)
        }
    }

    /// Start the processes of a job. `run` is what each of them does.
    pub fn launch(
        &mut self,
        count: usize,
        text: Rc<[u8]>,
        foreground: bool,
        run: &dyn Fn(&mut Shell, usize) -> Flow,
    ) -> Flow<Job> {
        let mut job = self.new_job(text);
        let result = self.start_stages(&mut job, count, foreground, None, run);
        if let Err(unwind) = result {
            self.take_terminal(&mut job);
            return Err(unwind);
        }
        Ok(job)
    }

    /// Wait until one of these children ends, or with `changes` until it
    /// stops. There is no result if `wakes` finds a signal first.
    fn await_child(
        &mut self,
        pids: &[i32],
        changes: bool,
        wakes: fn(&Traps) -> Option<i32>,
    ) -> Option<(i32, State)> {
        // The wait also hears that a stopped job goes on.
        self.jobs.list.iter_mut().for_each(|job| job.again = None);
        let apart = self.traps.apart && !self.traps.spares;
        if apart {
            self.traps.relay(true);
        }
        let result = self.await_any(pids, changes, wakes);
        if apart && self.traps.relay(false) {
            self.die(SIGINT);
        }
        result
    }

    /// Wait for a command in `run`. If Ctrl-C comes to a script of dash meanwhile, the script ends
    /// when the command has ended.
    pub fn outlast<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        if !self.traps.outlasts() {
            return run(self);
        }
        self.traps.relay(true);
        let result = run(self);
        if self.traps.relay(false) {
            self.die(SIGINT);
        }
        result
    }

    fn await_any(
        &mut self,
        pids: &[i32],
        changes: bool,
        wakes: fn(&Traps) -> Option<i32>,
    ) -> Option<(i32, State)> {
        if let ([pid], false) = (pids, self.traps.handles_any()) {
            let found = self.await_one(*pid, changes);
            self.jobs.count_end(*pid);
            return Some((*pid, found));
        }
        // A blocked signal cannot arrive between the look and the wait.
        self.traps.watch_children();
        let handled = self.traps.handled();
        let old = handled.block().ok()?;
        let result = loop {
            // The signal comes before the child whose end it can report, except in dash.
            if !self.dash && wakes(&self.traps).is_some() || self.traps.relayed() {
                break None;
            }
            let jobs = &mut self.jobs;
            let mut news = pids.iter();
            let found = news.find_map(|&pid| Some((pid, jobs.look(pid, false, changes)?)));
            let found = found.or_else(|| self.poll_until(pids, changes));
            // Also of a job that ended together with what the shell waits for.
            if self.notifies() {
                let text = self.changes();
                self.error_text(&text);
            }
            if found.is_some() || wakes(&self.traps).is_some() {
                break found;
            }
            // Its one result is the error of an interrupted call.
            let _ = old.suspend_without(handled);
            self.wake_apart();
        };
        let _ = old.restore();
        if let Some((pid, State::Ended(Some(_)))) = result {
            self.jobs.count_end(pid);
        }
        result
    }

    /// Let Ctrl-C reach what stopped by itself in a substitution, as after
    /// `x=$(kill -STOP $BASHPID)`. No job has it, so nobody could resume it. The shell of the
    /// substitution does the same for what it started.
    pub fn wake_apart(&self) {
        if self.traps.interrupting() != Some(SIGINT) {
            return;
        }
        let all = match self.traps.apart {
            true => &self.jobs.own,
            false => &self.jobs.apart,
        };
        for &pid in all {
            // This fails only if the process is gone.
            let _ = send(pid, SIGCONT);
        }
    }

    /// Wait until something is new about this process, and note what is new about others.
    fn await_one(&mut self, pid: i32, changes: bool) -> State {
        if !self.jobs.early.is_empty() {
            if let Some(state) = self.jobs.look(pid, false, changes) {
                return state;
            }
        }
        loop {
            match sys::wait(-1, true, changes) {
                Ok(Some((own, status))) if own == pid => {
                    let state = State::new(status);
                    self.jobs.collected(pid, state);
                    return state;
                }
                Ok(Some((other, status))) => self.note(other, State::new(status)),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                // Another one took it away.
                Ok(None) | Err(_) => return State::Ended(None),
            }
        }
    }

    fn note(&mut self, pid: i32, state: State) {
        if self.jobs.note(pid, state) {
            self.jobs.release();
        }
    }

    /// What finds the signal that interrupts `wait`.
    fn wakes(&self) -> fn(&Traps) -> Option<i32> {
        if self.bash && !self.option(Opt::Posix) {
            Traps::ending_bash_wait
        } else {
            Traps::ending_wait
        }
    }

    /// Wait for the process of a command substitution. `whole` says that its
    /// last program took the place of that process.
    pub fn wait_child(&mut self, pid: i32, whole: bool) -> Flow<i32> {
        loop {
            match self.await_child(&[pid], false, Traps::ending) {
                Some((_, state)) => {
                    self.report_death(state);
                    // Ctrl-C ends what waits for the output, too.
                    if self.bash && whole && state.is_interrupted() {
                        if self.traps.interrupting() != Some(SIGINT) {
                            // No key did it, and its status is known.
                            self.status = state.status();
                        }
                        // This fails only if the process is gone.
                        let _ = send(std::process::id() as i32, SIGINT);
                        if !self.traps.traps_interrupt() {
                            self.run_traps()?;
                        }
                    }
                    return Ok(state.status());
                }
                None => self.run_traps()?,
            }
        }
    }

    /// The line about a job, or with `long` one for each of its processes.
    fn job_line(&self, job: &Job, long: bool) -> Bytes {
        if self.dash {
            return crate::dash::jobs::line(self, job, long);
        }
        if !self.bash {
            return self.jobs.line(job, long);
        }
        let start = format!("[{}]{} ", job.number, self.jobs.mark(job));
        let ends = if job.state() == State::Running {
            &b" &"[..]
        } else {
            b""
        };
        let commands = self.job_commands(&job.text, job.processes.len());
        let posix = self.option(Opt::Posix);
        let text = if long {
            table(job, &commands, posix)
        } else {
            let state = match job.shown_state() {
                State::Stopped(_) if !posix => described(State::Stopped(SIGTSTP), posix),
                state => described(state, posix),
            };
            [b" ", state.as_bytes(), &commands.join(&b" | "[..])].concat()
        };
        [
            start.as_bytes(),
            &text,
            ends,
            &self.job_place(job, b"  "),
            b"\n",
        ]
        .concat()
    }

    /// The command of a job, as `fg` and `bg` show it.
    fn job_text(&self, job: &Job) -> Bytes {
        if !self.bash {
            return job.text.to_vec();
        }
        self.job_commands(&job.text, job.processes.len())
            .join(&b" | "[..])
    }

    /// The line about a job for the user, who may not know that the shell is
    /// in another directory now.
    fn news_line(&self, job: &Job) -> Bytes {
        let mut text = self.job_line(job, false);
        if self.bash && !self.job_place(job, b"").is_empty() {
            let now = shown_name(&self.shown_directory());
            text.extend([b"(wd now: ", &now[..], b")\n"].concat());
        }
        text
    }

    /// The directory of a job of bash that is not the one of the shell now.
    fn job_place(&self, job: &Job, blanks: &[u8]) -> Bytes {
        if job.place.is_empty() || job.place == self.shown_directory() {
            return Bytes::new();
        }
        [blanks, b"(wd: ", &shown_name(&job.place), b")"].concat()
    }

    /// Say how a job of bash died, as its last command did. SIGTERM and a
    /// signal with a trap have a shorter message.
    fn report_job(&self, job: &Job) {
        let State::Ended(Some(status)) = job.state() else {
            return;
        };
        let Some(signal) = status.signal() else {
            return;
        };
        // Nobody asked a subshell of a session, or turned job control off, to
        // hear of its commands.
        let silent = self.session && (!self.interactive || self.jobs.quiet);
        if self.captured
            || silent
            || [Signal::INT, Signal::PIPE]
                .map(Signal::number)
                .contains(&signal)
        {
            return;
        }
        let short = self.interactive || signal == SIGTERM || self.traps.has(signal);
        let text = if short {
            format!("{}\n", death(status)).into_bytes()
        } else {
            let commands = self.job_commands(&job.text, job.processes.len());
            self.located(&table(job, &commands, self.option(Opt::Posix)))
        };
        self.outer_error_text(&text);
    }

    /// Say which jobs of a script of bash a signal ended in the meantime.
    pub fn announce_deaths(&mut self) {
        if self.jobs.list.is_empty() || !self.bash || self.interactive || self.jobs.inherited {
            return;
        }
        self.poll_jobs();
        for index in (0..self.jobs.list.len()).rev() {
            let job = &self.jobs.list[index];
            let State::Ended(Some(status)) = job.state() else {
                continue;
            };
            // One that ended quietly is still there for `jobs`.
            let quiet = [
                None,
                Some(SIGTERM),
                Some(SIGINT),
                Some(Signal::PIPE.number()),
            ];
            if quiet.contains(&status.signal()) || job.hidden {
                continue;
            }
            self.report_job(job);
            // From now on it is a job only to `wait`.
            let mut job = self.jobs.remove(index);
            job.hidden = true;
            job.number = 0;
            self.jobs.add(job);
        }
    }

    /// Say how a command died, except by the signals that end one quietly.
    fn report_death(&self, state: State) {
        if self.bash {
            return;
        }
        let State::Ended(Some(status)) = state else {
            return;
        };
        let quiet = [
            Some(Signal::INT.number()),
            Some(Signal::PIPE.number()),
            None,
        ];
        if self.dash {
            if !self.own.quiet && !quiet.contains(&status.signal()) {
                self.error_text((death(status) + "\n").as_bytes());
            }
            return;
        }
        // The reference is silent for `-c`.
        if !quiet.contains(&status.signal()) && !self.from_string {
            self.error(death(status).as_bytes());
        }
    }

    /// Wait for the job that has the shell's place, and set the status. The
    /// result has the status of each process.
    ///
    /// What an interrupt does to a script of bash is settled here, and nowhere else:
    /// - A command in the group of the script gets the key too. The script then ends as the command
    ///   did: one that has an action for the key, or takes no notice, lets the script go on. Of a
    ///   pipeline, the last one to end counts.
    /// - One with a job of its own gets the key alone. If any process of it dies, the script exits
    ///   with that status. With an action for the key, or without regard to it, only the rest of
    ///   the line is left out. An interrupt for the script does not wait for such a command.
    /// - An action for it runs after the command. In it, `$?` is the status of the first process.
    pub fn finish_foreground(&mut self, job: Job) -> Flow<Vec<i32>> {
        let control = job.group.is_some();
        if !self.bash || self.interactive {
            let result = self.outlast(|shell| shell.finish_job(job));
            if self.dash && !self.interactive && control && self.jobs.by_key {
                // The key reached the job alone, and it is for the script too.
                let _ = send(std::process::id() as i32, SIGINT);
            }
            return result;
        }
        let yields = self.traps.yields();
        let before = self.status;
        if yields && !control {
            self.traps.spare();
        }
        let result = self.finish_job(job);
        if yields && !control {
            if self.traps.judge() && self.jobs.by_key {
                self.status = before;
                self.die(SIGINT);
            }
            return result;
        }
        let statuses = result?;
        if control && self.jobs.by_key {
            return Err(self.leave_interrupted(yields, statuses.len() > 1));
        }
        if let [first, _, ..] = statuses[..] {
            if self.traps.interrupting() == Some(SIGINT) {
                let status = std::mem::replace(&mut self.status, first);
                self.run_traps()?;
                self.status = status;
            }
        }
        Ok(statuses)
    }

    /// Leave what runs because the key ended a job: the script, or only its line. A pipeline is no
    /// failure then for `set -e` and the action for ERR.
    fn leave_interrupted(&mut self, exits: bool, pipeline: bool) -> Unwind {
        self.status = 128 + SIGINT;
        self.statuses = vec![self.status];
        let fails = !self.guarded && !pipeline;
        if fails {
            if let Err(unwind) = self.run_pseudo(ERR) {
                return unwind;
            }
        }
        if exits || fails && self.watched() {
            return Unwind::Exit;
        }
        // An action that runs ends too, as it would not after an error.
        self.jobs.by_key = true;
        Unwind::Restart
    }

    fn finish_job(&mut self, mut job: Job) -> Flow<Vec<i32>> {
        self.jobs.by_key = false;
        if self.dash && job.number == 0 {
            job.number = crate::dash::jobs::take_number(self);
        }
        let control = job.group.is_some();
        let wakes = match self.bash && !self.interactive && control {
            true => Traps::ending_alone,
            false => Traps::ending,
        };
        while job.state() == State::Running {
            let mut pids = job.running();
            if !control && !self.bash {
                pids.truncate(1);
            }
            match self.await_child(&pids, control, wakes) {
                Some((pid, state)) => {
                    self.jobs.by_key = state.is_interrupted() || control && self.jobs.by_key;
                    self.report_death(state);
                    job.note(pid, state);
                }
                None => self.run_traps()?,
            }
        }
        self.take_terminal(&mut job);
        if self.dash {
            // Of a pipeline only the last process counts.
            self.jobs.by_key = job.last_state().is_interrupted();
        }
        if self.bash {
            self.report_job(&job);
        }
        let state = job.state();
        self.status = state.status();
        // With job control the key reaches each process of a pipeline.
        let mut states = job.processes.iter().map(|process| process.state);
        if self.interactive && states.any(by_key) {
            // The rest of the lines that were pasted does not run.
            self.typing.ahead.clear();
        }
        if self.bash && self.toggles.is(Toggle::CheckWinSize) {
            // The command can have changed the size of the screen.
            self.follow_size(true);
        }
        if let State::Stopped(_) = state {
            self.interrupted = false;
            // One that `fg` resumed keeps the directory where it began.
            if self.bash && job.place.is_empty() {
                job.place = self.shown_directory();
            }
            let number = self.jobs.add(job);
            if self.interactive && !(self.bash && self.from_string) {
                let job = self.jobs.index(number).map(|i| &self.jobs.list[i]);
                let line = job.map(|job| self.news_line(job));
                // In dash the line comes right after the key, as the terminal shows it.
                let before: &[u8] = if self.dash { b"" } else { b"\n" };
                self.error_text(&[before, &line.unwrap_or_default()[..]].concat());
            } else if !self.bash {
                self.check()?;
            }
            if self.dash {
                return Ok(Vec::new());
            }
            if !self.bash {
                // The rest of the list does not run without this command.
                return Err(Unwind::Interrupt);
            }
            // The list goes on, but not a loop.
            self.halted = true;
            if self.interactive && self.loops > 0 {
                return Err(Unwind::Break(self.loops));
            }
            return Ok(self.statuses.clone());
        } else if self.interactive {
            let trapped = self.traps.traps_interrupt();
            // Without job control the keyboard reached the shell as well.
            let reached = control || self.traps.interrupting() == Some(SIGINT);
            if !trapped {
                self.traps.forget_interrupt();
            }
            let mut goes_on = false;
            let interrupted = if self.bash {
                // The end of any process of a pipeline counts. Up to bash 3.2
                // the next command of the list ran.
                goes_on = self.acts_as(32) && self.loops == 0;
                reached
                    && job
                        .processes
                        .iter()
                        .any(|process| process.state.is_interrupted())
            } else {
                if trapped && control && state.is_interrupted() {
                    // The key reached the job alone, and the shell has an action for it.
                    let _ = send(std::process::id() as i32, SIGINT);
                }
                !trapped && state.is_interrupted()
            };
            if interrupted && (control || !trapped) {
                self.error_text(b"\n");
            }
            // With an action for it, bash still leaves its loops.
            if interrupted && !goes_on && (!trapped || control && self.bash && self.loops > 0) {
                if self.bash {
                    self.statuses = job.statuses();
                }
                self.interrupted = true;
                return Err(Unwind::Interrupt);
            }
        }
        self.announce_deaths();
        self.tell_changes();
        Ok(job.statuses())
    }

    /// Take the terminal back from a job that stopped or ended.
    pub fn take_terminal(&mut self, job: &mut Job) {
        self.terminal.take_back(job, self.interactive);
    }

    /// Let a started job run beside the shell.
    pub fn finish_background(&mut self, mut job: Job) {
        let mut pid = job.id();
        if self.dash {
            pid = job.last();
            job.number = crate::dash::jobs::take_number(self);
        }
        if self.bash {
            pid = job.last();
            job.place = self.shown_directory();
        }
        let number = self.jobs.add(job);
        self.background = Some(pid);
        self.status = 0;
        // Bash says it of the commands of the user, not of those of a file.
        let in_file = self.bash && (self.starting || !self.scripts.is_empty());
        if self.interactive && !in_file && !self.dash {
            self.error_text(format!("[{number}] {pid}\n").as_bytes());
        }
    }

    /// Let the commands of a process substitution run beside the shell. Those
    /// that ended before are only of interest while `$!` names them.
    pub fn finish_process(&mut self, mut job: Job) {
        let last = self.background.replace(job.id());
        self.drop_ended(|job| job.hidden && !last.is_some_and(|last| job.is(last)));
        job.hidden = true;
        self.jobs.add(job);
    }

    /// Let the rest of a pipeline run on without the shell, which left it.
    pub fn leave(&mut self, mut job: Job) {
        (job.hidden, job.left) = (true, true);
        self.jobs.add(job);
    }

    /// How many jobs there are, for the prompt.
    pub fn job_count(&self) -> usize {
        let shown = |job: &&Job| !job.hidden && !job.ended();
        self.jobs.list.iter().filter(shown).count()
    }

    /// Whether this process, which is in no job, has ended. `wait_child` still finds it.
    pub fn has_ended(&mut self, pid: i32) -> bool {
        self.poll_jobs();
        let ended = |state| matches!(state, State::Ended(_));
        self.jobs
            .early
            .iter()
            .any(|&(own, state)| own == pid && ended(state))
    }

    /// See which jobs have changed, without waiting.
    pub fn poll_jobs(&mut self) {
        self.traps.see_children();
        self.poll_until(&[], false);
    }

    /// The same, up to the first news of one of these processes, which is the result.
    fn poll_until(&mut self, pids: &[i32], stops: bool) -> Option<(i32, State)> {
        let changes = self.control || self.jobs.list.iter().any(|job| job.group.is_some());
        loop {
            match sys::wait(-1, false, changes) {
                Ok(Some((pid, status))) => {
                    let state = State::new(status);
                    // Who waits for an end alone does not hear of a stop.
                    if pids.contains(&pid) && (stops || matches!(state, State::Ended(_))) {
                        self.jobs.collected(pid, state);
                        return Some((pid, state));
                    }
                    self.note(pid, state);
                }
                Ok(None) => return None,
                Err(_) => break,
            }
        }
        if self.jobs.inherited {
            return None;
        }
        // There are no children, so nobody will hear of these.
        self.jobs.gone.clear();
        let mut lost = false;
        for job in &mut self.jobs.list {
            for process in &mut job.processes {
                if !matches!(process.state, State::Ended(_)) {
                    process.state = State::Ended(None);
                    (job.changed, lost) = (true, true);
                }
            }
        }
        if lost {
            self.jobs.release();
        }
        None
    }

    /// Whether the user hears of a job at once, for `set -b`.
    pub fn notifies(&self) -> bool {
        self.interactive && self.control && self.option(Opt::Notify) && !self.dash
    }

    /// Tell the user which jobs have changed.
    pub fn notify(&mut self) -> bool {
        let text = self.news();
        self.error_text(&text);
        !text.is_empty()
    }

    /// Collect the children that ended while the shell waits for a key, of which the first
    /// process of a system also has those that others left. The news is for the user now with
    /// `set -b`, and at the next prompt without.
    pub fn collect(&mut self, notify: bool) -> Bytes {
        if !self.has_news(notify) {
            return Bytes::new();
        }
        if notify {
            return self.news();
        }
        self.poll_jobs();
        Bytes::new()
    }

    /// Whether `collect` has something to do. An action or a command of the user can have
    /// looked at the jobs and told nobody.
    pub fn has_news(&self, notify: bool) -> bool {
        let untold = || self.jobs.list.iter().any(|job| job.changed);
        self.interactive && (self.traps.child_changed() || notify && untold())
    }

    /// A session of bash hears of its jobs after each command that it waited
    /// for, but not while it starts. With `-c` it hears of deaths alone.
    fn tell_changes(&mut self) {
        let hears = self.bash && self.interactive && !self.jobs.inherited && !self.captured;
        if !hears || self.jobs.list.is_empty() {
            return;
        }
        if self.starting {
            self.poll_jobs();
            self.drop_ended(|_| true);
        } else if self.from_string {
            self.poll_jobs();
            for job in &mut self.jobs.list {
                job.changed &=
                    !matches!(job.state(), State::Ended(Some(s)) if s.signal().is_none());
            }
            self.notify();
        } else {
            self.poll_jobs();
            self.notify();
        }
    }

    /// The lines for jobs that stopped or ended since the last call, before
    /// a prompt.
    pub fn news(&mut self) -> Bytes {
        // A stopped job that `kill` ended is stopped until its end has been seen, however fast
        // the end came. One that ends just now is told of at the next prompt.
        for job in self.jobs.list.iter_mut().filter(|job| job.ended()) {
            job.again = None;
        }
        self.poll_jobs();
        if self.jobs.quiet {
            self.drop_ended(|_| true);
        }
        let text = self.changes();
        self.drop_ended(|job| job.told);
        text
    }

    fn changes(&mut self) -> Bytes {
        let mut text = Vec::new();
        for job in self.jobs.list.iter().filter(|job| !job.hidden) {
            if let Some(again) = &job.again {
                text.push(b'\n');
                text.extend(again);
                continue;
            }
            if !job.changed {
                continue;
            }
            let died = match job.state() {
                State::Ended(Some(status)) => status.signal(),
                _ => None,
            };
            let quiet = self.bash && died == Some(Signal::PIPE.number());
            if job.state() != State::Running && !quiet {
                if self.bash && matches!(job.state(), State::Stopped(_)) {
                    text.push(b'\n');
                }
                text.extend(self.news_line(job));
            }
        }
        let last = self.background;
        for job in &mut self.jobs.list {
            // `$!` still names a process substitution for `wait`.
            let named = job.hidden && last.is_some_and(|last| job.is(last));
            if job.again.take().is_some() && job.ended() {
                continue;
            }
            job.told |= job.changed && job.ended() && !named;
            job.changed = false;
        }
        text
    }

    fn drop_ended(&mut self, which: impl Fn(&Job) -> bool) {
        for index in (0..self.jobs.list.len()).rev() {
            let job = &self.jobs.list[index];
            if job.ended() && which(job) {
                self.jobs.remove(index);
            }
        }
    }

    /// The first words of the jobs, or only of those that are stopped, or not.
    pub fn job_names(&mut self, stopped: Option<bool>) -> Vec<Bytes> {
        self.poll_jobs();
        let wanted = |job: &&Job| {
            let state = job.state();
            !job.hidden
                && match stopped {
                    None => true,
                    Some(true) => matches!(state, State::Stopped(_)),
                    Some(false) => state == State::Running,
                }
        };
        let jobs = self.jobs.list.iter().filter(wanted);
        let words = jobs.map(|job| job.text.split(u8::is_ascii_whitespace).next());
        words
            .map(|word| word.unwrap_or_default().to_vec())
            .collect()
    }

    /// Whether an interactive shell can end. The first time, stopped jobs
    /// hold it back.
    pub fn may_leave(&mut self) -> bool {
        self.poll_jobs();
        let stopped = self.jobs.any_stopped();
        let lists = self.toggles.is(Toggle::CheckJobs);
        let running = lists && self.job_count() > 0;
        if !self.interactive || self.jobs.warned > 0 || !stopped && !running {
            return true;
        }
        let what = if stopped { "stopped" } else { "running" };
        let mut text = format!("There are {what} jobs.\n").into_bytes();
        if self.dash {
            text = b"You have stopped jobs.\n".to_vec();
        }
        if lists {
            let jobs = self.jobs.list.iter();
            let shown = jobs.filter(|job| !job.hidden && !job.ended());
            text.extend(shown.flat_map(|job| self.job_line(job, false)));
        }
        self.error_text(&text);
        self.jobs.warned = 2;
        false
    }

    /// What the end of the session means for the jobs. Bash leaves those that
    /// run alone, unless `huponexit` is on in a login shell.
    pub fn leave_jobs(&mut self) {
        let toggles = &self.toggles;
        let all = toggles.is(Toggle::HupOnExit) && toggles.is(Toggle::LoginShell);
        if !self.bash || all {
            self.hang_up();
        } else if !self.jobs.inherited {
            let jobs = self.jobs.list.iter();
            for job in jobs.filter(|job| matches!(job.state(), State::Stopped(_))) {
                let _ = job.signal(SIGTERM);
                let _ = job.signal(SIGCONT);
            }
        }
    }

    /// Pass on the end of the session to the jobs.
    pub fn hang_up(&mut self) {
        if self.jobs.inherited || !self.interactive {
            return;
        }
        let jobs = self.jobs.list.iter();
        for job in jobs.filter(|job| !job.ended() && !job.kept) {
            let _ = job.signal(SIGHUP);
            if let State::Stopped(_) = job.state() {
                let _ = job.signal(SIGCONT);
            }
        }
    }

    /// The same, where the number of a process can stand for its job.
    fn find_job_or_process(&self, command: &str, id: &[u8]) -> Option<usize> {
        if !id.iter().all(u8::is_ascii_digit) {
            return self.find_job(command, id);
        }
        let pid = number(id).and_then(|n| i32::try_from(n).ok());
        let own = |job: &Job| !job.hidden && pid.is_some_and(|pid| job.has(pid));
        let index = self.jobs.list.iter().position(own);
        if index.is_none() {
            self.error_about(&[command.as_bytes(), b": ", id].concat(), "no such job");
        }
        index
    }

    /// Find a job by its ID or by its text as the shell shows it.
    fn job_named(&self, id: &[u8]) -> Result<usize, Missing> {
        self.jobs.find(id, |job| self.job_text(job))
    }

    /// Find a job for a built-in, or write why it is missing.
    fn find_job(&self, command: &str, id: &[u8]) -> Option<usize> {
        let found = if self.jobs.inherited && ["bg", "fg", "wait"].contains(&command) {
            Err(Missing::Job)
        } else {
            match self.job_named(id) {
                // In bash the only job is the previous one as well.
                Err(Missing::Job) if self.bash && id == b"%-" => self.job_named(b"%+"),
                found => found,
            }
        };
        let subject = [command.as_bytes(), b": ", id].concat();
        match found {
            Ok(index) => return Some(index),
            Err(Missing::Job) => self.error_about(&subject, "no such job"),
            Err(Missing::Ambiguous) if self.bash => {
                // The message has the text without the characters that say how
                // it names a job.
                let text = id.strip_prefix(b"%").unwrap_or(id);
                let text = text.strip_prefix(b"?").unwrap_or(text);
                let short = [command.as_bytes(), b": ", text].concat();
                self.error_about(&short, "ambiguous job spec");
                if ["jobs", "disown"].contains(&command) {
                    self.error_about(&subject, "no such job");
                }
            }
            Err(Missing::Ambiguous) => self.error_about(&subject, "ambiguous job spec"),
        }
        None
    }
}

/// How a job or a process is, in a column of its own.
fn described(state: State, posix: bool) -> String {
    let (text, after) = match state {
        // POSIX.1-2024 has these words.
        State::Stopped(number) if posix => (format!("Stopped({})", signal::signame(number)), ""),
        State::Ended(Some(status)) if posix && status.signal().is_none() && state.status() != 0 => {
            (format!("Done({})", state.status()), "")
        }
        State::Ended(Some(status)) if status.signal().is_some() => {
            let core = if status.core_dumped() {
                "(core dumped) "
            } else {
                ""
            };
            (signal::describe(status.signal().unwrap_or_default()), core)
        }
        State::Ended(_) if state.status() != 0 => (format!("Exit {}", state.status()), ""),
        State::Stopped(SIGTTIN) => ("Stopped (tty input)".into(), ""),
        State::Stopped(SIGTTOU) => ("Stopped (tty output)".into(), ""),
        State::Stopped(signal) if signal != SIGTSTP => ("Stopped (signal)".into(), ""),
        _ => (state.text(), ""),
    };
    // Nothing is between a text of this width and what follows, as in the original.
    format!("{text:<24}{after}")
}

/// The processes of a job with their commands, one in each line. One that is
/// like the one before it does not repeat how it is.
fn table(job: &Job, commands: &[Bytes], posix: bool) -> Bytes {
    let mut text = Vec::new();
    let mut last = None;
    for (i, process) in job.processes.iter().enumerate() {
        let state = if last.replace(process.state) == Some(process.state) {
            " ".repeat(22)
        } else {
            let ended = matches!(process.state, State::Ended(_));
            described(process.state, posix && ended)
        };
        let start = if i == 0 { "" } else { "\n     " };
        text.extend(format!("{start}{:>5} {state}", process.pid).bytes());
        if let Some(command) = commands.get(i) {
            text.extend_from_slice(if i == 0 { b"" } else { b"| " });
            text.extend(command);
        }
    }
    text
}

pub fn jobs(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (known, synopsis) = if shell.bash {
        (
            &b"lnprsx"[..],
            "[-lnprs] [jobspec ...] or jobs -x command [args]",
        )
    } else {
        (&b"lp"[..], "[-lp] [job_id ...]")
    };
    let (letters, ids) = match letters(shell, args, known, synopsis) {
        Ok(found) => found,
        Err(status) => return Ok(status),
    };
    let has = |letter| letters.contains(&letter);
    if has(b'x') {
        if letters[0] != b'x' {
            shell.error(b"jobs: no other options allowed with `-x'");
            return Ok(1);
        }
        return with_processes(shell, ids);
    }
    let wanted = |job: &Job| {
        let state = job.state();
        (!has(b'r') || state == State::Running)
            && (!has(b's') || matches!(state, State::Stopped(_)))
            && (!has(b'n') || job.changed)
    };
    let letters: Vec<_> = letters
        .iter()
        .copied()
        .filter(|b| b"lp".contains(b))
        .collect();
    shell.announce_deaths();
    shell.poll_jobs();
    let mut status = 0;
    let mut chosen = Vec::new();
    let line = |shell: &Shell, index: usize| {
        let job = &shell.jobs.list[index];
        match letters.last() {
            Some(b'p') => format!("{}\n", job.first()).into_bytes(),
            letter => shell.job_line(job, letter.is_some()),
        }
    };
    let mut text = Vec::new();
    let recalled = if ids.is_empty() {
        Vec::new()
    } else {
        shell.jobs.recall_waited()
    };
    if ids.is_empty() {
        let shown = |job: &Job| !job.hidden && wanted(job);
        chosen.extend((0..shell.jobs.list.len()).filter(|&i| shown(&shell.jobs.list[i])));
    }
    for id in ids {
        match shell.find_job("jobs", id) {
            Some(index) => {
                chosen.push(index);
                status = write_out(shell, b"jobs", &line(shell, index))?.max(status);
            }
            None => status = 1,
        }
    }
    if ids.is_empty() {
        for &index in &chosen {
            text.extend(line(shell, index));
        }
    }
    status = write_out(shell, b"jobs", &text)?.max(status);
    if letters.last() != Some(&b'p') {
        // The user knows now, so an ended job can go.
        let told: Vec<_> = chosen.iter().map(|&i| shell.jobs.list[i].number).collect();
        let script = shell.bash && !shell.interactive && !shell.jobs.inherited;
        shell.jobs.told.clear();
        for &number in told.iter().filter(|_| script) {
            let index = shell.jobs.index(number);
            if let Some(index) = index.filter(|&i| shell.jobs.list[i].ended()) {
                let job = shell.jobs.remove(index);
                shell.jobs.told.push(Job {
                    waited: false,
                    ..job
                });
            }
        }
        shell.drop_ended(|job| told.contains(&job.number));
        for job in &mut shell.jobs.list {
            job.changed &= !told.contains(&job.number);
            job.again.take_if(|_| told.contains(&job.number));
        }
    }
    shell.jobs.dismiss(&recalled);
    Ok(status)
}

/// Run a command with the number of a process in place of each job.
fn with_processes(shell: &mut Shell, words: &[Bytes]) -> Flow<i32> {
    if words.is_empty() {
        return Ok(0);
    }
    let words = words.iter().map(|word| {
        let job = word.starts_with(b"%").then(|| shell.job_named(word));
        match job {
            Some(Ok(index)) => shell.jobs.list[index].id().to_string().into(),
            Some(Err(Missing::Ambiguous)) => {
                let subject = [b"jobs: ", &word[1..]].concat();
                shell.error_about(&subject, "ambiguous job spec");
                word.clone()
            }
            _ => word.clone(),
        }
    });
    let words = words.collect();
    shell.run_words(words, &[], &[], Lookup::All, false)?;
    Ok(shell.status)
}

/// `disown`: forget jobs, or with `-h` keep the end of the session from them.
pub fn disown(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let synopsis = "[-h] [-ar] [jobspec ... | pid ...]";
    let (letters, ids) = match letters(shell, args, b"ahr", synopsis) {
        Ok(found) => found,
        Err(status) => return Ok(status),
    };
    shell.poll_jobs();
    let has = |letter| letters.contains(&letter);
    if ids.is_empty() && (has(b'a') || has(b'r')) {
        let jobs = shell.jobs.list.iter().filter(|job| !job.hidden);
        let wanted = jobs.filter(|job| !has(b'r') || job.state() == State::Running);
        let numbers: Vec<_> = wanted.map(|job| job.number).collect();
        for number in numbers {
            shell.forget_job(number, has(b'h'));
        }
        return Ok(0);
    }
    if ids.is_empty() {
        let Some(current) = shell.jobs.order()[0] else {
            shell.error_about(b"disown: current", "no such job");
            return Ok(1);
        };
        shell.forget_job(current, has(b'h'));
    }
    let mut status = 0;
    for id in ids {
        let recalled = shell.jobs.recall_waited();
        match shell.find_job_or_process("disown", id) {
            Some(index) => {
                let number = shell.jobs.list[index].number;
                shell.forget_job(number, has(b'h'));
            }
            None => status = 1,
        }
        shell.jobs.dismiss(&recalled);
    }
    Ok(status)
}

/// `suspend`: stop the shell until something continues it.
pub fn suspend(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (letters, rest) = match letters(shell, args, b"f", "[-f]") {
        Ok(found) => found,
        Err(status) => return Ok(status),
    };
    let fail = |shell: &Shell, reason| {
        shell.error_about(b"suspend", reason);
        Ok(1)
    };
    if !rest.is_empty() {
        return fail(shell, "too many arguments");
    }
    if letters.is_empty() {
        if !shell.control {
            return fail(shell, "cannot suspend: no job control");
        }
        if shell.toggles.is(Toggle::LoginShell) {
            return fail(shell, "cannot suspend a login shell");
        }
    }
    // The shell that started this one gets the terminal in the meantime.
    let control = shell.control;
    shell.stop_control();
    let _ = send(std::process::id() as i32, SIGSTOP);
    if control && !shell.start_control() {
        shell.set_option(Opt::Monitor as usize, false);
    }
    Ok(0)
}

/// The operands of `bg` and `fg`, or the status without job control.
fn controlled(shell: &mut Shell, args: &[Bytes], synopsis: &str) -> Result<Vec<Bytes>, i32> {
    let (_, ids) = letters(shell, args, b"", synopsis)?;
    if !shell.control {
        shell.error_about(&args[0], "no job control");
        return Err(1);
    }
    shell.poll_jobs();
    if ids.is_empty() {
        if shell.bash && (shell.jobs.inherited || shell.job_named(b"%+").is_err()) {
            shell.error_about(&[&args[0], &b": current"[..]].concat(), "no such job");
            return Err(1);
        }
        return Ok(vec![b"%+".to_vec()]);
    }
    Ok(ids.to_vec())
}

/// Whether a job can be resumed. If not, the reason is written.
fn can_resume(shell: &mut Shell, command: &str, index: usize) -> bool {
    let job = &shell.jobs.list[index];
    let reason = if job.ended() {
        "job has terminated".to_owned()
    } else if job.group.is_none() {
        format!("job {} started without job control", job.number)
    } else {
        return true;
    };
    shell.error_about(command.as_bytes(), &reason);
    false
}

pub fn fg(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let ids = match controlled(shell, args, "[job_id]") {
        Ok(ids) => ids,
        Err(status) => return Ok(status),
    };
    let Some(index) = shell.find_job("fg", &ids[0]) else {
        return Ok(1);
    };
    if !can_resume(shell, "fg", index) {
        return Ok(1);
    }
    let job = &shell.jobs.list[index];
    let line = [&shell.job_text(job)[..], &shell.job_place(job, b" "), b"\n"].concat();
    write_out(shell, b"fg", &line)?;
    let mut job = shell.jobs.remove(index);
    job.terminal = shell.terminal.has_group(sys::own_group());
    if let Some(group) = job.group.filter(|_| job.terminal) {
        if shell.interactive {
            shell.terminal.set_modes(job.modes.take());
        }
        shell.terminal.give_to(group);
    }
    if let Err(error) = job.resume() {
        shell.error_about(b"fg", &file_error(&error));
    }
    if let Some(group) = job.group.filter(|_| job.terminal) {
        shell.pass_keys(group);
    }
    shell.finish_foreground(job)?;
    Ok(shell.status)
}

pub fn bg(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let ids = match controlled(shell, args, "[job_id ...]") {
        Ok(ids) => ids,
        Err(status) => return Ok(status),
    };
    let mut status = 0;
    for id in ids {
        let Some(index) = shell.find_job("bg", &id) else {
            status = 1;
            continue;
        };
        if !can_resume(shell, "bg", index) {
            status = 1;
            continue;
        }
        let job = &mut shell.jobs.list[index];
        let (number, pid) = (job.number, job.last());
        if job.state() == State::Running {
            let reason = format!("job {number} already in background");
            shell.error_about(b"bg", &reason);
            continue;
        }
        let job = &shell.jobs.list[index];
        let line = if shell.bash {
            let mark = shell.jobs.mark(job).to_string();
            let start = format!("[{number}]{} ", mark.trim());
            let place = shell.job_place(job, b"  ");
            let text = shell.job_text(job);
            [start.as_bytes(), &text, b" &", &place, b"\n"].concat()
        } else {
            [format!("[{number}] ").as_bytes(), &job.text, b"\n"].concat()
        };
        // The job writes only after its own line.
        status = write_out(shell, b"bg", &line)?.max(status);
        if let Err(error) = shell.jobs.list[index].resume() {
            shell.error_about(b"bg", &file_error(&error));
            status = 1;
            continue;
        }
        if shell.bash {
            shell.jobs.sort_running();
        } else {
            shell.jobs.touch(number);
        }
        shell.background = Some(pid);
    }
    Ok(status)
}

impl Shell {
    /// The process and the status of a job that is stopped, which bash does
    /// not wait for.
    fn held_job(&self, number: usize) -> Option<(i32, i32)> {
        let job = &self.jobs.list[self.jobs.index(number)?];
        let held = self.bash && self.control && matches!(job.state(), State::Stopped(_));
        held.then(|| (job.last(), job.state().status()))
    }

    /// Wait for a job in the list. The result is the number of a signal that
    /// interrupted the wait. With `ends` a job that stops has not ended.
    pub fn wait_job(&mut self, number: usize, pid: Option<i32>, ends: bool) -> Result<i32, i32> {
        let held = self.bash && self.control && !ends;
        loop {
            let Some(index) = self.jobs.index(number) else {
                return Ok(NOT_FOUND.into());
            };
            let job = &self.jobs.list[index];
            // One that stopped has not ended, so it keeps the wait going.
            let ended = |p: &Process| matches!(p.state, State::Ended(_));
            let process = job
                .processes
                .iter()
                .position(|p| !ended(p) && pid.is_none_or(|pid| p.pid == pid));
            let Some(process) = process else {
                let one = job.processes.iter().find(|p| Some(p.pid) == pid);
                return Ok(one.map_or(job.state(), |p| p.state).status());
            };
            let (child, control) = (job.processes[process].pid, job.group.is_some());
            let Some((_, state)) = self.await_child(&[child], control, self.wakes()) else {
                return Err(self.wakes()(&self.traps).unwrap_or(0));
            };
            self.child_changed(child, state);
            let job = &self.jobs.list[index];
            if held && matches!(job.state(), State::Stopped(_)) {
                return Ok(job.state().status());
            }
        }
    }

    /// Keep the news about a process of a job, and tell of its death.
    fn child_changed(&mut self, pid: i32, state: State) {
        let Some(index) = self.jobs.list.iter().position(|job| job.has(pid)) else {
            return;
        };
        // Ending a background command with SIGTERM is routine.
        let routine = |state| matches!(state, State::Ended(Some(s)) if s.signal() == Some(SIGTERM));
        if self.dash || !routine(state) {
            self.report_death(state);
        }
        let job = &mut self.jobs.list[index];
        for process in job.processes.iter_mut().filter(|p| p.pid == pid) {
            process.state = state;
        }
        let stopped = matches!(state, State::Stopped(_));
        job.changed |= self.interactive || stopped;
        if stopped {
            self.jobs.release();
        }
        // The last command says how the job ended, whichever process was collected last.
        let job = &self.jobs.list[index];
        if self.bash && !self.interactive && job.ended() && !routine(job.state()) {
            self.report_job(job);
        }
    }

    /// Take a job out of the list, with only how its processes end left for
    /// `wait`. A job that is `kept` stays, but does not hear of the end of the session.
    fn forget_job(&mut self, number: usize, kept: bool) {
        if let Some(index) = self.jobs.index(number) {
            if kept {
                self.jobs.list[index].kept = true;
                return;
            }
            let job = &self.jobs.list[index];
            if let (State::Stopped(_), Some(group)) = (job.state(), job.group) {
                let text = format!("deleting stopped job {number} with process group {group}");
                self.error(format!("warning: {text}").as_bytes());
            }
            self.jobs.let_go(number);
        }
    }
}

/// The options of `wait` that bash has.
#[derive(Default)]
struct Waits {
    /// End with the first job that ends.
    next: bool,
    /// Go on when a job stops.
    ends: bool,
    /// The variable for the number of the job.
    name: Option<Bytes>,
}

/// The options of bash and the operands, or the status after an error.
fn wait_options<'a>(shell: &Shell, args: &'a [Bytes]) -> Result<(Waits, &'a [Bytes]), i32> {
    const SYNOPSIS: &str = "[-fn] [-p var] [id ...]";
    let mut found = Waits::default();
    let mut rest = &args[1..];
    while let Some(group) = rest.first().and_then(|word| word.strip_prefix(b"-")) {
        if group.is_empty() {
            break;
        }
        rest = &rest[1..];
        if group == b"-" {
            break;
        }
        for (i, letter) in group.iter().enumerate() {
            match letter {
                b'n' => found.next = true,
                b'f' => found.ends = true,
                b'p' => {
                    // The name follows in the same word or in the next one.
                    let own = &group[i + 1..];
                    let name = if own.is_empty() {
                        let next = rest.split_first();
                        rest = next.map_or(rest, |(_, after)| after);
                        next.map(|(name, _)| name.clone())
                    } else {
                        Some(own.to_vec())
                    };
                    let Some(name) = name else {
                        shell.error(b"wait: -p: option requires an argument");
                        return Err(usage(shell, "wait", SYNOPSIS));
                    };
                    found.name = Some(name);
                    break;
                }
                _ => {
                    shell.error(&[b"wait: -", &[*letter][..], b": invalid option"].concat());
                    return Err(usage(shell, "wait", SYNOPSIS));
                }
            }
        }
    }
    Ok((found, rest))
}

pub fn wait(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (how, ids) = if shell.bash {
        match wait_options(shell, args) {
            Ok(found) => found,
            Err(status) => return Ok(status),
        }
    } else {
        (Waits::default(), &operands(args)[1..])
    };
    shell.poll_jobs();
    let mut last = None;
    if let Some(name) = &how.name {
        if !check_reference(shell, "wait", name) {
            return Ok(1);
        }
        if is_name(name) {
            let words = [&b"wait"[..], b"-v", b"--", name].map(<[u8]>::to_vec);
            if unset(shell, &words)? != 0 {
                return Ok(1);
            }
        }
    }
    let status = if how.next {
        wait_next(shell, ids, &mut last)?
    } else {
        wait_for(shell, ids, how.ends, &mut last)?
    };
    if let (Some(name), Some(pid)) = (&how.name, last) {
        set_reference(shell, name, pid.to_string().into())?;
    }
    shell.drop_coprocesses();
    if shell.bash && shell.control {
        // The key was for the script alone, which does not have the status of `wait` then.
        shell.heed_interrupt()?;
    }
    Ok(status)
}

/// Wait until one of the jobs ends, or any job. `last` gets its number.
fn wait_next(shell: &mut Shell, ids: &[Bytes], last: &mut Option<i32>) -> Flow<i32> {
    shell.jobs.disown();
    let mut wanted = Vec::new();
    for id in ids {
        let index = shell.find_job_or_process("wait", id);
        wanted.extend(index.map(|index| shell.jobs.list[index].number));
    }
    loop {
        let jobs = shell.jobs.list.iter().enumerate();
        let chosen: Vec<_> = jobs
            .filter(|(_, job)| {
                if ids.is_empty() {
                    !job.hidden
                } else {
                    wanted.contains(&job.number)
                }
            })
            .collect();
        if let Some((index, job)) = chosen.iter().find(|(_, job)| job.ended()) {
            let (index, number) = (*index, job.number);
            *last = Some(job.last());
            let status = job.state().status();
            shell.tell_changes();
            // The news can have removed it already.
            if shell
                .jobs
                .list
                .get(index)
                .is_some_and(|job| job.number == number)
            {
                shell.jobs.remove(index);
            }
            return Ok(status);
        }
        let running = chosen
            .iter()
            .filter(|(_, job)| job.state() == State::Running);
        let pids: Vec<_> = running.flat_map(|(_, job)| job.running()).collect();
        if pids.is_empty() {
            return Ok(NOT_FOUND.into());
        }
        let control = shell.control;
        match shell.await_child(&pids, control, shell.wakes()) {
            Some((pid, state)) => shell.child_changed(pid, state),
            None => return Ok(128 + shell.wakes()(&shell.traps).unwrap_or(0)),
        }
    }
}

fn wait_for(shell: &mut Shell, ids: &[Bytes], ends: bool, last: &mut Option<i32>) -> Flow<i32> {
    if ids.is_empty() {
        shell.jobs.disown();
        let last = shell.background;
        // The last job stays for a later `wait` of bash if it ended before its
        // turn came.
        let mut kept = None;
        // Bash waits for every process substitution that it still knows.
        let own = |job: &&Job| {
            !job.hidden || shell.bash && !job.left || last.is_some_and(|last| job.is(last))
        };
        let numbers: Vec<_> = shell
            .jobs
            .list
            .iter()
            .filter(own)
            .map(|job| job.number)
            .collect();
        for number in numbers {
            let own = |job: &&Job| job.number == number;
            let own = shell.jobs.list.iter().find(own).filter(|_| shell.bash);
            if own.is_some_and(|job| !job.hidden && Some(job.last()) == last) {
                shell.poll_jobs();
                let own = |job: &Job| job.number == number && job.ended();
                kept = shell.jobs.list.iter().any(own).then_some(number);
            }
            if let Some((id, _)) = shell.held_job(number).filter(|_| !ends) {
                let text = format!("wait: warning: job {number}[{id}] stopped");
                shell.error(text.as_bytes());
                continue;
            }
            let running = |job: &Job| job.number == number && !job.ended();
            let waits = shell.jobs.list.iter().any(running);
            if let Err(signal) = shell.wait_job(number, None, ends) {
                return Ok(128 + signal);
            }
            // The end of each wait brings the news of all jobs. One that ends
            // before its own turn and after that is not told of.
            if waits {
                shell.tell_changes();
            }
        }
        if shell.bash && shell.interactive {
            for job in shell.jobs.list.iter_mut().filter(|job| job.ended()) {
                job.changed = false;
                job.told = true;
            }
        }
        shell.drop_ended(|job| Some(job.number) != kept);
        shell.jobs.past.clear();
        return Ok(0);
    }
    let mut status = 0;
    for word in ids {
        *last = None;
        let mut named = None;
        let (index, pid) = if word.starts_with(b"%") {
            let recalled = shell.jobs.recall();
            let found = shell.find_job("wait", word);
            let found = found.map(|index| shell.jobs.list[index].number);
            shell.jobs.dismiss(&recalled);
            if let Some(number) = found.filter(|number| recalled.contains(number)) {
                // Nothing knows them after this.
                let told = std::mem::take(&mut shell.jobs.told);
                if let Some(job) = told.iter().find(|job| job.number == number) {
                    status = job.state().status();
                    *last = Some(job.last());
                }
                continue;
            }
            (found.and_then(|number| shell.jobs.index(number)), None)
        } else {
            let pid = number(word).and_then(|n| i32::try_from(n).ok());
            let digit = word.first().is_some_and(u8::is_ascii_digit) || !shell.bash;
            let Some(pid) = pid.filter(|&pid| pid > 0 && digit) else {
                let subject = [b"wait: `", &word[..], b"'"].concat();
                shell.error_about(&subject, "not a pid or valid job spec");
                status = 1;
                continue;
            };
            let own =
                |job: &Job| !shell.jobs.inherited && job.processes.iter().any(|p| p.pid == pid);
            let index = shell.jobs.list.iter().position(own);
            if index.is_none() {
                let mut past = shell.jobs.past.iter();
                let past = past.find(|(own, _)| *own == pid && !shell.jobs.inherited);
                if let Some((_, ended)) = past.filter(|_| shell.bash) {
                    status = *ended;
                    *last = Some(pid);
                    continue;
                }
                // `disown` took it away, and the process still runs.
                if !shell.jobs.inherited && shell.jobs.gone.contains(&pid) {
                    let Some((_, state)) = shell.await_child(&[pid], false, shell.wakes()) else {
                        return Ok(128 + shell.wakes()(&shell.traps).unwrap_or(0));
                    };
                    shell.jobs.gone.retain(|own| *own != pid);
                    shell.jobs.keep(pid, state);
                    status = state.status();
                    *last = Some(pid);
                    continue;
                }
                shell.error(format!("wait: pid {pid} is not a child of this shell").as_bytes());
            }
            // Each number that `$!` can have stands for the job.
            let jobs = &shell.jobs.list;
            let whole = index.is_some_and(|i| jobs[i].is(pid));
            named = Some(pid);
            (index, (!whole).then_some(pid))
        };
        let Some(index) = index else {
            status = NOT_FOUND.into();
            continue;
        };
        let number = shell.jobs.list[index].number;
        let named = named.unwrap_or(shell.jobs.list[index].last());
        if let Some((_, held)) = shell.held_job(number).filter(|_| !ends) {
            if word.starts_with(b"%") {
                let text = format!("warning: wait_for_job: job {number} is stopped");
                shell.error(text.as_bytes());
            }
            status = held;
            *last = Some(named);
            continue;
        }
        status = match shell.wait_job(number, pid, ends) {
            Ok(status) => status,
            Err(signal) => return Ok(128 + signal),
        };
        *last = Some(named);
        shell.tell_changes();
        if let Some(index) = shell.jobs.index(number).filter(|_| pid.is_none()) {
            if shell.jobs.list[index].ended() {
                let job = shell.jobs.remove(index);
                shell.jobs.told.clear();
                if shell.bash && !shell.interactive && !job.hidden {
                    shell.jobs.told.push(Job {
                        waited: true,
                        ..job
                    });
                }
            }
        }
    }
    Ok(status)
}

pub fn kill(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let synopsis = if shell.bash {
        "[-s sigspec | -n signum | -sigspec] pid | jobspec ... or kill -l [sigspec]"
    } else {
        "[-s signal | -signal] pid | job_id ... or kill -l [status ...]"
    };
    let invalid = |shell: &Shell, word: &[u8]| {
        shell.error(&[b"kill: ", word, b": invalid signal specification"].concat());
        Ok(1)
    };
    let mut words = &args[1..];
    let mut signal = SIGTERM;
    match words.first().and_then(|word| word.strip_prefix(b"-")) {
        None | Some(b"" | b"-") => {}
        Some(b"l") => return list_signals(shell, &words[1..]),
        Some(b"L") if shell.bash => return list_signals(shell, &words[1..]),
        Some(b"s" | b"n") => {
            let Some(name) = words.get(1) else {
                let subject = [b"kill: ", &words[0][..]].concat();
                shell.error_about(&subject, "option requires an argument");
                return Ok(1);
            };
            match traps::parse(name) {
                Some(number) => signal = number,
                None => return invalid(shell, name),
            }
            words = &words[2..];
        }
        Some(name) => {
            match traps::parse(name) {
                Some(number) => signal = number,
                None => return invalid(shell, name),
            }
            words = &words[1..];
        }
    }
    if words.first().is_some_and(|word| word == b"--") {
        words = &words[1..];
    }
    if words.is_empty() {
        return Ok(usage(shell, "kill", synopsis));
    }
    let mut status = 0;
    for word in words {
        let mut subject = word.clone();
        let result = if word.starts_with(b"%") {
            shell.poll_jobs();
            let mut recalled = shell.jobs.recall_waited();
            let index = shell.find_job("kill", word);
            let found = index.map(|index| shell.jobs.list[index].number);
            // One that ended is no error, and the next `jobs` tells of it again.
            let ended = found.is_some_and(|number| recalled.contains(&number));
            recalled.retain(|number| Some(*number) != found);
            shell.jobs.dismiss(&recalled);
            if ended {
                continue;
            }
            let Some(index) = found.and_then(|number| shell.jobs.index(number)) else {
                status = 1;
                continue;
            };
            let job = &shell.jobs.list[index];
            let stopped = matches!(job.state(), State::Stopped(_));
            let tells = shell.bash && shell.interactive && stopped && signal != SIGCONT;
            let again = tells.then(|| shell.news_line(job));
            let job = &mut shell.jobs.list[index];
            subject = job.leader().to_string().into_bytes();
            let sent = job.signal(signal);
            job.again = again.filter(|_| sent.is_ok());
            // A stopped job could not act on these.
            let held = [SIGHUP, SIGTERM].contains(&signal);
            if held && matches!(job.state(), State::Stopped(_)) {
                let _ = job.signal(SIGCONT);
            }
            if sent.is_ok() && (held || [SIGCONT, SIGKILL].contains(&signal)) {
                job.resumed(None);
            }
            sent
        } else {
            let Some(pid) = number(word).and_then(|n| i32::try_from(n).ok()) else {
                let subject = [b"kill: ", &word[..]].concat();
                shell.error_about(&subject, "arguments must be process or job IDs");
                status = 1;
                continue;
            };
            let sent = send(pid, signal);
            if sent.is_ok() && pid > 0 && [SIGCONT, SIGKILL].contains(&signal) {
                for job in &mut shell.jobs.list {
                    job.resumed(Some(pid));
                }
            }
            sent
        };
        if let Err(error) = result {
            // The same number everywhere, which std does not name.
            const ESRCH: i32 = 3;
            let reason = match error.raw_os_error() {
                Some(ESRCH) => "No such process".to_owned(),
                _ => file_error(&error),
            };
            shell.error(&[b"kill: (", &subject[..], b") - ", reason.as_bytes()].concat());
            status = 1;
        }
    }
    Ok(status)
}

/// `kill -l`: the list of names, or what a number or a name stands for.
fn list_signals(shell: &mut Shell, words: &[Bytes]) -> Flow<i32> {
    let mut text = Vec::new();
    let mut status = 0;
    if words.is_empty() && shell.lenient() {
        text = traps::signal_table().into();
    } else if words.is_empty() {
        text = traps::named()
            .map(traps::name)
            .collect::<Vec<_>>()
            .join(" ")
            .into();
        text.push(b'\n');
    }
    for word in words {
        // An exit status stands for the signal that caused it.
        let value = number(word).map(|n| if n > 128 { n - 128 } else { n });
        let short = value.map(|n| n.to_string().into_bytes());
        match traps::parse(short.as_ref().unwrap_or(word)) {
            Some(number) if value.is_some() => {
                text.extend(format!("{}\n", traps::name(number)).as_bytes());
            }
            Some(number) => text.extend(format!("{number}\n").as_bytes()),
            None => {
                write_first(shell, b"kill", &mut text)?;
                shell.error(&[b"kill: ", &word[..], b": invalid signal specification"].concat());
                status = 1;
            }
        }
    }
    Ok(write_out(shell, b"kill", &text)?.max(status))
}
