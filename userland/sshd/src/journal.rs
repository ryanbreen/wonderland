//! The log: standard error, the file of -E in its place, or the log of the system.
use crate::{
    config::Settings,
    file::{Config, Connection},
};
use bu_ssh::{
    log::{self, Level},
    system,
};
use std::{
    io::Write,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        OnceLock,
    },
};

/// A line about what the server does.
macro_rules! note {
    ($($line:tt)*) => {
        bu_ssh::log::info(&format!($($line)*))
    };
}
/// A line about what it could not do.
macro_rules! fault {
    ($($line:tt)*) => {
        bu_ssh::log::error(&format!($($line)*))
    };
}
pub(crate) use {fault, note};

/// Whether the lines go to the log of the system.
static SYSTEM: AtomicBool = AtomicBool::new(false);
/// The level of the command line, which counts for more than that of the configuration.
static ASKED: OnceLock<Level> = OnceLock::new();

/// Whether the server leaves the foreground, as a service does.
static LEAVES: AtomicBool = AtomicBool::new(false);
/// Whether -d asks for all there is to know.
static DEBUGS: AtomicBool = AtomicBool::new(false);
pub fn debugs() -> bool {
    DEBUGS.load(Relaxed)
}

/// Begin the log that the settings ask for.
pub fn open(settings: &Settings) {
    let config = &settings.config;
    system::prepare(config.word("syslogfacility", None), "sshd".into());
    // The console of Breenix is the log of a server that stays in the foreground.
    let shown = settings.shown || cfg!(target_os = "breenix") && settings.foreground;
    SYSTEM.store(!shown, Relaxed);
    DEBUGS.store(settings.debugs > 0, Relaxed);
    LEAVES.store(!settings.foreground, Relaxed);
    if let Some(asked) = settings.level {
        let _ = ASKED.set(asked);
    }
    level(config, None);
    log::to_sink(line);
}
/// How much the log has from now on, and from which places it has everything.
pub fn level(config: &Config, to: Option<&Connection>) {
    let named = || Level::named(config.word("loglevel", to));
    log::set(ASKED.get().copied().unwrap_or_else(named));
    let places = config.values("logverbose", to);
    let places = places.filter(|places| places[0] != b"none");
    log::watch(places.map_or(&[], Vec::as_slice));
}
/// Tell the log of the system too what a session says on the standard error of its user.
pub fn also(text: &str) {
    if SYSTEM.load(Relaxed) {
        system::send(Level::Error, text);
    }
}

/// One line, in one write, so that two connections do not write into each other's. Without a
/// log of the system it goes to standard error, where a service shows only what is wrong.
fn line(level: Level, text: &str) {
    if SYSTEM.load(Relaxed) {
        let sent = system::send(level, text.strip_prefix("sshd: ").unwrap_or(text));
        if sent || level > Level::Error && LEAVES.load(Relaxed) {
            return;
        }
    }
    let line = log::shown(text) + "\n";
    let _ = std::io::stderr().lock().write_all(line.as_bytes());
}
