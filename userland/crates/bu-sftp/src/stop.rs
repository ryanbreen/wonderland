//! Signals. Before a server is reached, and in scp always, they end the program and what it
//! started. In sftp the interrupt key then ends only what is going on.
use bu_sys::{
    handlers::caught,
    signal::{sigaction, Sigaction, SIGHUP, SIGINT, SIGQUIT, SIGTERM},
};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

static STAYS: AtomicBool = AtomicBool::new(false);
static SEEN: AtomicU32 = AtomicU32::new(0);

/// Have a program that starts now not hear the keys that this one answers.
pub fn deafen() {
    for signal in [SIGINT, SIGQUIT] {
        let _ = sigaction(signal, Some(&Sigaction::ignore()), None);
    }
}
pub fn heed() {
    for signal in [SIGINT, SIGTERM, SIGHUP] {
        let _ = sigaction(signal, Some(&Sigaction::counted()), None);
    }
    let _ = sigaction(SIGQUIT, Some(&Sigaction::default_action()), None);
}
/// From now on, the interrupt key does not end the program.
pub fn stay() {
    STAYS.store(true, Relaxed);
}
/// Whether the program has to end.
pub fn ends() -> bool {
    caught(SIGTERM) + caught(SIGHUP) > 0 || (caught(SIGINT) > 0 && !STAYS.load(Relaxed))
}
/// Forget earlier interrupts.
pub fn clear() {
    SEEN.store(caught(SIGINT), Relaxed);
}
/// Whether there was one since then.
pub fn interrupted() -> bool {
    caught(SIGINT) != SEEN.load(Relaxed)
}
