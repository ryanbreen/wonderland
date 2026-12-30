//! Run a command on a pseudoterminal of its own, as a job of the caller's
//! shell. This is use_pty of sudoers(5) and the process model of sudo(8).
//!
//! Three processes take part. The first stays in the caller's session and
//! copies between the caller's terminal and the new one. The second, the
//! monitor, leads a session on the new terminal. The third is the command, in
//! a process group of its own there. When the command stops, the monitor says
//! so, and the first process stops its own group with the same signal, so the
//! caller's shell sees a stopped job. A continued job goes on the same way.
//!
//! A command cannot reach the caller's terminal, neither to push input into
//! it nor to stay on it after the end.
use super::{
    input::{self, Held},
    launch::Start,
    session,
    taps::{Taps, Theirs},
};
use bu_iolog::{Stream, Tape};
use bu_sys::{
    accounts::session::{set_controlling_terminal, wait_ready, Ready},
    handlers::caught,
    process,
    shell::{self, Fork},
    signal::{
        self, Sigaction, SIGALRM, SIGCHLD, SIGCONT, SIGHUP, SIGINT, SIGKILL, SIGQUIT, SIGSTOP,
        SIGPIPE, SIGTERM, SIGTSTP, SIGTTIN, SIGTTOU, SIGUSR1, SIGUSR2, SIGWINCH,
    },
    terminal::{cfmakeraw, set_window_size, window_size, Termios, TCSANOW},
};
use std::{
    fs::File,
    io::{self, IsTerminal, Read, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::{net::UnixStream, process::ExitStatusExt},
    },
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

/// How a command ended.
pub struct Outcome {
    /// Its status, or the signal that killed it.
    pub end: Result<u8, i32>,
    /// The signal that told sudo itself to end meanwhile.
    pub told: Option<i32>,
    /// Whether it was told to end because its time was up, or because its log
    /// could not be written. It may have caught that and ended as if nothing had
    /// happened.
    pub late: bool,
    /// Why a stream of the caller did not get or give all that the command wrote
    /// or read. The command itself had a pipe there and does not know.
    pub lost: Option<String>,
}

/// The signals that go on to the command, unless the caller ignores them.
const RELAYED: [i32; 8] = [
    SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP, SIGUSR1, SIGUSR2, SIGALRM,
];
/// Those that end sudo itself.
pub const ENDING: [i32; 4] = [SIGHUP, SIGINT, SIGQUIT, SIGTERM];
/// How long a wait lasts, for a signal that comes just before it.
const TICK: Duration = Duration::from_millis(500);
/// Between the signals that end a command whose sudo is gone.
pub const GRACE: Duration = Duration::from_secs(2);
/// What ends a command that has had its time. SIGKILL follows after the grace.
pub const LATE: &[i32] = &[SIGHUP, SIGTERM];
/// What a command that has ended can have left in the terminal, with room.
const REST: usize = 1 << 20;

// The monitor and the first process exchange pairs of bytes, a kind and a value.
const EXITED: u8 = b'x';
const KILLED: u8 = b'k';
const STOPPED: u8 = b's';
const SIGNAL: u8 = b'n';
/// Continue the command; the value is 1 for the foreground.
const RESUME: u8 = b'c';

fn send(mut link: &UnixStream, kind: u8, value: i32) -> io::Result<()> {
    link.write_all(&[kind, value as u8])
}
fn transient(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
    )
}

/// The lines and columns of a terminal, for a log. A terminal without a size
/// has that of an old one there.
pub fn size(tty: &File) -> (u16, u16) {
    let size = window_size(tty.as_fd()).map_or((0, 0), |size| (size.ws_row, size.ws_col));
    if size.0 == 0 || size.1 == 0 {
        return (24, 80);
    }
    size
}

/// The caller's terminal, or nothing when the caller has none.
pub fn terminal() -> Option<File> {
    let tty = File::options()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .ok()?;
    bu_sys::terminal_attributes(tty.as_fd()).ok()?;
    Some(tty)
}

/// Run the command. `keyboard` is false for a command that starts in the
/// background, which reads nothing from its standard input.
pub(super) fn run(start: &Start, tty: File, keyboard: bool) -> io::Result<u8> {
    let Outcome { end, lost, .. } = follow(start, tty, keyboard)?;
    if let Some(tell) = start.ended {
        tell(end);
    }
    start.close();
    match lost {
        Some(why) => {
            super::complain(start.name, &[why.as_bytes()]);
            Ok(1)
        }
        None => end.or_else(|sig| input::die(sig)),
    }
}

/// The same, where the caller of this says what comes after the end.
pub fn follow(start: &Start, tty: File, keyboard: bool) -> io::Result<Outcome> {
    // The caller may signal a process with the caller's real user ID.
    process::setuid(0)?;
    let (master, slave) = process::terminal_pair()?;
    let modes = bu_sys::terminal_attributes(tty.as_fd())?;
    bu_sys::set_terminal_attributes(slave.as_fd(), TCSANOW, &modes)?;
    if let Ok(size) = window_size(tty.as_fd()) {
        set_window_size(master.as_fd(), &size)?;
    }
    session::grant_terminal(slave.as_fd(), start.account).map_err(io::Error::other)?;
    bu_sys::nonblocking(master.as_fd())?;
    // This file description is not shared with the caller.
    bu_sys::nonblocking(tty.as_fd())?;
    let (ours, theirs) = UnixStream::pair()?;
    let taps = Taps::new(start.tape)?;

    // In a pipeline the other programs may use the terminal. The command then
    // starts in the background of its own, and gets the keyboard on its first
    // use of the terminal.
    let shared = !io::stdin().is_terminal() || !io::stdout().is_terminal();
    let front = shell::foreground_group(tty.as_raw_fd()) == shell::own_group();
    let wants = keyboard && front && !shared;
    let mut held = Held::set(&[SIGTTIN, SIGTTOU], Sigaction::ignore())?;
    held.add(&[SIGCHLD, SIGCONT, SIGWINCH], Sigaction::counted())?;
    // A stop that came at the question for a password has had its effect. One of the others
    // would have ended this process, so the command still gets it.
    let stops = caught(SIGTSTP);
    let relayed = held.add_unless_ignored(&RELAYED, Sigaction::counted())?;
    if start.tape.is_some() {
        // A pipeline whose next program has ended is the command's to notice.
        held.add(&[SIGPIPE], Sigaction::ignore())?;
    }
    // A signal for this group is not for the monitor, which leaves it first.
    let mask = input::all_signals().block()?;
    // With a session to close, they all waited before.
    let mask = start.opened.map_or(mask, |opened| opened.mask());
    if let Fork::Child = shell::fork()? {
        // The ends that belong to the first process. An open master here would
        // hide its hangup.
        drop((master, tty, ours, held));
        let taps = taps.theirs();
        let status = match watch(start, (slave, taps), &theirs, (keyboard, wants), mask) {
            Ok(()) => 0,
            Err(e) => {
                super::complain(start.name, &[bu_diag::file_error(&e).as_bytes()]);
                1
            }
        };
        std::process::exit(status)
    }
    mask.restore()?;
    drop(theirs);
    let taps = taps.start()?;
    let mut relay = Relay {
        tape: start.tape.map(Arc::as_ref),
        told: None,
        over: false,
        tty,
        master,
        link: ours,
        saved: None,
        shared,
        behind: Some(slave).filter(|_| !wants),
        wants,
        waiting: false,
        hung_up: false,
        input: Vec::new(),
        output: Vec::new(),
        resized: 0,
        signals: relayed.into_iter().map(|sig| (sig, if sig == SIGTSTP { stops } else { 0 })).collect(),
        late: start.timeout.map(|left| (Instant::now() + left, LATE)),
    };
    let ended = relay.work();
    if let Some(opened) = start.opened {
        // Before the handlers are gone.
        opened.hold();
    }
    relay.cook();
    let lost = taps.finish();
    let end = match ended? {
        (EXITED, code) => Ok(code),
        (_, sig) => Err(sig.into()),
    };
    Ok(Outcome {
        end,
        told: relay.told,
        late: relay.over,
        lost,
    })
}

struct Relay<'a> {
    /// The log of the session.
    tape: Option<&'a Tape>,
    /// The signal that told this process to end.
    told: Option<i32>,
    /// Whether the command was told to end for another reason.
    over: bool,
    tty: File,
    master: File,
    link: UnixStream,
    /// The modes to put back, while this process has the terminal raw.
    saved: Option<Termios>,
    /// Other programs of a pipeline can use the terminal too.
    shared: bool,
    /// The command's terminal, while the command has not had the keyboard.
    behind: Option<File>,
    /// Whether the command gets the keyboard.
    wants: bool,
    /// The command has stopped for the terminal, and the job is not in the
    /// foreground.
    waiting: bool,
    hung_up: bool,
    input: Vec<u8>,
    output: Vec<u8>,
    resized: u32,
    signals: Vec<(i32, u32)>,
    /// When the command has had its time, and the signals that it gets then.
    late: Option<(Instant, &'static [i32])>,
}
impl Relay<'_> {
    fn in_front(&self) -> bool {
        !self.hung_up && shell::foreground_group(self.tty.as_raw_fd()) == shell::own_group()
    }
    /// Take the terminal raw, so that each key reaches the command's terminal.
    fn uncook(&mut self) -> io::Result<()> {
        let modes = bu_sys::terminal_attributes(self.tty.as_fd())?;
        // A command that started in the background got the modes of another
        // program, a shell that reads its next line for example.
        if let Some(slave) = self.behind.take() {
            bu_sys::set_terminal_attributes(slave.as_fd(), TCSANOW, &modes)?;
        }
        let mut raw = modes;
        // The BSD backends report a failed conversion; the others cannot fail.
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        cfmakeraw(&mut raw)?;
        #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
        cfmakeraw(&mut raw);
        // The other programs of a pipeline still end their lines as before.
        if self.shared {
            raw.c_oflag = modes.c_oflag;
        }
        bu_sys::set_terminal_attributes(self.tty.as_fd(), TCSANOW, &raw)?;
        self.saved = Some(modes);
        Ok(())
    }
    /// Put the modes back, unless another job has the terminal now.
    fn cook(&mut self) {
        if let Some(modes) = self.saved.take().filter(|_| self.in_front()) {
            let _ = bu_sys::set_terminal_attributes(self.tty.as_fd(), TCSANOW, &modes);
        }
    }
    fn hang_up(&mut self) -> io::Result<()> {
        if !std::mem::replace(&mut self.hung_up, true) {
            send(&self.link, SIGNAL, SIGHUP)?;
        }
        Ok(())
    }

    /// Copy until the command ends. Returns how it ended.
    fn work(&mut self) -> io::Result<(u8, u8)> {
        loop {
            for (sig, seen) in &mut self.signals {
                let count = caught(*sig);
                if std::mem::replace(seen, count) != count {
                    if ENDING.contains(sig) {
                        self.told = Some(*sig);
                    }
                    send(&self.link, SIGNAL, *sig)?;
                }
            }
            if !self.over && self.tape.is_some_and(|tape| !tape.good()) {
                self.late = Some((Instant::now(), LATE));
            }
            let mut tick = TICK;
            if let Some((at, signals)) = self.late {
                let left = at.saturating_duration_since(Instant::now());
                tick = tick.min(left);
                if left.is_zero() {
                    self.over = true;
                    for &sig in signals {
                        send(&self.link, SIGNAL, sig)?;
                    }
                    self.late = (signals == LATE).then(|| (at + GRACE, &[SIGKILL][..]));
                    tick = TICK;
                }
            }
            let count = caught(SIGWINCH);
            if std::mem::replace(&mut self.resized, count) != count {
                self.resize();
            }
            let front = self.in_front();
            if !front {
                self.saved = None;
            } else if self.waiting {
                self.waiting = false;
                self.wants = true;
                self.uncook()?;
                send(&self.link, RESUME, 1)?;
            } else if self.wants && self.saved.is_none() {
                self.uncook()?;
            }
            self.put();
            let keys = self.saved.is_some() && self.input.is_empty();
            let mut fds = [
                Ready::new(self.link.as_fd(), true, false),
                Ready::new(
                    self.master.as_fd(),
                    self.output.is_empty(),
                    !self.input.is_empty(),
                ),
                Ready::new(self.tty.as_fd(), keys, !self.output.is_empty()),
            ];
            let count = if keys || !self.output.is_empty() {
                3
            } else {
                2
            };
            if let Err(e) = wait_ready(&mut fds[..count], Some(tick)) {
                if transient(&e) {
                    continue;
                }
                return Err(e);
            }
            let [link, master, tty] = fds.map(|fd| fd.ready);
            if master {
                self.get()?;
            }
            if tty && keys {
                self.type_in()?;
            }
            if link {
                let mut news = [0; 2];
                self.link.read_exact(&mut news)?;
                match news[0] {
                    STOPPED => self.stopped(news[1].into())?,
                    kind => {
                        self.finish();
                        return Ok((kind, news[1]));
                    }
                }
            }
        }
    }
    fn resize(&self) {
        if let Ok(size) = window_size(self.tty.as_fd()) {
            let _ = set_window_size(self.master.as_fd(), &size);
        }
        if let Some(tape) = self.tape {
            let (lines, columns) = size(&self.tty);
            tape.size(lines, columns);
        }
    }
    /// Keep a part of the output for the caller's terminal, and for the log.
    fn hear(&mut self, bytes: &[u8]) {
        self.output.extend(bytes);
        if let Some(tape) = self.tape {
            tape.data(Stream::TtyOut, bytes);
        }
    }
    /// Read what the command wrote, and write what was typed.
    fn get(&mut self) -> io::Result<()> {
        if self.output.is_empty() {
            let mut buffer = [0; 8192];
            match self.master.read(&mut buffer) {
                Ok(n) => self.hear(&buffer[..n]),
                Err(e) if transient(&e) => {}
                // Every program has closed the terminal: the news is next.
                Err(_) => std::thread::sleep(Duration::from_millis(1)),
            }
        }
        if !self.input.is_empty() {
            match self.master.write(&self.input) {
                Ok(n) => drop(self.input.drain(..n)),
                Err(e) if transient(&e) => {}
                Err(_) => self.input.clear(),
            }
        }
        Ok(())
    }
    fn type_in(&mut self) -> io::Result<()> {
        let mut buffer = [0; 4096];
        match self.tty.read(&mut buffer) {
            Ok(n @ 1..) => {
                self.input.extend(&buffer[..n]);
                if let Some(tape) = self.tape {
                    tape.data(Stream::TtyIn, &buffer[..n]);
                }
            }
            Err(e) if transient(&e) => {}
            // In the background this is not the end of the terminal.
            _ if self.in_front() => self.hang_up()?,
            _ => {}
        }
        Ok(())
    }
    /// Show what the command wrote, as far as the terminal takes it.
    fn put(&mut self) {
        while !self.output.is_empty() {
            match self.tty.write(&self.output) {
                Ok(n) => drop(self.output.drain(..n)),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
                Err(_) => {
                    let _ = self.hang_up();
                    self.output.clear();
                }
            }
        }
    }
    /// The last output, after the command has ended or stopped.
    fn finish(&mut self) {
        let mut copied = 0;
        let mut blocked = false;
        while copied < REST {
            if !blocked {
                self.put();
            }
            if !blocked && !self.output.is_empty() {
                // A terminal that takes nothing for a while loses the rest, and
                // the log still gets it.
                let mut fds = [Ready::new(self.tty.as_fd(), false, true)];
                match wait_ready(&mut fds, Some(GRACE)) {
                    Ok(0) => blocked = true,
                    Err(e) if !transient(&e) => blocked = true,
                    _ => {}
                }
                continue;
            }
            let mut buffer = [0; 8192];
            match self.master.read(&mut buffer) {
                Ok(n @ 1..) => {
                    copied += n;
                    self.hear(&buffer[..n]);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                _ => return,
            }
        }
    }
    fn stopped(&mut self, sig: i32) -> io::Result<()> {
        self.finish();
        let terminal = matches!(sig, SIGTTIN | SIGTTOU);
        if terminal && self.in_front() {
            self.waiting = true;
            return Ok(());
        }
        self.cook();
        let note = |sig| {
            if let Some(tape) = self.tape {
                tape.signal(sig);
            }
        };
        note(sig);
        {
            let _default = if sig == SIGSTOP {
                Held::set(&[], Sigaction::default_action())?
            } else {
                Held::set(&[sig], Sigaction::default_action())?
            };
            // The whole job, with a script that called this command.
            // A job that another one keeps from the terminal stops again when it
            // is continued in the background.
            loop {
                let continued = caught(SIGCONT);
                signal::kill(0, sig)?;
                if !terminal || self.in_front() || caught(SIGCONT) == continued {
                    break;
                }
            }
        }
        // Here the job has been continued. A kernel that has nobody to continue
        // it does not stop it.
        note(SIGCONT);
        self.resize();
        self.waiting = terminal;
        if !terminal {
            send(&self.link, RESUME, self.in_front().into())?;
        }
        Ok(())
    }
}

/// The monitor: start the command on the new terminal and report its changes.
fn watch(
    start: &Start,
    (slave, taps): (File, Theirs),
    mut link: &UnixStream,
    (keyboard, front): (bool, bool),
    mask: bu_sys::SignalSet,
) -> io::Result<()> {
    process::setsid()?;
    set_controlling_terminal(slave.as_fd())?;
    let mut held = Held::set(
        &[
            SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP, SIGTTIN, SIGTTOU, SIGUSR1, SIGUSR2, SIGALRM,
        ],
        Sigaction::ignore(),
    )?;
    held.add(&[SIGCHLD], Sigaction::counted())?;
    mask.restore()?;
    let mut command = start.command();
    redirect(&mut command, &slave, keyboard)?;
    if !taps.connect(&mut command) {
        return Ok(());
    }
    let terminal = slave.as_raw_fd();
    let child = match shell::fork()? {
        Fork::Child => {
            let _ = shell::set_group(0, 0);
            if front {
                let _ = shell::give_terminal(terminal, shell::own_group());
            }
            // The command starts with the caller's signal actions.
            drop(held);
            start.replace(command);
            std::process::exit(1)
        }
        Fork::Parent(pid) => pid,
    };
    drop(command);
    // One of the two processes is first; the other call does no harm.
    let _ = shell::set_group(child, child);
    let mut group = child;
    loop {
        while let Some((_, status)) = shell::wait(child, false, true)? {
            if status.stopped_signal().is_none() && !status.continued() {
                // The end of this session hangs up on its foreground group.
                // What the command left in the background goes on.
                let _ = shell::give_terminal(terminal, shell::own_group());
            }
            if let Some(code) = status.code() {
                return send(link, EXITED, code);
            }
            if let Some(sig) = status.signal() {
                return send(link, KILLED, sig);
            }
            if let Some(sig) = status.stopped_signal() {
                let now = shell::foreground_group(terminal);
                group = if now > 0 && now != shell::own_group() {
                    now
                } else {
                    child
                };
                send(link, STOPPED, sig)?;
            }
        }
        match wait_ready(&mut [Ready::new(link.as_fd(), true, false)], Some(TICK)) {
            Ok(0) => continue,
            Err(e) if transient(&e) => continue,
            other => other?,
        };
        let mut order = [0; 2];
        if link.read_exact(&mut order).is_err() {
            return end(child);
        }
        match order[0] {
            RESUME => {
                if order[1] == 0 {
                    // Another job has the caller's terminal, so a read stops
                    // the command again.
                    let _ = shell::give_terminal(terminal, shell::own_group());
                } else if shell::give_terminal(terminal, group).is_err() {
                    let _ = shell::give_terminal(terminal, child);
                }
                let _ = signal::kill(-child, SIGCONT);
            }
            _ => {
                let _ = signal::kill(-child, order[1].into());
            }
        }
    }
}

/// The streams that are terminals become the new terminal. The others, a pipe
/// for example, go to the command as they are.
fn redirect(command: &mut Command, slave: &File, keyboard: bool) -> io::Result<()> {
    if io::stdin().is_terminal() {
        if keyboard {
            command.stdin(slave.try_clone()?);
        } else {
            command.stdin(Stdio::null());
        }
    }
    if io::stdout().is_terminal() {
        command.stdout(slave.try_clone()?);
    }
    if io::stderr().is_terminal() {
        command.stderr(slave.try_clone()?);
    }
    Ok(())
}

/// End a command whose first process is gone.
fn end(child: i32) -> io::Result<()> {
    for sig in [SIGHUP, SIGTERM, SIGKILL] {
        let _ = signal::kill(-child, sig);
        let _ = signal::kill(-child, SIGCONT);
        let until = Instant::now() + GRACE;
        while Instant::now() < until {
            if shell::wait(child, false, false)?.is_some() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    Ok(())
}
