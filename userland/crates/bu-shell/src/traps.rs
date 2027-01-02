//! Signals and traps, POSIX.1-2024 XCU 2.12 and the `trap` built-in.
use crate::{
    ast::Bytes,
    builtins::{failed, letters, usage, write_out},
    input::{Host, Input},
    quote,
    shell::{Flow, Opt, Shell, Unwind},
};
use bu_diag::TROUBLE;
use bu_prompt::terminal::wait_key;
use bu_sys::{
    handlers::caught,
    real_time,
    signal::{
        kill, sigaction, signame, Sigaction, Signal, SignalSet, SA_RESTART, SIGABRT, SIGALRM,
        SIGBUS, SIGCHLD, SIGHUP, SIGINT, SIGIO, SIGKILL, SIGPIPE, SIGQUIT, SIGSEGV, SIGSTOP,
        SIGTERM, SIGTSTP, SIGTTIN, SIGTTOU, SIGUSR1, SIGUSR2, SIGWINCH, SIG_IGN,
    },
};
use std::{
    borrow::Cow,
    collections::BTreeMap,
    io,
    ops::RangeInclusive,
    os::fd::BorrowedFd,
};

/// The condition `EXIT` in the place of a signal number.
pub const EXIT: i32 = 0;
const SIGNALS: RangeInclusive<i32> = 1..=64;
/// The conditions that only bash has.
pub const DEBUG: i32 = 65;
pub const ERR: i32 = 66;
pub const RETURN: i32 = 67;
const PSEUDO: [(i32, &str); 3] = [(DEBUG, "DEBUG"), (ERR, "ERR"), (RETURN, "RETURN")];

/// These end a shell. One with an action for EXIT runs it first.
const FATAL: [i32; 8] = [
    SIGHUP, SIGINT, SIGQUIT, SIGPIPE, SIGALRM, SIGTERM, SIGUSR1, SIGUSR2,
];

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Default,
    Ignore,
    Catch,
    /// Withstand it, but let a job have it that starts just then.
    Notice,
}

#[derive(Clone, Copy, Default)]
struct State {
    /// Whether the shell started with the signal ignored, once that matters.
    ignored: Option<bool>,
    /// What the shell made of it, if that is not what it started with.
    now: Option<Action>,
    /// How often it was caught when the shell last looked.
    seen: u32,
    /// An asynchronous list without job control ignores the keyboard.
    muted: bool,
}

/// The signals that keys send. The terminal then drops what it has read.
const KEYS: [i32; 3] = [SIGINT, SIGQUIT, SIGTSTP];

/// The signals with which the terminal stops a job.
const STOPS: [i32; 3] = [SIGTSTP, SIGTTIN, SIGTTOU];

/// The kind of session, which decides what the untrapped signals do.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Session {
    pub interactive: bool,
    pub control: bool,
    /// Whether it is bash and no subshell, which no SIGQUIT ends.
    pub own: bool,
}

pub struct Traps {
    /// What to run for each condition. Empty text ignores the signal.
    actions: BTreeMap<i32, Bytes>,
    /// What a subshell lists until it sets a trap of its own.
    inherited: Option<BTreeMap<i32, Bytes>>,
    /// Whether the keyboard reaches the commands of an asynchronous list, and
    /// only the shell that runs them ignores it. It is so in bash, unless the
    /// list is one program.
    pub passes: bool,
    states: [State; 65],
    session: Session,
    /// Whether this shell runs a substitution of one with job control. It is in no job, and
    /// neither it nor its programs stop for the keys that stop one.
    pub apart: bool,
    /// Whether the shell waits, and catches Ctrl-C only for that long. One that is `apart` passes
    /// it on to its children, which can have stopped, and a script of dash ends after its command.
    relays: bool,
    /// Whether that is a script of bash, which ends only if its command did.
    pub spares: bool,
    /// Whether this is a subshell of a shell of dash with an action for Ctrl-C, which does not
    /// wait for its command then.
    abrupt: bool,
    /// A script cannot trap what it started with ignored.
    pub locked: bool,
    /// Whether the end of a child interrupts a wait.
    children: bool,
    /// Whether a new size of the screen does.
    window: bool,
    /// While the editor reads a line, how often each signal of a key had been
    /// caught when it last looked.
    keys: Option<[u32; 3]>,
    /// How often SIGCHLD had been caught when the shell last looked at its jobs.
    ends: u32,
    /// How many signals had come when the shell last began an action.
    begun: u32,
    /// How often SIGTSTP had been caught when nobody waited for a job to have it.
    stops: u32,
    /// Whether another program is about to take the place of the shell, whose signals are then
    /// that program's.
    leaving: bool,
    /// The signals with a handler, in two forms.
    numbers: Vec<i32>,
    set: SignalSet,
    /// Whether the action for EXIT has started.
    pub exiting: bool,
    /// Whether a signal that ends the shell waits, as with an action for EXIT.
    held: bool,
    /// Whether a signal that ends the shell does so at once, as in dash, where the action for
    /// EXIT does not run then.
    plain: bool,
    /// Whether there is an action for a condition that only bash has.
    pub pseudo: bool,
    /// The ones of those whose action runs.
    busy: Vec<i32>,
    /// The interrupt key does nothing for now, whatever its action.
    deaf: bool,
}

/// The name of a condition without its prefix. A real-time signal is named
/// from the nearer end of their range, and a signal without a name is its number.
pub fn name(number: i32) -> Cow<'static, str> {
    if number == EXIT {
        return "EXIT".into();
    }
    if let Some((_, name)) = PSEUDO.iter().find(|(own, _)| *own == number) {
        return (*name).into();
    }
    if let Some(name) = real_time::name(number) {
        return name.into();
    }
    let name = signame(number);
    if name.ends_with("UNKNOWN") {
        return number.to_string().into();
    }
    name.strip_prefix("SIG").unwrap_or(name).into()
}

/// The numbers and names of the signals in five columns.
pub fn signal_table() -> String {
    let mut text = String::new();
    let last = named().last();
    for (i, number) in named().enumerate() {
        let end = if i % 5 == 4 || Some(number) == last {
            '\n'
        } else {
            '\t'
        };
        text += &format!("{number:2}) SIG{}{end}", name(number));
    }
    text
}

/// The signals that have names here, in order.
pub fn named() -> impl Iterator<Item = i32> {
    let range = real_time::range();
    SIGNALS.filter(move |&n| {
        range.contains(&n) || Signal::from_number(n).is_some() && !signame(n).ends_with("UNKNOWN")
    })
}

/// The conditions that `trap` can have, as `kill -l` spells the signals.
pub fn conditions() -> Vec<Bytes> {
    let signals = named().map(|number| format!("SIG{}", name(number)).into_bytes());
    let others = PSEUDO.iter().map(|(_, name)| name.as_bytes().to_vec());
    std::iter::once(b"EXIT".to_vec())
        .chain(signals)
        .chain(others)
        .collect()
}

/// Whether the C library keeps the signal for itself. The kernel refuses an
/// action for SIGKILL and SIGSTOP too, but to set one here is not an error.
fn reserved(number: i32) -> bool {
    let mut action = Sigaction::default_action();
    !matches!(number, EXIT | SIGKILL | SIGSTOP | DEBUG..=RETURN)
        && sigaction(number, None, Some(&mut action)).is_err()
}

/// A condition from its number or name. The prefix and the case do not
/// matter, which POSIX allows.
pub fn parse(word: &[u8]) -> Option<i32> {
    if !word.is_empty() && word.iter().all(u8::is_ascii_digit) {
        let number = std::str::from_utf8(word).ok()?.parse().ok()?;
        let known = number == EXIT || Signal::from_number(number).is_some();
        return known.then_some(number);
    }
    let upper = word.to_ascii_uppercase();
    match upper.strip_prefix(b"SIG").unwrap_or(&upper) {
        b"EXIT" if upper == b"EXIT" => Some(EXIT),
        b"CLD" => Some(SIGCHLD),
        b"IOT" => Some(SIGABRT),
        b"IO" | b"POLL" => Some(SIGIO),
        short => std::str::from_utf8(short)
            .ok()
            .and_then(real_time::number)
            .or_else(|| named().find(|&n| name(n).as_bytes() == short)),
    }
}

/// Let the signals for a fault end the process, as they do without a handler.
pub fn restore_faults() {
    for number in [SIGSEGV, SIGBUS] {
        // A failure leaves the handler, which only changes how the shell dies.
        let _ = sigaction(number, Some(&Sigaction::default_action()), None);
    }
}

impl Default for Traps {
    fn default() -> Self {
        Self {
            actions: BTreeMap::new(),
            inherited: None,
            passes: false,
            states: [State::default(); 65],
            session: Session::default(),
            apart: false,
            relays: false,
            spares: false,
            abrupt: false,
            locked: true,
            children: false,
            window: false,
            keys: None,
            ends: 0,
            begun: 0,
            stops: 0,
            leaving: false,
            numbers: Vec::new(),
            set: SignalSet::default(),
            exiting: false,
            held: false,
            plain: false,
            pseudo: false,
            busy: Vec::new(),
            deaf: false,
        }
    }
}

impl Traps {
    pub fn new(plain: bool) -> Self {
        Self {
            plain,
            ..Self::default()
        }
    }

    /// Let the keyboard reach this process, which is or starts a command of an
    /// asynchronous list.
    pub fn unmute(&mut self) {
        for number in [SIGINT, SIGQUIT] {
            if std::mem::take(&mut self.states[number as usize].muted) {
                self.apply(number);
            }
        }
    }

    /// Ignore the interrupt key for a while, or no longer, whatever it does else. One that came
    /// before waits.
    pub fn ignore_interrupt(&mut self, on: bool) {
        let seen = self.states[SIGINT as usize].seen;
        self.deaf = on;
        self.apply(SIGINT);
        if !on {
            self.states[SIGINT as usize].seen = seen;
        }
    }

    /// Whether this process must live until its commands end, to run an
    /// action.
    pub fn any(&self) -> bool {
        self.actions.values().any(|action| !action.is_empty())
    }

    /// Whether a signal has an action of the script.
    pub fn has(&self, number: i32) -> bool {
        self.actions
            .get(&number)
            .is_some_and(|action| !action.is_empty())
    }

    /// The signals that have a handler.
    pub fn handled(&self) -> SignalSet {
        self.set
    }
    pub fn handles_any(&self) -> bool {
        !self.numbers.is_empty()
    }

    /// The signals of a terminal that end this shell or its command. One that comes while a
    /// process starts is for that process too. With an action, or if the shell ignores it, it can
    /// be for the shell alone.
    pub fn endings(&self) -> SignalSet {
        bu_sys::shell::endings(|signal| {
            let number = signal.number();
            let now = self.states[number as usize].now;
            !self.actions.contains_key(&number) && now != Some(Action::Ignore)
        })
    }

    /// The signals that only the shell itself ignores, for a program that it starts. One
    /// that is `apart` from the jobs does not stop either. This gives nothing if the system
    /// has no such start, or if the program must find another signal in another way than
    /// execve(2) leaves it.
    pub fn defaults(&mut self, apart: bool) -> Option<SignalSet> {
        if !bu_sys::shell::STARTS {
            return None;
        }
        let mut set = SignalSet::default();
        for number in SIGNALS {
            let state = self.states[number as usize];
            let ignored = |own: &Bytes| own.is_empty();
            match state.now {
                None | Some(Action::Default) => {}
                Some(_) if state.muted || self.starts_ignored(number) => return None,
                Some(_) if number == SIGCHLD && self.actions.contains_key(&number) => return None,
                Some(Action::Ignore) if self.actions.get(&number).is_some_and(ignored) => {}
                Some(Action::Ignore) if (apart || self.apart) && STOPS.contains(&number) => {}
                Some(Action::Ignore) => set.insert(Signal::from_number(number)?),
                Some(Action::Catch | Action::Notice) => {}
            }
        }
        Some(set)
    }

    fn starts_ignored(&mut self, number: i32) -> bool {
        let state = &mut self.states[number as usize];
        *state.ignored.get_or_insert_with(|| {
            let mut action = Sigaction::default_action();
            sigaction(number, None, Some(&mut action)).is_ok() && action.handler == SIG_IGN
        })
    }

    fn wanted(&mut self, number: i32) -> Action {
        if self.deaf && number == SIGINT {
            return Action::Ignore;
        }
        match self.actions.get(&number) {
            Some(action) if !action.is_empty() => return Action::Catch,
            // A shell that ignored this one could not wait for its children.
            Some(_) if number != SIGCHLD || self.leaving => return Action::Ignore,
            _ => {}
        }
        let Session {
            interactive,
            control,
            own,
        } = self.session;
        let watched = interactive && self.keys.is_some();
        match number {
            SIGQUIT if watched => Action::Catch,
            SIGTSTP if watched && control => Action::Catch,
            SIGINT | SIGHUP if interactive => Action::Catch,
            SIGQUIT | SIGTERM if interactive => Action::Ignore,
            SIGQUIT if own => Action::Ignore,
            // The system drops an ignored signal at once, also one that is blocked, on macOS
            // and FreeBSD. A process that has just begun would lose it.
            SIGTSTP if interactive && control => Action::Notice,
            SIGTTIN | SIGTTOU if interactive && control => Action::Ignore,
            SIGTSTP | SIGTTIN | SIGTTOU if self.apart => Action::Ignore,
            SIGCHLD if self.children => Action::Catch,
            SIGWINCH if self.window => Action::Catch,
            _ if self.states[number as usize].muted || self.starts_ignored(number) => {
                Action::Ignore
            }
            _ if FATAL.contains(&number) && !self.leaving && (self.held || self.exit_acts()) => {
                Action::Catch
            }
            SIGINT if self.relays => Action::Catch,
            _ => Action::Default,
        }
    }

    /// Whether a signal that ends the shell has it run the action for EXIT first.
    fn exit_acts(&self) -> bool {
        !self.plain && self.actions.contains_key(&EXIT)
    }

    /// Give a signal the action it should have now.
    fn apply(&mut self, number: i32) {
        let first = if self.starts_ignored(number) {
            Action::Ignore
        } else {
            Action::Default
        };
        let wanted = self.wanted(number);
        let state = &mut self.states[number as usize];
        if state.now.unwrap_or(first) == wanted {
            return;
        }
        let action = match wanted {
            Action::Default => Sigaction::default_action(),
            Action::Ignore => Sigaction::ignore(),
            Action::Catch => Sigaction::counted(),
            // The system goes on with a call that this one interrupts.
            Action::Notice => Sigaction {
                flags: SA_RESTART,
                ..Sigaction::counted()
            },
        };
        if state.now != Some(Action::Catch) {
            state.seen = caught(number);
        }
        // The system refuses to change KILL and STOP, which keep their
        // default.
        if sigaction(number, Some(&action), None).is_err() {
            return;
        }
        state.now = Some(wanted);
        self.numbers = SIGNALS
            .filter(|&n| self.states[n as usize].now == Some(Action::Catch))
            .collect();
        self.set = SignalSet::default();
        for signal in self.numbers.iter().filter_map(|&n| Signal::from_number(n)) {
            self.set.insert(signal);
        }
    }

    fn apply_to(&mut self, numbers: impl IntoIterator<Item = i32>) {
        for number in numbers {
            self.apply(number);
        }
    }

    /// Change what the untrapped signals do, and return what they did.
    pub fn enter(&mut self, session: Session) -> Session {
        let old = std::mem::replace(&mut self.session, session);
        if old != session {
            self.apply_to([SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP, SIGTTIN, SIGTTOU]);
        }
        old
    }

    /// Let the signals that end the shell wait for `let_go`.
    pub fn hold(&mut self) {
        self.held = true;
        self.apply_to(FATAL);
    }

    /// The opposite of `hold`. Returns a signal that came and ends the shell.
    pub fn let_go(&mut self) -> Option<i32> {
        let came: Vec<_> = self.pending().collect();
        self.held = false;
        self.apply_to(FATAL);
        let ends = |&number: &i32| self.states[number as usize].now == Some(Action::Default);
        came.into_iter().find(ends)
    }

    /// Whether this is a script of dash. Ctrl-C ends it at once, except while it waits for a
    /// command, which can go on after the key.
    pub fn outlasts(&self) -> bool {
        self.plain && !self.apart && !self.abrupt && !self.session.interactive
    }

    /// Catch Ctrl-C while the shell waits for a child, or no longer. True means that it came and
    /// ends the shell, as it would have done without this. The answer is from after the change, so
    /// that none is forgotten.
    pub fn relay(&mut self, on: bool) -> bool {
        self.relays = on;
        self.apply(SIGINT);
        !on && self.is_cut_short()
    }

    /// Whether an interrupt ends the shell, if it is a script.
    pub fn yields(&mut self) -> bool {
        !self.states[SIGINT as usize].muted
            && !self.actions.contains_key(&SIGINT)
            && !self.starts_ignored(SIGINT)
    }

    /// Catch Ctrl-C while a script of bash waits for a command, until `judge`.
    pub fn spare(&mut self) {
        self.spares = true;
        self.relays = true;
        self.apply(SIGINT);
    }

    /// Whether Ctrl-C came since `spare`. What it does is for the caller to say, and for nobody
    /// after it.
    pub fn judge(&mut self) -> bool {
        self.spares = false;
        self.relays = false;
        self.apply(SIGINT);
        !self.actions.contains_key(&SIGINT) && self.use_up(SIGINT)
    }

    /// Nothing else acts on this signal, if it came. The result is whether it did.
    fn use_up(&mut self, number: i32) -> bool {
        let now = caught(number);
        std::mem::replace(&mut self.states[number as usize].seen, now) != now
    }

    /// Whether Ctrl-C came to a shell that is `apart` in the meantime, and ends it at once.
    pub fn relayed(&self) -> bool {
        self.apart && self.relays && !self.spares && !self.plain && self.is_cut_short()
    }

    /// Whether Ctrl-C came that nothing has acted on, and only `relay` caught it.
    fn is_cut_short(&self) -> bool {
        !self.actions.contains_key(&SIGINT) && !self.exit_acts() && self.has_come(SIGINT)
    }

    /// Whether this one was caught, and nothing has acted on it.
    fn has_come(&self, number: i32) -> bool {
        caught(number) != self.states[number as usize].seen
    }

    /// Whether a script has to end now, because Ctrl-C came and has no action. No command may
    /// start then, which could have a part of its text only.
    #[inline]
    pub fn cuts_script(&self) -> bool {
        self.handles_any()
            && !self.session.interactive
            && !self.actions.contains_key(&SIGINT)
            && self.pending().any(|number| number == SIGINT)
    }

    /// Let the end of a child interrupt a wait from now on.
    pub fn watch_children(&mut self) {
        if !self.children {
            self.children = true;
            self.apply(SIGCHLD);
        }
    }

    /// The shell looks at its jobs now.
    pub fn see_children(&mut self) {
        self.ends = caught(SIGCHLD);
    }

    /// Whether the action for SIGCHLD has yet to run.
    pub fn child_waits(&self) -> bool {
        self.pending().any(|number| number == SIGCHLD)
    }

    /// Forget the SIGCHLD of a child that is none of the user's, up to a number of `caught`.
    pub fn drop_child(&mut self, seen: u32) {
        self.states[SIGCHLD as usize].seen = seen;
    }

    /// Whether a child ended, stopped, or went on since then.
    pub fn child_changed(&self) -> bool {
        self.children && caught(SIGCHLD) != self.ends
    }

    /// How many signals came to a handler, to compare with a later number. It only grows, also
    /// when one of them has no handler any more.
    pub fn arrivals(&self) -> u32 {
        SIGNALS.map(caught).fold(0, u32::wrapping_add)
    }

    /// Wait for a key. A signal ends the wait, also one that came since `seen` of `arrivals`
    /// and that nobody would look at before the next key. Other errors are for the read.
    /// Ctrl-Z that came before the key is for no job.
    pub fn wait_input(&mut self, seen: u32) -> io::Result<()> {
        match wait_key(self.set, || self.arrivals() != seen) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => Err(error),
            _ => {
                self.take_stop();
                Ok(())
            }
        }
    }

    /// Wait for what a process writes. False means that a signal came that ends the shell.
    pub fn wait_output(&self, output: BorrowedFd<'_>) -> io::Result<bool> {
        let old = self.set.block()?;
        let result = loop {
            if self.ending().is_some() {
                break Ok(false);
            }
            match old.wait_input(output) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                result => break result.map(|()| true),
            }
        };
        old.restore()?;
        result
    }

    /// Let a new size of the screen interrupt a wait for a key from now on.
    pub fn watch_window(&mut self) {
        if !self.window {
            self.window = true;
            self.apply(SIGWINCH);
        }
    }

    /// Notice the signals of keys, which a session ignores otherwise, until
    /// this is called without `on`.
    pub fn watch_keys(&mut self, on: bool) {
        if on == self.watches_keys() {
            return;
        }
        if let Some([.., stops]) = self.keys {
            // One that came after the key that ended the line is for the job.
            self.stops = stops;
        }
        self.keys = on.then(|| KEYS.map(caught));
        self.apply_to([SIGQUIT, SIGTSTP]);
    }

    pub fn watches_keys(&self) -> bool {
        self.keys.is_some()
    }

    /// Whether a key has sent a signal that nobody has asked about.
    pub fn key_signals(&self) -> bool {
        self.keys.is_some_and(|old| old != KEYS.map(caught))
    }

    /// The same, and the next call does not count it again.
    pub fn key_signaled(&mut self) -> bool {
        let now = KEYS.map(caught);
        let old = self.keys.as_mut();
        old.is_some_and(|old| std::mem::replace(old, now) != now)
    }

    /// Whether Ctrl-Z came for a job that did not have the terminal yet. The shell forgets it.
    pub fn take_stop(&mut self) -> bool {
        let old = std::mem::replace(&mut self.stops, caught(SIGTSTP));
        old != self.stops && self.states[SIGTSTP as usize].now == Some(Action::Notice)
    }

    /// Whether the shell caught a signal only to notice it.
    fn is_noticed(&self, number: i32) -> bool {
        self.keys.is_some()
            && self.session.interactive
            && matches!(number, SIGQUIT | SIGTSTP)
            && !self.actions.contains_key(&number)
    }

    /// Pass an ignored SIGCHLD on to the program that takes the shell's
    /// place, and the signals that end it, or take them back after that failed.
    /// The result is one that came before and ends the shell.
    pub fn leave(&mut self, leaving: bool) -> Option<i32> {
        self.leaving = leaving;
        let mut ends = self.numbers.clone();
        ends.retain(|number| FATAL.contains(number) && !self.actions.contains_key(number));
        if self.actions.contains_key(&SIGCHLD) {
            self.apply(SIGCHLD);
        }
        if self.actions.contains_key(&EXIT) {
            self.apply_to(FATAL);
        }
        ends.into_iter()
            .find(|&number| leaving && self.has_come(number))
    }

    /// Become a subshell's traps. With `muted`, the keyboard does not reach
    /// it. The conditions of `kept` keep their actions.
    pub fn enter_child(&mut self, muted: bool, bash: bool, kept: &[i32]) {
        if self.passes {
            self.unmute();
        }
        self.passes = muted && bash;
        self.abrupt |= self.plain && self.has(SIGINT);
        let own = std::mem::take(&mut self.actions);
        let ignored = own
            .iter()
            .filter(|(number, action)| action.is_empty() || kept.contains(number));
        self.actions = ignored.map(|(&n, action)| (n, action.clone())).collect();
        self.find_pseudo();
        self.inherit(own, bash);
        self.session = Session::default();
        if self.apart {
            self.apply_to(STOPS);
        }
        self.children = false;
        self.window = false;
        (self.relays, self.spares) = (false, false);
        self.held = false;
        self.keys = None;
        self.exiting = false;
        self.busy.retain(|&number| number != SIGCHLD);
        if muted {
            for number in [SIGINT, SIGQUIT] {
                self.states[number as usize].muted = true;
                self.apply(number);
            }
        }
        self.apply_to(
            SIGNALS
                .filter(|&n| self.states[n as usize].now.is_some())
                .collect::<Vec<_>>(),
        );
    }

    /// Begin with nothing pending, as a process does that has just started: what came before was
    /// for its parent.
    pub fn forget_all(&mut self) {
        for number in SIGNALS {
            self.states[number as usize].seen = caught(number);
        }
        self.begun = self.arrivals();
        (self.ends, self.stops) = (caught(SIGCHLD), caught(SIGTSTP));
    }

    /// Begin a subshell that this process runs in its own place. It has no
    /// actions to reset then, only signals that it ignores. Those that only
    /// the shell itself withstands end it.
    pub fn nest(&mut self, bash: bool) {
        self.inherit(self.actions.clone(), bash);
        self.enter(Session::default());
    }

    /// Keep the actions of the parent for `trap` to list. In bash they are
    /// those of the last shell that set one.
    fn inherit(&mut self, own: BTreeMap<i32, Bytes>, bash: bool) {
        if !bash || self.inherited.is_none() {
            self.inherited = Some(own);
        }
    }

    /// Take away the actions for DEBUG, ERR, and RETURN.
    pub fn forget_pseudo(&mut self) {
        self.actions.retain(|&number, _| number < DEBUG);
        self.pseudo = false;
    }

    fn find_pseudo(&mut self) {
        self.pseudo = self.actions.range(DEBUG..).next().is_some();
    }

    /// Set the action of a condition, or go back to the default without one.
    pub fn set(&mut self, number: i32, action: Option<&[u8]>) {
        self.inherited = None;
        if number >= DEBUG {
            match action {
                Some(action) => self.actions.insert(number, action.to_vec()),
                None => self.actions.remove(&number),
            };
            return self.find_pseudo();
        }
        if number != EXIT && self.locked && self.starts_ignored(number) {
            return;
        }
        match action {
            Some(action) => self.actions.insert(number, action.to_vec()),
            None => self.actions.remove(&number),
        };
        if number == EXIT {
            self.apply_to(FATAL);
        } else {
            self.states[number as usize].muted = false;
            self.apply(number);
        }
    }

    /// Whether a signal now does something else than at the start.
    pub fn changed(&self, number: i32) -> bool {
        self.states[number as usize].now.is_some()
    }

    /// Apply an action again, after a command of ours chose one for itself.
    pub fn reset(&mut self, number: i32) {
        if self.states[number as usize].now.take().is_some() {
            self.apply(number);
        }
    }

    fn pending(&self) -> impl Iterator<Item = i32> + '_ {
        self.numbers.iter().copied().filter(|&number| {
            caught(number) != self.states[number as usize].seen && !self.is_noticed(number)
        })
    }

    /// Whether no signal waits.
    #[inline]
    pub fn has_none(&self) -> bool {
        let new = |&number: &i32| caught(number) != self.states[number as usize].seen;
        !self.numbers.iter().any(new)
    }

    /// The next signal that was caught and not yet acted on.
    fn take(&mut self) -> Option<i32> {
        let number = self.pending().next()?;
        self.states[number as usize].seen = caught(number);
        Some(number)
    }

    /// Forget an interrupt that was for the command that just ended.
    pub fn forget_interrupt(&mut self) {
        if !self.actions.contains_key(&SIGINT) {
            self.pass_interrupt();
        }
    }

    /// The same, when that command has yet to get it.
    pub fn pass_interrupt(&mut self) {
        self.states[SIGINT as usize].seen = caught(SIGINT);
    }

    /// Whether a SIGHUP came that nothing has acted on.
    pub fn is_hung_up(&self) -> bool {
        self.pending().any(|number| number == SIGHUP)
    }

    /// Forget a SIGHUP that has an action, if EXIT has none. bash and dash end at a prompt
    /// without that action when their terminal goes away.
    pub fn drop_hangup(&mut self) {
        if self.actions.contains_key(&SIGHUP) && !self.actions.contains_key(&EXIT) {
            self.states[SIGHUP as usize].seen = caught(SIGHUP);
        }
    }

    /// Leave out the action for EXIT, as bash does after an `exec` that failed.
    pub fn drop_exit(&mut self) {
        self.exiting = true;
    }

    /// Whether the action for EXIT has started.
    pub fn exits(&self) -> bool {
        self.exiting
    }

    /// Whether a new size of the window has an action, which waits.
    pub fn follows_window(&self) -> bool {
        let action = self.actions.get(&SIGWINCH);
        action.is_some_and(|action| !action.is_empty())
            && self.pending().any(|number| number == SIGWINCH)
    }

    pub fn traps_interrupt(&self) -> bool {
        self.actions.contains_key(&SIGINT)
    }

    /// Whether the action for this condition of bash runs.
    pub fn runs(&self, number: i32) -> bool {
        self.busy.contains(&number)
    }

    /// A signal that ends the shell while a command runs. The keyboard's
    /// signals reach the command too, so they wait for it.
    pub fn ending(&self) -> Option<i32> {
        self.pending().find(|number| {
            !self.actions.contains_key(number)
                && ![SIGCHLD, SIGINT, SIGQUIT, SIGWINCH].contains(number)
        })
    }

    /// The same, and an interrupt too, which is not for a command that has a job of its own.
    pub fn ending_alone(&self) -> Option<i32> {
        let interrupt = || self.cuts_script().then_some(SIGINT);
        self.ending().or_else(interrupt)
    }

    /// A signal that interrupts `read` and the reading of commands.
    pub fn interrupting(&self) -> Option<i32> {
        self.pending()
            .find(|number| ![SIGCHLD, SIGWINCH].contains(number))
    }

    /// A signal that ends a built-in of `enable -f`. One with an action does not: the action
    /// waits until the built-in is complete.
    pub fn ending_work(&self) -> Option<i32> {
        self.pending()
            .find(|&number| ![SIGCHLD, SIGWINCH].contains(&number) && !self.has(number))
    }

    /// Whether nothing came since the last action began. Those that waited with it then run after
    /// it, and not inside it.
    pub fn is_calm(&self) -> bool {
        self.arrivals() == self.begun
    }

    /// The signals with an action that has yet to run.
    pub fn waiting(&self) -> impl Iterator<Item = i32> + '_ {
        self.pending().filter(|&number| self.has(number))
    }

    /// A signal that the reading of a command does not leave for later: that
    /// of a key, or one without an action.
    pub fn interrupting_line(&self) -> Option<i32> {
        self.pending().find(|number| {
            KEYS.contains(number)
                || ![SIGCHLD, SIGWINCH].contains(number) && !self.actions.contains_key(number)
        })
    }

    /// A signal that interrupts `wait`. The end of a child and a new size of the screen do so
    /// only with an action of their own.
    pub fn ending_wait(&self) -> Option<i32> {
        self.pending()
            .find(|&number| ![SIGCHLD, SIGWINCH].contains(&number) || self.has(number))
    }

    /// The same in bash, where only the POSIX mode has the end of a child do so.
    pub fn ending_bash_wait(&self) -> Option<i32> {
        self.pending()
            .find(|&number| number != SIGCHLD && (number != SIGWINCH || self.has(number)))
    }

    /// The actions of this shell itself, in the order of their numbers.
    pub fn own_actions(&self) -> impl Iterator<Item = (&i32, &Bytes)> {
        self.actions.iter()
    }

    /// The conditions to list, with their actions.
    fn listed(&mut self) -> BTreeMap<i32, Bytes> {
        let mut list = self.inherited.as_ref().unwrap_or(&self.actions).clone();
        for number in named().collect::<Vec<_>>() {
            if self.locked && self.starts_ignored(number) {
                list.entry(number).or_default();
            }
        }
        // Bash tells of the one signal, and not of SIGQUIT.
        if self.passes && self.states[SIGINT as usize].muted {
            list.insert(SIGINT, Vec::new());
        }
        list
    }
}

impl Shell {
    /// Act on the signals that were caught. `$?` stays as it is.
    pub fn run_traps(&mut self) -> Flow {
        // One that does not fit on the stack waits for an outer command.
        while !self.deep() {
            // The signal can come before the child can be waited for.
            let ended = self.bash
                && self.jobs.ends > 0
                && !self.traps.busy.contains(&SIGCHLD)
                && self.traps.actions.contains_key(&SIGCHLD);
            let Some(number) = self.traps.take().or(ended.then_some(SIGCHLD)) else {
                break;
            };
            let action = self.traps.actions.get(&number);
            if let Some(action) = action.filter(|action| !action.is_empty()).cloned() {
                if self.bash && number == SIGCHLD {
                    self.run_child_trap()?;
                    continue;
                }
                let statuses = self.statuses.clone();
                self.traps.begun = self.traps.arrivals();
                self.run_action(action, "trap", 1)?;
                self.statuses = statuses;
                continue;
            }
            match number {
                SIGCHLD => self.jobs.ends = 0,
                SIGWINCH => {}
                SIGINT if self.interactive => {
                    self.error_text(b"\n");
                    self.status = 128 + SIGINT;
                    self.statuses = vec![self.status];
                    self.interrupted = true;
                    return Err(Unwind::Interrupt);
                }
                number => self.die(number),
            }
        }
        Ok(())
    }

    /// End the script if the interrupt key came, before anything else starts.
    #[inline]
    pub fn heed_interrupt(&mut self) -> Flow {
        // One that waited with the signal of the action that runs comes after that action.
        if !self.traps.cuts_script() || self.trapped.is_some() && self.traps.is_calm() {
            return Ok(());
        }
        self.run_traps()
    }

    /// Whether a built-in that a signal interrupted reads on. In bash it does
    /// after the action for the signal, except in its posix mode.
    pub fn reads_on(&mut self) -> Flow<bool> {
        let number = self.traps.interrupting();
        let action = number.and_then(|number| self.traps.actions.get(&number));
        let acts = action.is_some_and(|action| !action.is_empty());
        let goes_on = acts && self.bash && !self.option(Opt::Posix);
        if goes_on {
            self.run_traps()?;
        }
        Ok(goes_on)
    }

    /// Run the action for SIGCHLD of bash, once for each child that ended, also
    /// while it runs. The children that it starts and that end before it does
    /// have none.
    fn run_child_trap(&mut self) -> Flow {
        if self.traps.busy.contains(&SIGCHLD) {
            return Ok(());
        }
        self.poll_jobs();
        self.traps.busy.push(SIGCHLD);
        let mut result = Ok(());
        self.jobs.count_only_running();
        while self.jobs.ends > 0 && result.is_ok() {
            // The action can change or remove itself.
            let action = self.traps.actions.get(&SIGCHLD);
            let Some(action) = action.filter(|action| !action.is_empty()).cloned() else {
                break;
            };
            self.jobs.ends -= 1;
            let statuses = self.statuses.clone();
            result = self.run_action(action, "trap", 1);
            self.statuses = statuses;
            self.poll_jobs();
        }
        self.jobs.only = None;
        self.traps.busy.pop();
        result
    }

    /// The conditions whose actions a function or a subshell has too.
    pub fn kept_traps(&self, trace: bool) -> Vec<i32> {
        let mut kept = Vec::new();
        kept.extend(self.option(Opt::ErrTrace).then_some(ERR));
        if trace || self.option(Opt::FuncTrace) {
            kept.extend([DEBUG, RETURN]);
        }
        kept
    }

    /// Take away the actions that a function does not have.
    pub fn set_aside_pseudo(&mut self, trace: bool) -> Vec<(i32, Bytes)> {
        let kept = self.kept_traps(trace);
        let mut aside = Vec::new();
        for (number, _) in PSEUDO.iter().filter(|(number, _)| !kept.contains(number)) {
            if let Some(action) = self.traps.actions.remove(number) {
                aside.push((*number, action));
            }
        }
        self.traps.find_pseudo();
        aside
    }

    /// Take away the action for DEBUG, which the file of `source` does not have.
    pub fn set_aside_debug(&mut self) -> Vec<(i32, Bytes)> {
        if self.option(Opt::FuncTrace) {
            return Vec::new();
        }
        let action = self.traps.actions.remove(&DEBUG);
        self.traps.find_pseudo();
        action.into_iter().map(|action| (DEBUG, action)).collect()
    }

    /// Put them back, except where the function or the file set others.
    pub fn bring_back_pseudo(&mut self, aside: Vec<(i32, Bytes)>) {
        for (number, action) in aside {
            self.traps.actions.entry(number).or_insert(action);
        }
        self.traps.find_pseudo();
    }

    /// Run the action for DEBUG, ERR, or RETURN. It does not cause itself.
    pub fn run_pseudo(&mut self, number: i32) -> Flow {
        if self.traps.busy.contains(&number) || self.deep() {
            return Ok(());
        }
        let action = self.traps.actions.get(&number);
        let Some(action) = action.filter(|action| !action.is_empty()).cloned() else {
            return Ok(());
        };
        self.traps.busy.push(number);
        // The lines of the action go on from that of the command.
        let before = std::mem::take(&mut self.lines_before);
        let failed = self.failed_line;
        if number == ERR {
            self.failed_line = Some(self.line);
        }
        let statuses = self.statuses.clone();
        let last_word = self.last_word.clone();
        let label = match number {
            ERR => "error trap",
            DEBUG => "debug trap",
            _ => "return trap",
        };
        let result = self.run_action(action, label, self.line);
        self.last_word = last_word;
        self.statuses = statuses;
        self.lines_before = before;
        self.failed_line = failed;
        self.traps.busy.pop();
        result
    }

    /// Run the action for RETURN at the end of a function or a file, where
    /// `$?` is still the status from before `return`.
    pub fn run_return(&mut self, result: Flow) -> Flow {
        if !self.traps.pseudo || !matches!(result, Ok(()) | Err(Unwind::Return)) {
            return result;
        }
        let status = self.status;
        if result.is_err() {
            self.status = self.before_return;
        }
        self.run_pseudo(RETURN)?;
        self.status = status;
        result
    }

    /// Run an action, whose first line has a number.
    fn run_action(&mut self, action: Bytes, label: &'static str, first_line: usize) -> Flow {
        let (status, line) = (self.status, self.line);
        // In dash, `exit` in an action inside another one has the status of the outer one.
        let first = self.trapped.filter(|_| self.dash);
        let known = first.map_or(status, |(status, _)| status);
        let outer = self.trapped.replace((known, self.returns));
        // `set -e` also ends an action that interrupted a condition.
        let guarded = std::mem::take(&mut self.guarded);
        let place = self.own.place.take();
        let result = self.run_inside(&mut Input::text(action, first_line), label);
        let result = result.and_then(|()| self.check_end());
        self.own.place = place;
        self.guarded = guarded;
        self.trapped = outer;
        self.line = line;
        self.trap_answer = self.status;
        match result {
            Err(Unwind::Discard) if self.subshells > 0 => result,
            Err(Unwind::Restart) if std::mem::take(&mut self.jobs.by_key) => result,
            // In dash each error that ends a script does so from here too.
            Err(Unwind::Abort) if self.dash => result,
            Err(Unwind::Return) if self.is_failure() => Err(Unwind::Exit),
            // An error of the action's syntax is written, and no more.
            Ok(()) | Err(Unwind::Abort | Unwind::Discard | Unwind::Restart) => {
                self.status = status;
                Ok(())
            }
            result => result,
        }
    }

    /// Run the action for EXIT once, before the process ends.
    pub fn run_exit_trap(&mut self) {
        self.loops = 0;
        self.returns = 0;
        self.jobs.forget_waited();
        self.run_last_actions();
        self.run_exit_action();
        self.run_last_actions();
    }

    /// Run the actions of the signals that came with the last command, or in the action for
    /// EXIT. The other shells have none left, because they look after each command.
    fn run_last_actions(&mut self) {
        if self.dash && !self.traps.is_calm() {
            // One can end with `exit`, which leaves the others out.
            let _ = self.run_traps();
        }
    }

    /// Whether `return` ends an action of dash as a failure after `set -e`, which then ends the
    /// shell, also from inside a condition.
    fn is_failure(&self) -> bool {
        self.dash && self.status != 0 && self.option(Opt::ErrExit)
    }

    /// Whether `exit` runs the action for EXIT where it is. In a function, the
    /// action has the local variables, the parameters, and the redirections
    /// that `exit` has, its own included, and so it does in a subshell. Else
    /// it comes after the end of all commands that run. In dash it always does.
    pub fn ends_in_place(&self) -> bool {
        if self.dash {
            return false;
        }
        !self.frames.is_empty() || self.subshells > 0 && !self.substitutes
    }

    /// The same as `run_exit_trap`, inside the functions and files that run.
    pub fn run_exit_action(&mut self) {
        // A signal, or a new action that the old one sets, does not run one
        // again.
        if std::mem::replace(&mut self.traps.exiting, true) {
            return;
        }
        let Some(action) = self.traps.actions.get(&EXIT).cloned() else {
            return;
        };
        self.guarded = false;
        self.own.place = None;
        let status = self.status;
        self.trapped = Some((status, self.returns));
        // The trace of a subshell shows it one level deeper.
        self.levels += usize::from(self.bash && self.subshells > 0 && !self.substitutes);
        let result = self.run(&mut Input::text(action, 1), "exit trap");
        let result = result.and_then(|()| self.check_end());
        let ends = match result {
            Err(Unwind::Exit | Unwind::Fatal) => true,
            Err(Unwind::Return) => !self.dash || self.is_failure(),
            // An error in it is the last word.
            Err(Unwind::Abort) => self.dash,
            _ => false,
        };
        if !ends {
            self.status = status;
        }
    }

    /// The same for a command that fails after `set -e`. The functions that run
    /// have lost their variables by then, and the action still has their names
    /// and parameters. A subshell keeps all of it. A function or a built-in
    /// with redirections ends before the action, with all that runs in it.
    pub fn run_failure_action(&mut self) {
        if !self.ends_in_place() {
            return;
        }
        self.failing = self.redirected > 0;
        if self.failing || self.traps.exiting || !self.traps.actions.contains_key(&EXIT) {
            return;
        }
        if self.subshells == 0 {
            self.drop_layers(0);
        }
        self.run_exit_action();
    }

    /// End as the signal would have ended the shell.
    pub fn die(&mut self, number: i32) -> ! {
        // The action for EXIT does not find it again. Another one that comes then ends it.
        self.traps.use_up(number);
        // In dash such an end is only the system's.
        if !self.dash {
            if self.traps.exit_acts() && !self.traps.exiting {
                // The actions of the signals that came with it are first. `exit` in one leaves
                // the others out.
                let _ = self.run_traps();
            }
            self.run_exit_trap();
        }
        if number == SIGHUP && !self.dash {
            self.hang_up();
            self.save_history();
        }
        self.release_terminal();
        let _ = sigaction(number, Some(&Sigaction::default_action()), None);
        let _ = kill(std::process::id() as i32, number);
        // The signal is blocked, from before the shell started.
        std::process::exit(128 + number)
    }
}

/// The `trap` built-in.
pub fn trap(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (known, synopsis): (&[u8], _) = if shell.bash {
        (b"lp", "[-lp] [[arg] signal_spec ...]")
    } else {
        (b"p", "[-p] [[action] condition ...]")
    };
    let Ok((letters, words)) = letters(shell, args, known, synopsis) else {
        return failed(shell, TROUBLE);
    };
    let (bash, lenient) = (shell.bash, shell.lenient());
    if letters.contains(&b'l') {
        return write_out(shell, b"trap", signal_table().as_bytes());
    }
    let parse = |word: &[u8]| {
        let upper = word.to_ascii_uppercase();
        let own = PSEUDO.iter().find(|(_, name)| name.as_bytes() == upper);
        let own = own.filter(|_| bash).map(|(number, _)| *number);
        own.or_else(|| parse(word))
    };
    let invalid = |shell: &Shell, word: &[u8]| {
        shell.error(&[b"trap: ", word, b": invalid signal specification"].concat());
    };
    let show = |number: i32, action: Option<&Bytes>| {
        let action = action.map_or(b"-".to_vec(), |action| quote::single(action));
        let prefix = if lenient && SIGNALS.contains(&number) {
            "SIG"
        } else {
            ""
        };
        let name = format!(" {prefix}{}\n", name(number));
        [b"trap -- ", &action[..], name.as_bytes()].concat()
    };
    if words.is_empty() {
        let mut list = shell.traps.listed();
        let mut text = Vec::new();
        // With -p, also what is in its default state. KILL and STOP
        // cannot leave it, so they are not listed.
        let all = !letters.is_empty() && !lenient;
        let pseudo = PSEUDO.iter().map(|(number, _)| *number);
        for number in std::iter::once(EXIT).chain(named()).chain(pseudo) {
            let action = list.remove(&number);
            let unset = all && number < DEBUG && ![SIGKILL, SIGSTOP].contains(&number);
            if action.is_some() || unset {
                text.extend(show(number, action.as_ref()));
            }
        }
        return write_out(shell, b"trap", &text);
    }
    if !letters.is_empty() {
        let list = shell.traps.listed();
        let mut status = 0;
        for word in words {
            match parse(word) {
                Some(number) => {
                    let action = list.get(&number);
                    if lenient && action.is_none() {
                        continue;
                    }
                    let line = show(number, action);
                    status = write_out(shell, b"trap", &line)?.max(status);
                }
                None => {
                    invalid(shell, word);
                    status = 1;
                }
            }
        }
        return Ok(status);
    }
    // A number in the place of the action is a condition to reset. So is a
    // single operand that names one.
    let resets = words[0].iter().all(u8::is_ascii_digit) && !words[0].is_empty()
        || words.len() == 1 && parse(&words[0]).is_some();
    let (action, conditions) = if resets {
        (None, words)
    } else {
        (Some(&words[0][..]).filter(|a| *a != b"-"), &words[1..])
    };
    if conditions.is_empty() {
        usage(shell, "trap", synopsis);
        return failed(shell, TROUBLE);
    }
    let mut status = 0;
    for word in conditions {
        match parse(word) {
            Some(number) if action.is_some() && reserved(number) => {
                shell.error_about(&[b"trap: ", &word[..]].concat(), "cannot be trapped");
                status = 1;
            }
            Some(number) => {
                if number == SIGCHLD {
                    // It is only for children that end from now on.
                    shell.poll_jobs();
                    shell.jobs.ends = 0;
                }
                shell.traps.set(number, action);
            }
            None => {
                invalid(shell, word);
                status = 1;
            }
        }
    }
    Ok(status)
}
