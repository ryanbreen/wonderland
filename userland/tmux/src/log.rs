//! What `-v` keeps: what the client and the server do, line by line, and with a second `-v` all that the server writes
//! to terminals. The files have what is typed in them, so nobody else may read them.
use std::{
    fmt::Arguments,
    fs::{self, File},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    sync::{
        atomic::{AtomicU8, Ordering::Relaxed},
        Mutex,
    },
    time::SystemTime,
};

const SAYS: u8 = 1;
const COPIES: u8 = 2;

/// Which of the files are there.
static KEPT: AtomicU8 = AtomicU8::new(0);
static FILES: Mutex<[Option<File>; 2]> = Mutex::new([None, None]);

/// A file in the current folder, which can be one of this process from before. Another's file or a link that stands
/// there is left alone.
fn file(kind: &str) -> Option<File> {
    let path = format!("tmux-{kind}-{}.log", std::process::id());
    let open = |fresh: bool| {
        File::options()
            .append(true)
            .create_new(fresh)
            .mode(0o600)
            .open(&path)
            .ok()
    };
    if let Some(file) = open(true) {
        return Some(file);
    }
    let about = fs::symlink_metadata(&path).ok()?;
    if !about.is_file() || about.uid() != bu_sys::user_ids().0 || about.nlink() != 1 {
        return None;
    }
    open(false).filter(|file| {
        file.metadata()
            .is_ok_and(|now| (now.dev(), now.ino()) == (about.dev(), about.ino()))
    })
}

/// Begin the files of this process. What cannot be written is not kept, and all goes on.
pub fn open(kind: &str, level: u8) {
    let files = [
        (level >= SAYS).then(|| file(kind)).flatten(),
        (level >= COPIES).then(|| file("out")).flatten(),
    ];
    KEPT.store(
        u8::from(files[0].is_some()) | u8::from(files[1].is_some()) << 1,
        Relaxed,
    );
    if let Ok(mut all) = FILES.lock() {
        *all = files;
    }
    say(format_args!(
        "{kind} {} of tmux {}, version 3.5a",
        std::process::id(),
        env!("CARGO_PKG_VERSION")
    ));
}

/// The server hears that it should begin, or stop.
pub fn toggle() {
    if KEPT.load(Relaxed) == 0 {
        return open("server", SAYS);
    }
    say(format_args!("the log stops"));
    open("server", 0);
}

fn keeps(which: u8) -> bool {
    KEPT.load(Relaxed) & which != 0
}

/// One line, with the time in front of it.
pub fn say(text: Arguments) {
    if !keeps(SAYS) {
        return;
    }
    let time = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let line = format!("{}.{:06} {text}\n", time.as_secs(), time.subsec_micros());
    if let Ok(mut files) = FILES.lock() {
        if let Some(file) = &mut files[0] {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

/// Bytes that go to a terminal.
pub fn copy(bytes: &[u8]) {
    if !keeps(COPIES) {
        return;
    }
    if let Ok(mut files) = FILES.lock() {
        if let Some(file) = &mut files[1] {
            let _ = file.write_all(bytes);
        }
    }
}

/// The start of some bytes, as text.
pub struct Start<'a>(pub &'a [u8]);

impl std::fmt::Display for Start<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            f,
            "{} bytes: {}",
            self.0.len(),
            self.0[..self.0.len().min(1000)].escape_ascii()
        )
    }
}

/// Say something that costs nothing when nobody keeps it.
macro_rules! log { ($($text:tt)*) => { $crate::log::say(format_args!($($text)*)) } }
