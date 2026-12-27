//! What happens while a script waits: programs end, times come, and promises settle.
use crate::{
    library,
    programs::{Broken, Run},
    session::Shell,
};
use bu_jobs::State;
use bu_js::{Call, Handle, Host, ObjId, Res, Value, Vm};
use bu_sys::signal::{SIGTTIN, SIGTTOU};
use std::{rc::Rc, time::Duration};

/// A function that waits for its time.
pub struct Timer {
    pub id: u32,
    due: Duration,
    /// The time to the next one, if it comes again and again.
    every: Option<Duration>,
    call: Handle,
    args: Vec<Handle>,
}

/// The longest wait that `setTimeout` knows, as elsewhere.
const LONGEST: f64 = 2_147_483_647.0;

impl Shell {
    /// `setTimeout`, and `setInterval`.
    pub fn set_timer(&self, vm: &mut Vm, c: &Call, again: bool) -> Res {
        let args = c.args(vm);
        let Some(&f) = args.first().filter(|f| vm.is_callable(**f)) else {
            return vm.type_error("the first argument has to be a function");
        };
        let time = match args.get(1) {
            Some(time) => vm.to_number(*time)?,
            None => 0.0,
        };
        // A time that is no number, or is too long, counts as none.
        let time = if (1.0..=LONGEST).contains(&time) {
            time
        } else {
            1.0
        };
        let time = Duration::from_secs_f64(time.trunc() / 1000.0);
        let id = self.last_timer.get() + 1;
        self.last_timer.set(id);
        let timer = Timer {
            id,
            due: self.elapsed() + time,
            every: again.then_some(time),
            call: vm.keep(f),
            args: args.iter().skip(2).map(|v| vm.keep(*v)).collect(),
        };
        self.timers.borrow_mut().push(timer);
        Ok(id.into())
    }
    pub fn clear_timer(&self, vm: &mut Vm, c: &Call) -> Res {
        let v = c.arg(vm, 0);
        if v.is_nullish() {
            return Ok(Value::Undefined);
        }
        let id = vm.to_number(v)?;
        let mut timers = self.timers.borrow_mut();
        if let Some(at) = timers.iter().position(|own| f64::from(own.id) == id) {
            let timer = timers.remove(at);
            drop(timers);
            release(vm, timer);
        }
        Ok(Value::Undefined)
    }
    /// How long until the next one.
    pub fn next_timer(&self) -> Option<Duration> {
        let due = self.timers.borrow().iter().map(|timer| timer.due).min();
        due.map(|due| due.saturating_sub(self.elapsed()))
    }
    /// Call the function whose time came first.
    fn run_timer(&self, vm: &mut Vm) -> Res<bool> {
        let now = self.elapsed();
        let first = {
            let timers = self.timers.borrow();
            let due = timers.iter().enumerate().filter(|(_, own)| own.due <= now);
            due.min_by_key(|(_, own)| own.due).map(|(at, _)| at)
        };
        let Some(at) = first else {
            return Ok(false);
        };
        let mut timers = self.timers.borrow_mut();
        let timer = &mut timers[at];
        let f = vm.kept(&timer.call);
        let args: Vec<_> = timer.args.iter().map(|v| vm.kept(v)).collect();
        if let Some(every) = timer.every {
            timer.due = now + every;
        } else {
            let timer = timers.remove(at);
            release(vm, timer);
        }
        drop(timers);
        if let Err(error) = vm.call(f, Value::Undefined, &args) {
            self.failed(vm, error)?;
        }
        Ok(true)
    }

    /// Tell of an error that no code took. In a script it is the end.
    pub fn failed(&self, vm: &mut Vm, error: Value) -> Res<()> {
        if error == Value::Empty {
            return Err(error);
        }
        self.report(vm, error);
        self.status.set(1);
        if self.strict.get() {
            self.leaving.set(Some(1));
            return Err(Value::Empty);
        }
        Ok(())
    }

    /// Do what is due, without a wait. The result says whether there was something.
    pub fn turn(&self, vm: &mut Vm) -> Res<bool> {
        self.run_traps(vm)?;
        vm.run_jobs()?;
        self.end_trap(vm);
        let runs = self.runs.borrow().clone();
        let mut news = false;
        for run in runs.iter().filter(|run| run.is_done()) {
            if run.promise.borrow().is_some() {
                library::settle(self, vm, run);
                news = true;
            } else if run.number.get() == 0 {
                self.forget(run);
            } else if self.with_job(run, |_| ()).is_none() {
                // The list had no room for it any more.
                self.runs.borrow_mut().retain(|own| !Rc::ptr_eq(own, run));
            }
        }
        news |= self.run_timer(vm)?;
        vm.run_jobs()?;
        for error in vm.unhandled_rejections() {
            self.failed(vm, error)?;
        }
        Ok(news)
    }

    /// Forget what the script waits for, because it is over: only its trap for the end still runs.
    pub fn leave_behind(&self, vm: &mut Vm) {
        for timer in self.timers.take() {
            release(vm, timer);
        }
        for run in &*self.runs.borrow() {
            if let Some(handle) = run.promise.take() {
                vm.release(handle);
            }
            run.let_go();
        }
        vm.forget_jobs();
    }

    /// Let things go on until a promise settles, or until nothing is left that could happen.
    pub fn drive(&self, vm: &mut Vm, until: Option<ObjId>) -> Res<()> {
        let result = self.drive_on(vm, until);
        // One that nobody waits for any more has no use for the terminal.
        self.runs
            .borrow()
            .iter()
            .for_each(|run| self.take_back(run));
        result
    }
    fn drive_on(&self, vm: &mut Vm, until: Option<ObjId>) -> Res<()> {
        loop {
            let news = self.turn(vm)?;
            if until.is_some_and(|promise| vm.promise_result(promise).is_some()) {
                return Ok(());
            }
            if self.is_interrupted() {
                self.broken.set(Some(Broken::Interrupted));
                return Err(Value::Empty);
            }
            if news {
                continue;
            }
            let waited: Vec<_> = {
                let runs = self.runs.borrow();
                let own = runs.iter().filter(|run| run.promise.borrow().is_some());
                own.filter(|run| run.number.get() == 0).cloned().collect()
            };
            let next = self.next_timer();
            // A program in the background still has to get its input.
            let feeds = self.runs.borrow().iter().any(|run| {
                let running = self.state(run) == State::Running;
                let ours = run.number.get() == 0 || !self.interactive.get();
                running && run.has_feed() && ours
            });
            if waited.is_empty() && next.is_none() && !feeds {
                return Ok(());
            }
            self.look_after(&waited)?;
            if self.serve(next, None).is_err() {
                return Ok(());
            }
            self.look_after(&waited)?;
        }
    }
    /// Give the terminal to a program that asks for it, and see whether a key ended one.
    fn look_after(&self, waited: &[Rc<Run>]) -> Res<()> {
        self.flush();
        if !self.control.get() {
            return Ok(());
        }
        for run in waited {
            if let State::Stopped(SIGTTIN | SIGTTOU) = self.state(run) {
                self.bring_forward(run);
            }
            if let Err(broken) = self.check_keys(run) {
                self.broken.set(Some(broken));
                return Err(Value::Empty);
            }
            if self.has_ended(run) {
                // Something else holds its output, and a key has to reach the shell.
                self.take_back(run);
            }
        }
        // Ctrl-C and Ctrl-Z are for the first of them.
        let holds = |run: &&Rc<Run>| self.with_job(run, |job| job.terminal) == Some(true);
        if !waited.iter().any(|run| holds(&run)) {
            if let Some(run) = waited.iter().find(|run| !self.has_ended(run)) {
                self.bring_forward(run);
            }
        }
        Ok(())
    }
    fn has_ended(&self, run: &Run) -> bool {
        matches!(self.state(run), State::Ended(_))
    }
    /// Whether something could happen while the user types.
    pub fn is_busy(&self) -> bool {
        let runs = self.runs.borrow();
        let waits = |run: &Rc<Run>| run.promise.borrow().is_some() || run.has_feed();
        !self.timers.borrow().is_empty() || runs.iter().any(waits)
    }
}

fn release(vm: &mut Vm, timer: Timer) {
    vm.release(timer.call);
    timer.args.into_iter().for_each(|v| vm.release(v));
}
