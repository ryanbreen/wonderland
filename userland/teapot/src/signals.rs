//! The signals of the "Controlling nginx" page of the original's documentation.
use bu_sys::{
    handlers,
    signal::{
        sigaction, Sigaction, Signal, SignalSet, SIGCHLD, SIGHUP, SIGINT, SIGQUIT, SIGTERM,
        SIGUSR1, SIGUSR2, SIGWINCH,
    },
};
use std::io;

pub const RELOAD: i32 = SIGHUP;
pub const REOPEN: i32 = SIGUSR1;
pub const QUIT: i32 = SIGQUIT;
pub const STOP: i32 = SIGTERM;
pub const INTERRUPT: i32 = SIGINT;
pub const PAUSE: i32 = SIGWINCH;
pub const CHILD: i32 = SIGCHLD;
pub const UPGRADE: i32 = SIGUSR2;
const ALL: [i32; 8] = [RELOAD, REOPEN, QUIT, STOP, INTERRUPT, PAUSE, CHILD, UPGRADE];

/// The signals that a process waits for. They stay blocked, but for the time of a wait.
pub struct Signals {
    seen: [u32; ALL.len()],
    pub welcome: SignalSet,
}
impl Signals {
    pub fn new() -> io::Result<Self> {
        let mut welcome = SignalSet::default();
        for number in ALL {
            if let Some(signal) = Signal::from_number(number) {
                welcome.insert(signal);
                sigaction(number, Some(&Sigaction::counted_with_sender()), None)?;
            }
        }
        // Whoever started the server may have blocked other signals. These have to come in.
        welcome.block()?;
        bu_sys::ignore_sigpipe()?;
        Ok(Self {
            seen: ALL.map(handlers::caught),
            welcome,
        })
    }
    /// Whether the signal came since the last call, and who it came from as the log says it.
    pub fn take(&mut self, number: i32) -> Option<String> {
        let place = ALL.iter().position(|known| *known == number)?;
        let count = handlers::caught(number);
        if std::mem::replace(&mut self.seen[place], count) == count {
            return None;
        }
        let name = Signal::from_number(number).map_or("", Signal::name);
        let name = name.strip_prefix("SIG").unwrap_or(name);
        let from = handlers::sender(number).map_or(String::new(), |pid| format!(" from {pid}"));
        Some(format!("signal {number} (SIG{name}) received{from}"))
    }
    /// Whether the last one of these came from the process that started this one.
    pub fn is_from_parent(number: i32) -> bool {
        handlers::sender(number) == Some(bu_sys::shell::parent_id() as i32)
    }
}
