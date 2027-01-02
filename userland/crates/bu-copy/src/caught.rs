//! Signals that end a move to another file system. What it has copied so far has a name that
//! nobody looks for, so it goes first.
use bu_messages::tr;
use bu_sys::{
    handlers::caught,
    signal::{
        kill, sigaction, Sigaction, SIGALRM, SIGHUP, SIGINT, SIGPIPE, SIGPROF, SIGQUIT, SIGTERM,
        SIGUSR1, SIGUSR2, SIGVTALRM, SIGXCPU, SIGXFSZ, SIG_IGN,
    },
};
use std::io;

struct One {
    signal: i32,
    usual: Sigaction,
    before: u32,
}

/// The signals are only counted while this lives. After that, one that came does what it
/// would have done.
pub(super) struct Caught(Vec<One>);

impl Caught {
    pub fn new() -> io::Result<Self> {
        let mut all = Self(Vec::new());
        for signal in [
            SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGALRM, SIGPIPE, SIGUSR1, SIGUSR2, SIGXCPU, SIGXFSZ,
            SIGVTALRM, SIGPROF,
        ] {
            let mut usual = Sigaction::default();
            sigaction(signal, None, Some(&mut usual))?;
            // As nohup(1) and a shell's background jobs have it.
            if usual.handler == SIG_IGN {
                continue;
            }
            let before = caught(signal);
            sigaction(signal, Some(&Sigaction::counted()), None)?;
            all.0.push(One {
                signal,
                usual,
                before,
            });
        }
        Ok(all)
    }

    fn first(&self) -> Option<i32> {
        let came = |one: &&One| caught(one.signal) != one.before;
        self.0.iter().find(came).map(|one| one.signal)
    }

    pub fn check(&self) -> io::Result<()> {
        match self.first() {
            Some(_) => Err(io::Error::other(tr!("interrupted"))),
            None => Ok(()),
        }
    }
}

impl Drop for Caught {
    fn drop(&mut self) {
        let first = self.first();
        for one in &self.0 {
            let _ = sigaction(one.signal, Some(&one.usual), None);
        }
        if let Some(signal) = first {
            let _ = kill(std::process::id() as i32, signal);
        }
    }
}
