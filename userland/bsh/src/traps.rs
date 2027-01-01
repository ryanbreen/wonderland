//! Traps: what the user wants done when a signal comes, and at the end of the shell.
use crate::{
    session::Shell,
    text::{from_js, shown, Bytes},
};
use bu_js::{Handle, JsStr, Res, Value, Vm};
use bu_sys::{
    handlers::caught,
    signal::{
        self, sigaction, signame, Sigaction, Signal, SignalSet, SIGBUS, SIGCHLD, SIGFPE, SIGHUP, SIGILL,
        SIGINT, SIGKILL, SIGPIPE, SIGQUIT, SIGSEGV, SIGSTOP, SIGTERM, SIGTSTP, SIGTTIN, SIGTTOU,
        SIGWINCH, SIG_IGN,
    },
};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
};

/// The number that stands for the end of the shell.
pub const EXIT: i32 = 0;
/// The signals that end the shell only after its trap for the end.
const LAST: [i32; 2] = [SIGHUP, SIGTERM];

pub enum Action {
    Ignore,
    /// A line, as somebody would type it.
    Line(Bytes),
    /// A function of JavaScript.
    Call(Handle),
}
struct Trap {
    action: Rc<Action>,
    /// How often the signal had come when somebody last looked.
    seen: u32,
    /// The promise that its function gave, while the trap for CHLD goes on with it.
    promise: Option<Handle>,
}

#[derive(Default)]
pub struct Traps {
    list: RefCell<BTreeMap<i32, Trap>>,
    /// Whether Ctrl-C has a trap, and does not end a script.
    keeps_on: Cell<bool>,
    /// Whether the shell looks for the signals of `LAST`, and how often each had come before.
    looks: Cell<bool>,
    before: Cell<[u32; 2]>,
    /// The signals whose traps run now.
    running: RefCell<Vec<i32>>,
}

/// A signal by its name, in any case, or by its number, or the end of the shell.
pub fn trap_number(name: &str) -> Option<i32> {
    if name.eq_ignore_ascii_case("EXIT") {
        return Some(EXIT);
    }
    crate::library::signal_number(name).filter(|n| *n == EXIT || signame(*n) != "UNKNOWN")
}
pub fn trap_name(number: i32) -> &'static str {
    match number {
        EXIT => "EXIT",
        number => signame(number),
    }
}

/// Whether the arguments of the command `trap` set none.
pub fn only_shows(args: &[Bytes]) -> bool {
    let options = |arg: &&Bytes| arg.len() > 1 && arg.starts_with(b"-") && *arg != b"--";
    let count = args.iter().take_while(options).count();
    // One that is not known is an error.
    count > 0 || args.iter().all(|arg| arg == b"--")
}

impl Shell {
    /// Choose what a signal does when it has no trap, or a new one.
    fn follow(&self, number: i32) {
        let list = self.traps.list.borrow();
        let own = list.get(&number).map(|trap| &*trap.action);
        let interactive = self.interactive.get();
        let has_last = list.contains_key(&EXIT);
        let action = match own {
            // The system would keep no status of a child then. Programs that start ignore it.
            Some(Action::Ignore) if number == SIGCHLD => Sigaction::counted(),
            Some(Action::Ignore) => Sigaction::ignore(),
            Some(_) => Sigaction::counted(),
            None => match number {
                SIGCHLD | SIGINT => Sigaction::counted(),
                SIGPIPE => Sigaction::ignore(),
                SIGQUIT | SIGTERM | SIGTSTP | SIGTTIN | SIGTTOU if interactive => {
                    Sigaction::ignore()
                }
                SIGWINCH if interactive => Sigaction::counted(),
                SIGHUP | SIGTERM if has_last => Sigaction::counted(),
                _ => Sigaction::default_action(),
            },
        };
        // Whether it can have an action is known before.
        let _ = sigaction(number, Some(&action), None);
        match number {
            SIGPIPE => self.ignores_pipe.set(matches!(own, Some(Action::Ignore))),
            SIGINT => self.traps.keeps_on.set(own.is_some()),
            _ => {}
        }
        self.traps.looks.set(has_last);
        if LAST.contains(&number) {
            self.traps.before.set(LAST.map(caught));
        }
    }
    /// The signals of a terminal that end this shell, and a program that it starts just then.
    pub fn endings(&self) -> SignalSet {
        let list = self.traps.list.borrow();
        bu_sys::shell::endings(|signal| !list.contains_key(&signal.number()))
    }
    /// Whether the caller of a script had it ignore a signal. Then a trap for it has no effect,
    /// as in sh, so that `nohup` works for all scripts.
    fn is_ignored_by_caller(&self, number: i32) -> bool {
        if self.interactive.get() || self.traps.list.borrow().contains_key(&number) {
            return false;
        }
        if number == SIGPIPE {
            return self.ignores_pipe.get();
        }
        let mut now = Sigaction::default_action();
        sigaction(number, None, Some(&mut now)).is_ok() && now.handler == SIG_IGN
    }

    /// Set a trap, or take it away.
    pub fn set_trap(&self, vm: &mut Vm, number: i32, action: Option<Action>) -> Result<(), String> {
        let why = match number {
            SIGKILL | SIGSTOP => "nothing can catch it",
            SIGILL | SIGBUS | SIGFPE | SIGSEGV => "it tells of an error in the shell itself",
            SIGTSTP | SIGTTIN | SIGTTOU if self.interactive.get() => {
                "a session needs it for its jobs"
            }
            _ => "",
        };
        if !why.is_empty() {
            return Err(format!("{}: {why}", trap_name(number)));
        }
        if number != EXIT && self.is_ignored_by_caller(number) {
            return Ok(());
        }
        // With a trap for the end these come to the shell, unless they were ignored before.
        let last = LAST.map(|own| (own, self.is_ignored_by_caller(own)));
        let old = {
            let mut list = self.traps.list.borrow_mut();
            match action {
                Some(action) => list.insert(
                    number,
                    Trap {
                        action: Rc::new(action),
                        seen: caught(number),
                        promise: None,
                    },
                ),
                None => list.remove(&number),
            }
        };
        if let Some(old) = old {
            if let Some(Action::Call(handle)) = Rc::into_inner(old.action) {
                vm.release(handle);
            }
            old.promise.into_iter().for_each(|own| vm.release(own));
        }
        if number == EXIT {
            for (own, _) in last.into_iter().filter(|(_, ignored)| !ignored) {
                self.follow(own);
            }
        } else {
            self.follow(number);
        }
        Ok(())
    }
    /// How many signals came to a handler, to compare with a later number.
    pub fn arrivals(&self) -> u32 {
        (1..=64).map(caught).fold(0, u32::wrapping_add)
    }
    /// The signals that a wait of the shell is to see.
    pub fn awaited(&self) -> SignalSet {
        let usual = [SIGINT, SIGTERM, SIGTSTP, SIGCHLD, SIGHUP, SIGWINCH];
        let mut set = SignalSet::default();
        usual
            .into_iter()
            .chain(self.trapped())
            .filter_map(Signal::from_number)
            .for_each(|signal| set.insert(signal));
        set
    }
    pub fn trapped(&self) -> Vec<i32> {
        self.traps.list.borrow().keys().copied().collect()
    }
    pub fn trap(&self, number: i32) -> Option<Rc<Action>> {
        let list = self.traps.list.borrow();
        list.get(&number).map(|trap| trap.action.clone())
    }
    /// Whether programs are to start with the end of a child ignored.
    pub fn ignores_children(&self) -> bool {
        matches!(self.trap(SIGCHLD).as_deref(), Some(Action::Ignore))
    }
    /// Whether Ctrl-C has a trap, after which a script goes on.
    pub fn keeps_on(&self) -> bool {
        self.traps.keeps_on.get() && !self.interactive.get()
    }
    /// Whether a signal can come that the shell has to look for.
    pub fn looks_for_signals(&self) -> bool {
        self.traps.looks.get() || !self.traps.list.borrow().is_empty()
    }
    /// The signal that ends the shell once its trap for the end has run.
    pub fn last_signal(&self) -> Option<i32> {
        if !self.traps.looks.get() {
            return None;
        }
        let list = self.traps.list.borrow();
        let before = LAST.into_iter().zip(self.traps.before.get());
        let mut came = before.filter(|(own, before)| caught(*own) != *before);
        came.find(|(own, _)| !list.contains_key(own))
            .map(|(own, _)| own)
    }
    /// A signal that came and whose trap has not run. One whose trap runs now waits for that.
    pub fn pending_trap(&self) -> Option<i32> {
        let list = self.traps.list.borrow();
        let running = self.traps.running.borrow();
        let mut due = list.iter().filter(|(own, trap)| {
            let does = !matches!(*trap.action, Action::Ignore);
            let runs = running.contains(own) || trap.promise.is_some();
            does && caught(**own) != trap.seen && !runs
        });
        due.next().map(|(own, _)| *own)
    }

    /// See whether the promise that the trap for CHLD gave has settled. The programs that ended
    /// until then are no news.
    pub fn end_trap(&self, vm: &mut Vm) {
        let mut list = self.traps.list.borrow_mut();
        let Some(trap) = list.get_mut(&SIGCHLD) else {
            return;
        };
        let settled = |own: &mut Handle| !vm.is_pending(vm.kept(own));
        if let Some(own) = trap.promise.take_if(settled) {
            vm.release(own);
            trap.seen = caught(SIGCHLD);
        }
    }
    /// Run the traps of the signals that came. An error is one that ends a line or a script.
    pub fn run_traps(&self, vm: &mut Vm) -> Res<()> {
        self.end_trap(vm);
        while let Some(number) = self.pending_trap() {
            let action = {
                let mut list = self.traps.list.borrow_mut();
                let Some(trap) = list.get_mut(&number) else {
                    return Ok(());
                };
                trap.seen = caught(number);
                trap.action.clone()
            };
            // What the script asks about the last command is not the trap.
            let status = self.status.get();
            let name = vm.text(trap_name(number));
            self.traps.running.borrow_mut().push(number);
            let result = self.run_action(vm, &action, name);
            self.traps.running.borrow_mut().retain(|own| *own != number);
            if number == SIGCHLD {
                // The programs that the action itself ran are no news, or it would never end.
                if let Some(trap) = self.traps.list.borrow_mut().get_mut(&number) {
                    trap.seen = caught(number);
                    let promise = result.as_ref().ok().filter(|v| vm.is_pending(**v));
                    trap.promise = promise.map(|v| vm.keep(*v));
                }
            }
            if let Err(error) = result {
                self.failed(vm, error)?;
            }
            self.status.set(status);
        }
        Ok(())
    }
    fn run_action(&self, vm: &mut Vm, action: &Action, value: Value) -> Res {
        match action {
            Action::Ignore => Ok(Value::Undefined),
            Action::Line(line) => {
                let v = self.run_line(vm, "trap", line)?;
                Ok(v.unwrap_or(Value::Undefined))
            }
            Action::Call(handle) => {
                let f = vm.kept(handle);
                vm.call(f, Value::Undefined, &[value])
            }
        }
    }
    /// Run the trap for the end, and give the status with which the shell ends after it.
    pub fn run_last_trap(&self, vm: &mut Vm, status: i32) -> i32 {
        let Some(action) = self.trap(EXIT) else {
            return status;
        };
        // It runs once, and another signal ends the shell as usual.
        self.forget_interrupt();
        let _ = self.set_trap(vm, EXIT, None);
        self.leave_behind(vm);
        self.leaving.set(None);
        self.interrupted.set(false);
        self.status.set(status);
        let result = self.run_action(vm, &action, status.into());
        let result = result.and_then(|_| self.drive(vm, None));
        let failed = result.as_ref().is_err_and(|error| *error != Value::Empty);
        self.conclude(vm, result.map(|()| None));
        match self.leaving.get() {
            Some(own) => own,
            None if failed => 1,
            None => status,
        }
    }
    /// End as a signal ends a program, so that who started the script knows.
    pub fn die_by(&self, number: i32) -> i32 {
        self.flush();
        let _ = sigaction(number, Some(&Sigaction::default_action()), None);
        let _ = signal::kill(std::process::id() as i32, number);
        128 + number
    }

    /// The text of an action, as the command `trap` takes it.
    pub fn action_text(&self, vm: &mut Vm, action: &Action) -> Bytes {
        match action {
            Action::Ignore => Bytes::new(),
            Action::Line(line) => line.clone(),
            Action::Call(handle) => {
                let f = vm.kept(handle);
                match vm.to_str(f) {
                    Ok(text) => from_js(&text),
                    Err(_) => from_js(&JsStr::from("[function]")),
                }
            }
        }
    }
    /// The command `trap`.
    pub fn trap_command(&self, vm: &mut Vm, args: &[Bytes]) -> Result<Bytes, String> {
        let mut args = args;
        let mut shows = false;
        while let [first, rest @ ..] = args {
            match &first[..] {
                b"-p" => shows = true,
                b"-l" => return Ok(format!("{}\n", signal::list().trim_end()).into()),
                b"--" => {
                    args = rest;
                    break;
                }
                [b'-', _, ..] => return Err(format!("there is no option {}", shown(first))),
                _ => break,
            }
            args = rest;
        }
        let number = |name: &Bytes| {
            let text = String::from_utf8_lossy(name).into_owned();
            trap_number(&text).ok_or_else(|| format!("there is no signal {}", shown(name)))
        };
        if shows || args.is_empty() {
            let all = self.trapped();
            let some: Result<Vec<_>, _> = args.iter().map(number).collect();
            let mut out = Bytes::new();
            for own in if args.is_empty() { all } else { some? } {
                if let Some(action) = self.trap(own) {
                    let text = crate::lines::in_quotes(&self.action_text(vm, &action));
                    let name = trap_name(own).as_bytes();
                    out.extend([b"trap -- ", &text[..], b" ", name, b"\n"].concat());
                }
            }
            return Ok(out);
        }
        // Without an action, or with a number in its place, the signals get their usual ones.
        let is_number = |text: &Bytes| !text.is_empty() && text.iter().all(u8::is_ascii_digit);
        let (action, names) = match args {
            [action, names @ ..] if !names.is_empty() && !is_number(action) => {
                (Some(action).filter(|own| *own != b"-"), names)
            }
            _ => (None, args),
        };
        for name in names {
            let action = action.map(|text| match text.is_empty() {
                true => Action::Ignore,
                false => Action::Line(text.clone()),
            });
            self.set_trap(vm, number(name)?, action)?;
        }
        Ok(Bytes::new())
    }
}
