//! Keep a parent alive across the keyboard signals meant for its child.
use crate::{
    set_disposition,
    signal::{sigaction, sigprocmask, SIGINT, SIGQUIT, SIG_IGN, SIG_SETMASK},
    Handler,
};
use std::{
    fs::File,
    io::{self, Write},
    os::{
        fd::{AsRawFd, BorrowedFd},
        unix::process::CommandExt,
    },
    process::{Child, Command},
};

/// Keep the reader alive until its pager has restored the terminal.
/// Catch before spawn to cover even a pager that runs before spawn returns.
/// POSIX exec resets caught signals and preserves inherited ignores.
pub fn with_pager_signals(run: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    extern "C" fn catch(_: i32) {}

    fn protect(sig: i32, run: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        let old = set_disposition(sig, Handler::call(catch))?;
        let restore = || sigaction(sig, Some(&old), None);
        if old.handler == SIG_IGN {
            restore()?;
            return run();
        }
        let result = run();
        restore()?;
        result
    }

    protect(SIGINT, || protect(SIGQUIT, run))
}

/// Ignore the keyboard signals in this process from before the child can
/// run. Only the child gets the original dispositions, including signals
/// ignored by the caller.
pub fn spawn_shielded(command: &mut Command) -> io::Result<Child> {
    for sig in [SIGINT, SIGQUIT] {
        let old = set_disposition(sig, SIG_IGN)?;
        // SAFETY: the callback owns plain values and calls only sigaction(2)
        // and sigsetops(3), which are async-signal-safe, so it cannot meet a
        // lock held at the fork. Std cannot set a child's signal dispositions.
        unsafe { command.pre_exec(move || sigaction(sig, Some(&old), None)) };
    }
    command.spawn()
}

/// Leave this descriptor open in the next child. The caller's own copy
/// stays close-on-exec, so no other child inherits it.
pub fn share_descriptor(command: &mut Command, fd: BorrowedFd<'_>) {
    let fd = fd.as_raw_fd();
    // SAFETY: the callback owns one integer and calls only fcntl(2), which
    // is async-signal-safe and fails on a number that is no longer open.
    // Std passes only standard descriptors to a child.
    unsafe { command.pre_exec(move || crate::launch::inherit(fd, false)) };
}

/// Start the command as an ordinary program, whatever the daemon that starts it has set for
/// itself: with these signals blocked, and with this score adjustment of
/// proc_pid_oom_score_adj(5).
pub fn ordinary(command: &mut Command, blocked: u64, score: Option<i32>) {
    let score = score.map(|score| score.to_string());
    let prepare = move || {
        if let Some(score) = &score {
            // Without it, the program is only spared more than others.
            let file = File::options().write(true).open("/proc/self/oom_score_adj");
            let _ = file.and_then(|mut file| file.write_all(score.as_bytes()));
        }
        sigprocmask(SIG_SETMASK, Some(&blocked), None)
    };
    // SAFETY: the callback owns plain values and calls only open(2), write(2), close(2), and
    // sigprocmask(2). Std converts a path as short as this one on the stack, so nothing here
    // allocates or takes a lock after the fork. Std gives a child its parent's signal mask.
    unsafe { command.pre_exec(prepare) };
}
