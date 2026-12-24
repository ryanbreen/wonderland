//! Write a log while its command runs.
use crate::{Entry, Event, Info, Names, Place, Stream};
use bu_flate::Format;
use bu_regex::Regex;
use bu_sys::Entry as Path;
use std::{
    fs::{File, Permissions},
    io::{self, Write},
    os::unix::fs::PermissionsExt,
    sync::{Mutex, MutexGuard},
    time::Instant,
};

/// What is kept back for the compression, unless each event goes out at once.
const BATCH: usize = 1 << 16;
/// The length of a line that is looked at for a question for a password.
const LINE: usize = 1024;

/// A log that is being written. The threads that copy the streams share it.
pub struct Tape {
    /// The ID for records, which sudoreplay(8) takes.
    pub id: Vec<u8>,
    streams: [bool; 5],
    /// Whether the command goes on without a log that cannot be written.
    lenient: bool,
    inner: Mutex<Inner>,
}
struct Inner {
    files: [Option<Log>; 5],
    timing: Log,
    last: Instant,
    size: (u16, u16),
    hidden: Option<Hidden>,
    failed: Option<String>,
    done: bool,
}

/// How a log is written.
pub struct Manner {
    pub streams: [bool; 5],
    pub compress: bool,
    pub flush: bool,
    pub lenient: bool,
    /// Which output asks for a password, if passwords stay out of the log.
    pub prompts: Option<Vec<Regex>>,
}

impl Tape {
    /// Make the directory and its files. The terminal's size comes from `info`.
    pub fn new(place: &Place, names: &Names, info: &Info, manner: Manner) -> Result<Self, String> {
        let home = place.make(names)?;
        let failed = |name: &str, e: io::Error| {
            let id = String::from_utf8_lossy(&home.id);
            format!("unable to create {id}/{name}: {}", bu_diag::file_error(&e))
        };
        let streams = Stream::ALL.map(Stream::name);
        for name in ["log", "log.json", "timing"].iter().chain(&streams) {
            // A log of the same name was here before.
            let entry = Path {
                parent: Some(&home.dir),
                name: std::path::Path::new(name),
            };
            match entry.remove(false) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(failed(name, e)),
                _ => {}
            }
        }
        for (name, text) in [("log", info.plain()), ("log.json", info.json())] {
            place
                .create(&home.dir, name)
                .and_then(|mut file| file.write_all(&text))
                .map_err(|e| failed(name, e))?;
        }
        let log = |name| {
            let file = place.create(&home.dir, name).map_err(|e| failed(name, e))?;
            Ok::<_, String>(Log {
                file,
                kept: Vec::new(),
                compress: manner.compress,
                flush: manner.flush,
                empty: true,
            })
        };
        let mut files = [const { None }; 5];
        for stream in Stream::ALL {
            if manner.streams[stream as usize] {
                files[stream as usize] = Some(log(stream.name())?);
            }
        }
        let hidden = manner.prompts.map(|prompts| Hidden {
            prompts,
            line: Vec::new(),
            on: false,
        });
        let inner = Inner {
            files,
            timing: log("timing")?,
            last: Instant::now(),
            size: (info.lines, info.columns),
            hidden,
            failed: None,
            done: false,
        };
        Ok(Self {
            streams: manner.streams,
            lenient: manner.lenient,
            inner: Mutex::new(inner),
            id: home.id,
        })
    }

    pub fn wants(&self, stream: Stream) -> bool {
        self.streams[stream as usize]
    }
    fn with(&self, act: impl FnOnce(&mut Inner) -> io::Result<()>) {
        let mut inner = self.lock();
        if inner.done || inner.failed.is_some() {
            return;
        }
        let done = act(&mut inner);
        inner.note_failure(done);
    }
    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A thread that ended in the middle of a write leaves a log that lacks
        // the end, as after any failure.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// What the command read or wrote.
    pub fn data(&self, stream: Stream, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.with(|inner| {
            if let Some(hidden) = &mut inner.hidden {
                match stream {
                    Stream::TtyOut => hidden.show(bytes)?,
                    Stream::TtyIn if hidden.on => {
                        let bytes = hidden.cover(bytes);
                        return inner.record(stream, &bytes);
                    }
                    _ => {}
                }
            }
            inner.record(stream, bytes)
        });
    }
    /// The size of the terminal, which may be the one from before.
    pub fn size(&self, lines: u16, columns: u16) {
        self.with(|inner| {
            if std::mem::replace(&mut inner.size, (lines, columns)) == (lines, columns) {
                return Ok(());
            }
            inner.note(Event::Size(lines, columns))
        });
    }
    /// The command was stopped or continued by the signal with this number.
    pub fn signal(&self, number: i32) {
        let Some(signal) = bu_sys::Signal::from_number(number) else {
            return;
        };
        let name = signal.name().trim_start_matches("SIG").to_owned();
        self.with(|inner| {
            inner.note(Event::Signal(name))?;
            // Whoever stopped it may never continue it.
            inner.flush()
        });
    }
    /// Why the log could not be written.
    pub fn failure(&self) -> Option<String> {
        self.lock().failed.clone()
    }
    /// Whether the command may go on.
    pub fn good(&self) -> bool {
        self.lenient || self.failure().is_none()
    }
    /// Write what is left, and mark the log as complete. One that could not be
    /// written gets the mark too, since nothing will follow. The answer is why
    /// that happened, the first time that this is called.
    pub fn finish(&self) -> Option<String> {
        let mut inner = self.lock();
        if std::mem::replace(&mut inner.done, true) {
            return None;
        }
        let written = match inner.failed {
            Some(_) => Ok(()),
            None => inner.flush(),
        };
        let mark = || {
            let timing = &inner.timing.file;
            let mode = timing.metadata()?.permissions().mode();
            timing.set_permissions(Permissions::from_mode(mode & 0o444))
        };
        let marked = mark();
        inner.note_failure(written.and(marked));
        inner.failed.clone()
    }
}

impl Inner {
    fn note_failure(&mut self, done: io::Result<()>) {
        if let Err(e) = done {
            let why = bu_diag::file_error(&e);
            self.failed = Some(format!("unable to write to I/O log file: {why}"));
        }
    }
    fn record(&mut self, stream: Stream, bytes: &[u8]) -> io::Result<()> {
        let Some(file) = &mut self.files[stream as usize] else {
            return Ok(());
        };
        // The bytes are there before the line that counts them.
        file.write(bytes)?;
        self.note(Event::Data(stream, bytes.len()))
    }
    fn note(&mut self, event: Event) -> io::Result<()> {
        let now = Instant::now();
        let after = now - std::mem::replace(&mut self.last, now);
        self.timing.write(Entry { after, event }.line().as_bytes())
    }
    fn flush(&mut self) -> io::Result<()> {
        for file in self.files.iter_mut().flatten() {
            file.flush()?;
        }
        self.timing.flush()
    }
}

struct Log {
    file: File,
    kept: Vec<u8>,
    compress: bool,
    flush: bool,
    empty: bool,
}
impl Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.kept.extend(bytes);
        if self.flush || self.kept.len() >= BATCH {
            self.flush()?;
        }
        Ok(())
    }
    /// Each batch is a gzip member of its own, so what is in the file can be read
    /// at any time.
    fn flush(&mut self) -> io::Result<()> {
        if self.kept.is_empty() && !(self.empty && self.compress) {
            return Ok(());
        }
        self.empty = false;
        let kept = std::mem::take(&mut self.kept);
        if !self.compress {
            return self.file.write_all(&kept);
        }
        let mut packed = Vec::new();
        bu_flate::encode(&mut &kept[..], &mut packed, Format::Gzip, 6, None, 0)?;
        self.file.write_all(&packed)
    }
}

/// Input that answers a question for a password.
struct Hidden {
    prompts: Vec<Regex>,
    /// The last line that the command wrote, without a line break yet.
    line: Vec<u8>,
    on: bool,
}
impl Hidden {
    /// A question counts anywhere in what came last, since a line break can
    /// follow it. One that came in parts counts on the last line.
    fn show(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.on && bytes.iter().all(|b| matches!(b, b'\r' | b'\n')) {
            return Ok(());
        }
        let end = bytes.iter().rposition(|b| matches!(b, b'\n'));
        if let Some(end) = end {
            self.line.clear();
            self.line.extend(&bytes[end + 1..]);
        } else {
            self.line.extend(bytes);
        }
        let more = self.line.len().saturating_sub(LINE);
        self.line.drain(..more);
        self.on = false;
        for prompt in &self.prompts {
            // A search that gives up says nothing, so the input stays out.
            for text in [&self.line[..], bytes] {
                self.on = self.on || prompt.is_match_bytes(text).unwrap_or(true);
            }
        }
        Ok(())
    }
    /// The input with a star for each character, up to the end of the line.
    fn cover(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = bytes.to_vec();
        for byte in &mut out {
            if matches!(byte, b'\r' | b'\n') {
                self.on = false;
                self.line.clear();
                break;
            }
            *byte = b'*';
        }
        out
    }
}

#[test]
fn passwords_get_stars() {
    let mut hidden = Hidden {
        prompts: ["[Pp]assword[: ]*", "PIN:"]
            .map(|text| Regex::new(text, Default::default()).unwrap())
            .into(),
        line: Vec::new(),
        on: false,
    };
    let mut on = |text: &[u8]| {
        hidden.show(text).unwrap();
        let on = hidden.on;
        // The answer ends with its line, and what comes after it can be read.
        assert_eq!(hidden.cover(b"ab\rc"), b"**\rc");
        on
    };
    assert!(on(b"x\r\nPassword: "));
    assert!(!on(b"pass"));
    assert!(on(b"pass\nPIN: "));
    assert!(on(b"Password: \r\nname: "));
    assert!(!on(b"\r\nname: "));
    // A question can come in two parts, and the echo of a character after it.
    hidden.show(b"pass").unwrap();
    hidden.show(b"word:").unwrap();
    hidden.show(b"*").unwrap();
    assert!(hidden.on);
    // Its line break can come later, but the one after the answer ends it.
    hidden.show(b"\r\n").unwrap();
    assert_eq!(hidden.cover(b"ab\r"), b"**\r");
    hidden.show(b"\r\n").unwrap();
    assert!(!hidden.on);
}
