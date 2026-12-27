//! The jobs of a session, which the user stops, lists, and brings forward again.
use crate::{
    programs::{Broken, Run},
    session::Shell,
    text::shown,
};
use bu_jobs::{Missing, State};
use bu_sys::shell as sys;
use std::rc::Rc;

impl Shell {
    /// Take the terminal, and give each command from now on a process group of its own.
    pub fn take_control(&self) {
        let mut terminal = self.terminal.borrow_mut();
        terminal.file = bu_jobs::open_terminal();
        let has = terminal.file.is_some() && terminal.enter();
        self.control.set(has);
    }

    /// See how all programs are now.
    pub fn look(&self) {
        let runs = self.runs.borrow().clone();
        for run in runs.iter().filter(|run| !run.is_done()) {
            self.look_at(run);
        }
        self.jobs.borrow_mut().poll_gone();
    }

    /// Forget a job that goes on. Only how its programs end is kept, for `wait`.
    pub fn let_go(&self, run: &Rc<Run>) {
        self.list_job(run);
        self.runs.borrow_mut().retain(|own| !Rc::ptr_eq(own, run));
        self.jobs.borrow_mut().let_go(run.number.get());
    }

    /// Put programs that run in the background in the list, and tell the user.
    fn announce(&self, run: &Run) {
        let number = self.list_job(run);
        self.with_job(run, |job| job.changed = false);
        self.error_text(format!("[{number}] {}\n", run.pid).as_bytes());
    }

    /// Put programs that run in the background in the list, and tell a user who is there.
    pub fn tell_of(&self, run: &Run) {
        if self.interactive.get() {
            self.announce(run);
        } else {
            self.list_job(run);
        }
    }

    /// Tell what changed since the last prompt.
    pub fn tell_news(&self) {
        self.look();
        let runs = self.runs.borrow().clone();
        for run in runs.iter().filter(|run| run.number.get() != 0) {
            let changed = self.with_job(run, |job| std::mem::take(&mut job.changed));
            if changed == Some(true) {
                let jobs = self.jobs.borrow();
                let job = jobs
                    .index(run.number.get())
                    .and_then(|at| jobs.list.get(at));
                if let Some(job) = job.filter(|job| job.state() != State::Running) {
                    self.error_text(&jobs.line(job, false));
                }
            }
            if run.is_done() && run.promise.borrow().is_none() {
                self.forget(run);
            }
        }
    }

    /// The job that `%1`, `%+`, or the start of a command names.
    pub fn find_job(&self, id: &[u8]) -> Result<Rc<Run>, String> {
        self.look();
        let jobs = self.jobs.borrow();
        let found = jobs.find(id, |job| job.text.to_vec());
        let number = found.map(|at| jobs.list[at].number).map_err(|missing| {
            let why = match missing {
                Missing::Job if jobs.list.is_empty() => "there are no jobs",
                Missing::Job => "there is no such job",
                Missing::Ambiguous => "more than one job starts like that",
            };
            format!("{}: {why}", shown(id))
        })?;
        let runs = self.runs.borrow();
        let own = runs.iter().find(|run| run.number.get() == number);
        own.cloned()
            .ok_or_else(|| format!("{}: there is no such job", shown(id)))
    }

    /// Let a job go on, and wait for it if it comes to the front. The result is its status then.
    pub fn go_on(&self, run: &Rc<Run>, front: bool) -> Result<Option<i32>, Broken> {
        let text = self
            .with_job(run, |job| job.text.clone())
            .unwrap_or_default();
        self.jobs.borrow_mut().touch(run.number.get());
        if !front {
            let line = format!("[{}] {} &\n", run.number.get(), shown(&text));
            self.error_text(line.as_bytes());
            // It says itself if it ended.
            let _ = self.with_job(run, |job| job.resume());
            return Ok(None);
        }
        let modes = self.with_job(run, |job| job.modes.take()).flatten();
        self.terminal.borrow().set_modes(modes);
        self.bring_forward(run);
        // Whoever sees this can type for the job.
        self.error_text(&[&text[..], b"\n"].concat());
        self.with_job(run, |job| {
            if let State::Stopped(_) = job.state() {
                let _ = job.resume();
            }
        });
        let result = self.wait_for(run);
        if run.is_done() {
            // The user saw it end.
            self.with_job(run, |job| job.changed = false);
        }
        result?;
        let status = run.ended.borrow().as_ref().map(|ended| ended.status);
        if run.promise.borrow().is_none() {
            self.forget(run);
        }
        Ok(status)
    }

    /// The status of programs that ended, or of the signal that stopped them.
    pub fn status_now(&self, run: &Run) -> i32 {
        let ended = run.ended.borrow().as_ref().map(|ended| ended.status);
        ended.unwrap_or_else(|| self.state(run).status())
    }
    /// How a program ended that ran in the background and that the shell let go.
    pub fn past_status(&self, pid: i32) -> Option<i32> {
        let jobs = self.jobs.borrow();
        let mut past = jobs.past.iter();
        past.find(|(own, _)| *own == pid).map(|(_, status)| *status)
    }

    /// Wait for programs that stay in the background. The result is the signal that ended the
    /// wait before they were over, and whose trap has not run.
    pub fn wait_quietly(&self, run: &Run) -> Result<Option<i32>, Broken> {
        self.flush();
        while !run.is_done() {
            self.look_at(run);
            if run.is_done() {
                break;
            }
            if self.is_interrupted() {
                return Err(Broken::Interrupted);
            }
            if let State::Stopped(_) = self.state(run) {
                break;
            }
            if let Some(signal) = self.pending_trap() {
                return Ok(Some(signal));
            }
            if self.serve(None, None).is_err() {
                break;
            }
        }
        self.with_job(run, |job| job.changed = false);
        Ok(None)
    }

    /// Whether the end of the session has to wait, because jobs are stopped and the user has
    /// not heard of it.
    pub fn warns_of_jobs(&self) -> bool {
        self.look();
        let mut jobs = self.jobs.borrow_mut();
        if !jobs.any_stopped() || jobs.warned > 0 {
            return false;
        }
        jobs.warned = 2;
        drop(jobs);
        self.complain("there are stopped jobs");
        true
    }
    /// Another line than `exit` came.
    pub fn forget_warning(&self) {
        let mut jobs = self.jobs.borrow_mut();
        jobs.warned = jobs.warned.saturating_sub(1);
    }

    /// Whether the terminal is ours now.
    pub fn is_in_front(&self) -> bool {
        self.terminal.borrow().has_group(sys::own_group())
    }
}
