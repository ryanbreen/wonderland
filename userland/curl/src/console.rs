//! What the command says about itself: warnings, notes, and errors. All of it
//! goes to standard error, or to the file of --stderr.
use super::Error;
use std::{
    fs::File,
    io::{self, IsTerminal, Write},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Mutex, PoisonError,
    },
};

/// Where messages go. None is standard error.
static SINK: Mutex<Option<Box<dyn Write + Send>>> = Mutex::new(None);
static SILENT: AtomicBool = AtomicBool::new(false);
static SHOWN: AtomicBool = AtomicBool::new(false);
static VERBOSE: AtomicBool = AtomicBool::new(false);

/// What -s, -S, and -v ask for. The options count from where they stand.
pub(crate) fn silent(on: bool) {
    SILENT.store(on, Relaxed);
}
pub(crate) fn silenced() -> bool {
    SILENT.load(Relaxed)
}
pub(crate) fn show_error(on: bool) {
    SHOWN.store(on, Relaxed);
}
pub(crate) fn verbose(on: bool) {
    VERBOSE.store(on, Relaxed);
}

/// Send the messages to a file, or to standard output for "-".
pub(crate) fn redirect(name: &std::ffi::OsStr) -> io::Result<()> {
    let sink: Box<dyn Write + Send> = if name == "-" {
        Box::new(crate::output::Page::now())
    } else {
        Box::new(File::create(name)?)
    };
    *SINK.lock().unwrap_or_else(PoisonError::into_inner) = Some(sink);
    Ok(())
}

/// Write to the messages. No one is left to tell when that fails.
pub(crate) fn say(text: &[u8]) {
    let mut sink = SINK.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = match &mut *sink {
        Some(sink) => sink.write_all(text).and_then(|()| sink.flush()),
        None => io::stderr().write_all(text),
    };
}

/// A line that can have words of a server, for the terminal of the user. A control
/// character could do more there than show, in UTF-8 and also as a single byte.
pub(crate) fn tame(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for chunk in text.utf8_chunks() {
        for c in chunk.valid().chars() {
            let c = if c.is_control() { '.' } else { c };
            out.extend(c.encode_utf8(&mut [0; 4]).bytes());
        }
        let single = chunk.invalid().iter();
        out.extend(single.map(|b| if matches!(b, 0x80..0xa0) { b'.' } else { *b }));
    }
    out
}

/// The width of the terminal, or of a line that no terminal limits.
pub(crate) fn columns() -> usize {
    let set = std::env::var("COLUMNS").ok().and_then(|n| n.parse().ok());
    let terminal = || {
        let error = io::stderr();
        if !error.is_terminal() {
            return None;
        }
        let columns = bu_sys::terminal_columns(std::os::fd::AsFd::as_fd(&error))?;
        Some(usize::from(columns)).filter(|n| *n > 0)
    };
    set.filter(|n| *n > 20 && *n < 10_000)
        .or_else(terminal)
        .unwrap_or(79)
}

/// Break a message at spaces, each line with its own mark.
fn lines(mark: &str, text: &str, width: usize) -> String {
    let width = width.saturating_sub(mark.len()).max(1);
    let mut out = String::new();
    let mut rest = text;
    while rest.len() > width {
        let mut cut = width;
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        if let Some(space) = rest[..cut].rfind(char::is_whitespace) {
            // The space stays at the end of its line.
            cut = space + 1;
        }
        let (line, tail) = rest.split_at(cut.max(1));
        out += &format!("{mark}{line}\n");
        rest = tail;
    }
    if !rest.is_empty() {
        out += &format!("{mark}{rest}\n");
    }
    out
}

/// Something that the user may not expect. -s leaves it out.
pub(crate) fn warn(text: &str) {
    if !SILENT.load(Relaxed) {
        say(lines("Warning: ", text, columns()).as_bytes());
    }
}
/// Something that -v tells, unless -s is there.
pub(crate) fn note(text: &str) {
    if VERBOSE.load(Relaxed) && !silenced() {
        say(lines("Note: ", text, columns()).as_bytes());
    }
}
/// The reason for an error that comes next, which -s leaves out.
pub(crate) fn detail(text: &str) {
    if !SILENT.load(Relaxed) {
        say(lines("curl: ", text, columns()).as_bytes());
    }
}
/// The end of a transfer that failed. -s leaves it out, unless -S is there.
pub(crate) fn complain((code, text): Error) {
    if text.is_empty() {
        // Something else told the user already.
        return;
    }
    if !SILENT.load(Relaxed) || SHOWN.load(Relaxed) {
        say(format!("curl: ({code}) {text}\n").as_bytes());
        if code == 60 {
            say(b"More details here: https://curl.se/docs/sslcerts.html\n\n");
            say(b"curl failed to verify the legitimacy of the server and therefore could not\n");
            say(b"establish a secure connection to it. To learn more about this situation and\n");
            say(b"how to fix it, please visit the webpage mentioned above.\n");
        }
    }
}
/// Where to read more, after an error in the options.
pub(crate) fn hint() {
    say(b"curl: try 'curl --help' or 'curl --manual' for more information\n");
}

#[test]
fn long_lines_break_at_spaces() {
    let text = "Invalid character is found in given range. A specified range MUST \
                have only digits in 'start'-'stop'. The server's response to this \
                request is uncertain.";
    assert_eq!(
        lines("Warning: ", text, 79),
        "Warning: Invalid character is found in given range. A specified range MUST \n\
         Warning: have only digits in 'start'-'stop'. The server's response to this \n\
         Warning: request is uncertain.\n"
    );
    assert_eq!(lines("- ", "abcdef gh", 6), "- abcd\n- ef \n- gh\n");
}
