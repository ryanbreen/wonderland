//! What the programs of SSH say on standard error, in the file of -E, or in the log of the system.
use super::patterns;
use std::{
    fs::File,
    io::{self, Write},
    panic::Location,
    sync::{
        atomic::{AtomicU8, Ordering::Relaxed},
        Mutex, OnceLock, RwLock,
    },
};

/// How much is said. Each level has what those before it have.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Quiet,
    Fatal,
    Error,
    Info,
    Verbose,
    Debug,
    Debug2,
    Debug3,
}
impl Level {
    pub fn named(name: &[u8]) -> Self {
        match name {
            b"SILENT" | b"QUIET" => Self::Quiet,
            b"FATAL" => Self::Fatal,
            b"ERROR" => Self::Error,
            b"VERBOSE" => Self::Verbose,
            b"DEBUG" => Self::Debug,
            b"DEBUG2" => Self::Debug2,
            b"DEBUG3" => Self::Debug3,
            _ => Self::Info,
        }
    }
}
static LEVEL: AtomicU8 = AtomicU8::new(Level::Info as u8);
static FILE: Mutex<Option<File>> = Mutex::new(None);
/// What takes the messages in place of standard error.
static SINK: OnceLock<fn(Level, &str)> = OnceLock::new();
/// The places in the source whose messages all show, by their patterns.
static WATCHED: RwLock<Vec<Vec<u8>>> = RwLock::new(Vec::new());

pub fn set(level: Level) {
    LEVEL.store(level as u8, Relaxed);
}
const LEVELS: [(Level, &str); 8] = [
    (Level::Quiet, "QUIET"),
    (Level::Fatal, "FATAL"),
    (Level::Error, "ERROR"),
    (Level::Info, "INFO"),
    (Level::Verbose, "VERBOSE"),
    (Level::Debug, "DEBUG"),
    (Level::Debug2, "DEBUG2"),
    (Level::Debug3, "DEBUG3"),
];
/// One level more, or one less, and its name.
pub fn step(more: bool) -> &'static str {
    let at = usize::from(LEVEL.load(Relaxed));
    let at = if more {
        (at + 1).min(7)
    } else {
        at.saturating_sub(1)
    };
    set(LEVELS[at].0);
    LEVELS[at].1
}
pub fn level() -> Level {
    let now = LEVEL.load(Relaxed);
    let mut all = LEVELS.iter().map(|(level, _)| *level);
    all.find(|level| *level as u8 == now).unwrap_or(Level::Info)
}
pub fn shows(level: Level) -> bool {
    level as u8 <= LEVEL.load(Relaxed)
}
/// Let all of it go to a file from now on.
pub fn to_file(file: File) {
    *FILE.lock().unwrap_or_else(|e| e.into_inner()) = Some(file);
}
/// Let the messages with a level go somewhere else from now on, such as the log of the system.
pub fn to_sink(sink: fn(Level, &str)) {
    let _ = SINK.set(sink);
}
/// Let every message show whose place fits one of these lists of patterns, whatever its level is.
/// They take the place of those before.
/// A place is `FILE::LINE`: a program does not know the name of the function.
pub fn watch(places: &[Vec<u8>]) {
    *WATCHED.write().unwrap_or_else(|e| e.into_inner()) = places.to_vec();
}
/// Whether it goes to standard error.
pub fn is_shown() -> bool {
    FILE.lock().unwrap_or_else(|e| e.into_inner()).is_none()
}
/// Write a line. It ends with a carriage return too, because the terminal can be one that the
/// far side has. Nothing that a server says can act on it.
pub fn write(text: &str) {
    raw((shown(text) + "\r\n").as_bytes());
}
/// Write a line that ends without the carriage return.
pub fn plain(text: &str) {
    raw((shown(text) + "\n").as_bytes());
}
/// Text with escapes in place of what a terminal could act on.
pub fn shown(text: &str) -> String {
    let mut line = String::with_capacity(text.len() + 2);
    for letter in text.chars() {
        match letter {
            '\n' | '\t' => line.push(letter),
            _ if letter.is_control() => line += &format!("\\{:03o}", u32::from(letter)),
            _ => line.push(letter),
        }
    }
    line
}
pub fn raw(bytes: &[u8]) {
    let mut file = FILE.lock().unwrap_or_else(|e| e.into_inner());
    let _ = match &mut *file {
        Some(file) => file.write_all(bytes),
        None => io::stderr().lock().write_all(bytes),
    };
}
/// An error, whatever the level is: the settings are not known yet.
pub fn say(text: &str) {
    write(text);
}
#[track_caller]
pub fn at(level: Level, text: &str) {
    let mut level = level;
    let mut line = String::new();
    if let Some(place) = watched(Location::caller()) {
        level = level.max(Level::Debug);
        line = format!("{place}: ");
    } else if !shows(level) {
        return;
    }
    if level > Level::Verbose {
        let number = level as u8 - Level::Verbose as u8;
        line.insert_str(0, &format!("debug{number}: "));
    }
    line += text;
    match SINK.get() {
        Some(sink) => sink(level, &line),
        None => write(&line),
    }
}
/// The place of a message, and who says it, when LogVerbose asks for that place.
fn watched(at: &Location) -> Option<String> {
    let all = WATCHED.read().unwrap_or_else(|e| e.into_inner());
    if all.is_empty() {
        return None;
    }
    let file = at.file().rsplit(['/', '\\']).next().unwrap_or_default();
    let place = format!("{file}::{}", at.line());
    let fits = all.iter().any(|own| patterns::list(own, place.as_bytes()));
    let name = std::env::args_os().next().unwrap_or_default();
    let name = name.to_string_lossy();
    fits.then(|| format!("{place} (bin={name}, pid={})", std::process::id()))
}
/// The reason why the program ends.
#[track_caller]
pub fn fatal(text: &str) {
    at(Level::Fatal, text);
}
#[track_caller]
pub fn error(text: &str) {
    at(Level::Error, text);
}
#[track_caller]
pub fn info(text: &str) {
    at(Level::Info, text);
}
#[track_caller]
pub fn debug(text: &str) {
    at(Level::Debug, text);
}
