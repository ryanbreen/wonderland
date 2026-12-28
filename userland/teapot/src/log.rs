//! The files of access_log and error_log, and the lines in them.
use crate::{
    conf::Level,
    recent::Recent,
    syslog::Remote,
    value::{Names, Value},
};
use bu_flate::GzipPacker;
use bu_time::{Timestamp, Zone};
use std::{
    cell::{Cell, RefCell},
    fs::{File, OpenOptions},
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{fchown, MetadataExt, OpenOptionsExt},
    },
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// A log file by its number. The first one is standard error.
pub type LogFile = usize;
pub const STDERR: LogFile = 0;

struct Entry {
    /// The path of a file, which is empty for all others.
    path: Vec<u8>,
    to: Target,
    held: Option<Held>,
    /// What waits to be written, and until when.
    waiting: Vec<u8>,
    due: Option<Instant>,
}
/// Where the lines go.
enum Target {
    Errors,
    /// A file, once it is open.
    File(Option<File>),
    Syslog(Box<Remote>),
    Memory(Ring),
}
/// How long the lines for a file wait: until there are so many bytes, and for this time. They are
/// packed at a level of gzip, if there is one.
#[derive(Clone, PartialEq)]
pub struct Held {
    pub size: usize,
    pub flush: Option<Duration>,
    pub level: Option<u8>,
}
/// The last messages, in memory. Whoever looks at the process with a debugger finds them there.
struct Ring {
    bytes: Vec<u8>,
    at: usize,
}
impl Ring {
    fn write(&mut self, line: &[u8]) {
        // What is longer than the memory leaves its end there.
        let line = &line[line.len().saturating_sub(self.bytes.len())..];
        let first = line.len().min(self.bytes.len() - self.at);
        self.bytes[self.at..][..first].copy_from_slice(&line[..first]);
        self.bytes[..line.len() - first].copy_from_slice(&line[first..]);
        self.at = (self.at + line.len()) % self.bytes.len();
    }
}

/// The files that a configuration writes to, each opened once.
pub struct Files {
    list: RefCell<Vec<Entry>>,
    /// What went wrong with syslog, for the log of errors.
    said: RefCell<Vec<(Level, String)>>,
    /// How often they were opened.
    pub turn: Cell<u64>,
}
impl Default for Files {
    fn default() -> Self {
        Self {
            list: RefCell::new(vec![Entry::new(Target::Errors)]),
            said: RefCell::default(),
            turn: Cell::new(0),
        }
    }
}

/// open() failed, with the number of the error ahead of its text, as every message has it.
pub fn failure(call: &str, path: &[u8], error: &io::Error) -> String {
    format!("{call} \"{}\" failed ({})", shown(path), cause(error))
}
/// Text from outside as it stands between the quotes of a message. It cannot end them, so that
/// no client writes parts of a line. `report` takes care of control characters.
pub fn shown(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.replace('\\', "\\x5C").replace('"', "\\x22")
}
pub fn cause(error: &io::Error) -> String {
    match error.raw_os_error() {
        Some(number) => format!("{number}: {}", bu_diag::file_error(error)),
        None => error.to_string(),
    }
}

/// The mode of a new file. A server in the background has no umask that would take rights away,
/// and one in the foreground has that of whoever started it.
pub const MODE: u32 = 0o644;
pub fn open(path: &[u8]) -> io::Result<File> {
    OpenOptions::new()
        .append(true)
        .create(true)
        .mode(MODE)
        .open(Path::new(std::ffi::OsStr::from_bytes(path)))
}

impl Files {
    /// The number of a path, whose file is not open yet.
    pub fn add(&self, path: &[u8]) -> LogFile {
        let mut files = self.list.borrow_mut();
        if let Some(known) = files.iter().skip(1).position(|entry| entry.path == path) {
            return known + 1;
        }
        files.push(Entry {
            path: path.into(),
            ..Entry::new(Target::File(None))
        });
        files.len() - 1
    }
    fn push(&self, to: Target) -> LogFile {
        let mut files = self.list.borrow_mut();
        files.push(Entry::new(to));
        files.len() - 1
    }
    pub fn add_syslog(&self, to: Remote) -> LogFile {
        self.push(Target::Syslog(Box::new(to)))
    }
    pub fn add_memory(&self, size: usize) -> LogFile {
        self.push(Target::Memory(Ring {
            bytes: vec![0; size],
            at: 0,
        }))
    }
    /// Let the lines for a file wait. All directives that name it have to agree on that.
    pub fn hold(&self, file: LogFile, held: Held) -> Result<(), ()> {
        let known = &mut self.list.borrow_mut()[file].held;
        match known.get_or_insert_with(|| held.clone()) == &held {
            true => Ok(()),
            false => Err(()),
        }
    }
    /// Open the files, again if they are open. Those that fail stay as they were. With an
    /// owner, the files become that user's, who can then open them alone.
    pub fn open(&self, owner: Option<u32>) -> Result<(), String> {
        self.flush(None);
        self.turn.set(self.turn.get() + 1);
        let mut result = Ok(());
        for entry in self.list.borrow_mut().iter_mut() {
            let Target::File(own) = &mut entry.to else {
                continue;
            };
            match open(&entry.path) {
                Ok(file) => {
                    if let Some(uid) = owner {
                        let _ = fchown(&file, Some(uid), None);
                    }
                    *own = Some(file);
                }
                Err(error) => result = Err(failure("open()", &entry.path, &error)),
            }
        }
        result
    }
    /// Let standard error lead to a file, for a server that has left its terminal.
    pub fn take_errors(&self, file: LogFile) -> io::Result<()> {
        match &self.list.borrow()[file].to {
            Target::File(Some(file)) => bu_sys::launch::redirect(file, 2),
            _ => Ok(()),
        }
    }
    /// Write a line, or let it wait with others. Messages have a level.
    pub fn append(&self, clock: &Clock, file: LogFile, level: Option<Level>, line: &[u8]) {
        let mut files = self.list.borrow_mut();
        let entry = &mut files[file];
        if let Target::Syslog(remote) = &mut entry.to {
            if let Err(trouble) = remote.send(level, &clock.now().syslog, line) {
                self.said.borrow_mut().push(trouble);
            }
            return;
        }
        let Some(held) = &entry.held else {
            entry.write(line);
            return;
        };
        let (size, flush) = (held.size, held.flush);
        if entry.waiting.len() + line.len() > size {
            entry.flush();
        }
        entry.waiting.extend(line);
        if entry.due.is_none() {
            entry.due = flush.map(|time| Instant::now() + time);
        }
        if entry.waiting.len() >= size {
            entry.flush();
        }
    }
    /// Tell the log of errors what went wrong with syslog.
    pub fn say(&self, clock: &Clock, logs: &[(LogFile, Level)]) {
        for (level, text) in self.said.take() {
            report(self, clock, logs, level, None, &text);
        }
    }
    /// Write what waits, all of it or what is due.
    pub fn flush(&self, now: Option<Instant>) {
        for entry in self.list.borrow_mut().iter_mut() {
            if now.is_none_or(|now| entry.due.is_some_and(|due| due <= now)) {
                entry.flush();
            }
        }
    }
    /// When the next of them is due.
    pub fn due(&self) -> Option<Instant> {
        self.list
            .borrow()
            .iter()
            .filter_map(|entry| entry.due)
            .min()
    }
}
impl Entry {
    fn new(to: Target) -> Self {
        Self {
            path: Vec::new(),
            to,
            held: None,
            waiting: Vec::new(),
            due: None,
        }
    }
    fn write(&mut self, bytes: &[u8]) {
        // A disk that is full must not end the server, and it has nobody else to tell.
        let _ = match &mut self.to {
            Target::Errors => io::stderr().write_all(bytes),
            Target::File(Some(file)) => file.write_all(bytes),
            Target::File(None) | Target::Syslog(_) => Ok(()),
            Target::Memory(ring) => {
                ring.write(bytes);
                Ok(())
            }
        };
    }
    fn flush(&mut self) {
        self.due = None;
        if self.waiting.is_empty() {
            return;
        }
        let mut waiting = std::mem::take(&mut self.waiting);
        // Each part is a file of gzip by itself, so that a crash spoils none that was written.
        if let Some(level) = self.held.as_ref().and_then(|held| held.level) {
            match GzipPacker::new(level).pack(&waiting, true) {
                Ok(packed) => waiting = packed,
                Err(_) => return,
            }
        }
        self.write(&waiting);
    }
}

/// The forms of the present second, made once for each.
pub struct Clock {
    zone: Zone,
    second: Cell<i64>,
    forms: RefCell<Forms>,
}
#[derive(Default, Clone)]
pub struct Forms {
    /// For a header field, for the error log, for $time_local, for $time_iso8601, and for syslog.
    pub header: String,
    pub error: String,
    pub local: String,
    pub iso: String,
    pub syslog: String,
}
pub fn since_epoch() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}
impl Clock {
    pub fn new(zone: Zone) -> Self {
        Self {
            zone,
            second: Cell::new(i64::MIN),
            forms: RefCell::default(),
        }
    }
    pub fn now(&self) -> std::cell::Ref<'_, Forms> {
        let second = since_epoch().as_secs() as i64;
        if self.second.replace(second) != second {
            let form = |format| self.local(second, format);
            *self.forms.borrow_mut() = Forms {
                header: bu_http::date::format(second),
                error: form("%Y/%m/%d %H:%M:%S"),
                local: form("%d/%b/%Y:%H:%M:%S %z"),
                iso: form("%Y-%m-%dT%H:%M:%S%:z"),
                syslog: form("%b %e %T"),
            };
        }
        self.forms.borrow()
    }
    /// A time as strftime(3) has it, in the zone of the server or in that of Greenwich.
    pub fn shape(&self, second: i64, form: &[u8], is_local: bool) -> Vec<u8> {
        let shape = |zone: &Zone| {
            let time = Timestamp::new(second, 0)?;
            zone.strftime(time, form, &bu_nls::times::C)
        };
        let shaped = match is_local {
            true => shape(&self.zone),
            false => Zone::posix("GMT0").and_then(|zone| shape(&zone)),
        };
        shaped.unwrap_or_default()
    }
    /// A time in the zone of the server.
    pub fn local(&self, second: i64, format: &str) -> String {
        Timestamp::new(second, 0)
            .and_then(|time| self.zone.format(time, format))
            .unwrap_or_default()
    }
}

/// Write a message to the error logs that want its level.
pub fn report(
    files: &Files,
    clock: &Clock,
    logs: &[(LogFile, Level)],
    level: Level,
    connection: Option<u64>,
    text: &str,
) {
    if !logs.iter().any(|(_, least)| level <= *least) {
        return;
    }
    let pid = std::process::id();
    let connection = connection.map_or(String::new(), |number| format!("*{number} "));
    let time = clock.now().error.clone();
    // A name or a line from a client writes no line of its own.
    let clean = |byte: char| if byte.is_control() { '?' } else { byte };
    let text: String = text.chars().map(clean).collect();
    let line = format!(
        "{time} [{}] {pid}#{pid}: {connection}{text}\n",
        level.name()
    );
    for (file, least) in logs {
        if level <= *least {
            files.append(clock, *file, Some(level), line.as_bytes());
        }
    }
    // One of these can lose its way as well, and has nothing to say the second time.
    files.say(clock, logs);
}

/// How open_log_file_cache keeps the files of logs whose paths have variables.
pub struct Cache {
    pub valid: Duration,
    pub least: u64,
    pub files: RefCell<Recent<Kept>>,
}
pub struct Kept {
    /// Nothing while it was not used often enough.
    file: Option<File>,
    uses: u64,
    /// When it was seen at its place, and how often all logs were opened by then.
    seen: Instant,
    turn: u64,
}
impl Cache {
    /// Write a line to a file. TURN is how often all logs were opened until now.
    pub fn append(&self, path: &[u8], line: &[u8], turn: u64) -> io::Result<()> {
        let now = Instant::now();
        let mut files = self.files.borrow_mut();
        let mut kept = files.take(path, now).unwrap_or(Kept {
            file: None,
            uses: 0,
            seen: now,
            turn,
        });
        kept.uses += 1;
        if now.duration_since(kept.seen) >= self.valid || kept.turn != turn {
            let is_there = |file: &File| {
                let place = std::fs::metadata(Path::new(std::ffi::OsStr::from_bytes(path)));
                let ids = |found: std::fs::Metadata| (found.dev(), found.ino());
                Ok::<_, io::Error>(ids(place?) == ids(file.metadata()?))
            };
            kept.file.take_if(|file| !is_there(file).unwrap_or(false));
            (kept.seen, kept.turn) = (now, turn);
        }
        let mut file = match kept.file.take() {
            Some(file) => file,
            None => open(path)?,
        };
        file.write_all(line)?;
        kept.file = Some(file).filter(|_| kept.uses >= self.least);
        files.put(path, kept, now);
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Escape {
    Default,
    Json,
    Nothing,
}
pub struct Format {
    pub name: Vec<u8>,
    pub escape: Escape,
    pub value: Value,
}
impl Format {
    /// The format that is there without a log_format of its own.
    pub fn combined(names: &mut Names) -> Self {
        let text = "$remote_addr - $remote_user [$time_local] \"$request\" $status \
                    $body_bytes_sent \"$http_referer\" \"$http_user_agent\"";
        Self {
            name: b"combined".to_vec(),
            escape: Escape::Default,
            value: Value::parse(text.as_bytes(), names).unwrap_or_default(),
        }
    }
}

/// Put the value of a variable in a line. A missing one is a dash in the default form.
pub fn escape(way: Escape, value: Option<&[u8]>, line: &mut Vec<u8>) {
    match way {
        Escape::Nothing => line.extend(value.unwrap_or_default()),
        Escape::Default => {
            let Some(value) = value else {
                line.push(b'-');
                return;
            };
            let is_special = |byte: &u8| matches!(byte, b'"' | b'\\' | 0..=0x1f | 0x7f..);
            let mut rest = value;
            while let Some(at) = rest.iter().position(is_special) {
                line.extend(&rest[..at]);
                line.extend(format!("\\x{:02X}", rest[at]).as_bytes());
                rest = &rest[at + 1..];
            }
            line.extend(rest);
        }
        Escape::Json => {
            for &byte in value.unwrap_or_default() {
                match byte {
                    b'"' | b'\\' => line.extend([b'\\', byte]),
                    b'\n' => line.extend(b"\\n"),
                    b'\r' => line.extend(b"\\r"),
                    b'\t' => line.extend(b"\\t"),
                    8 => line.extend(b"\\b"),
                    0xc => line.extend(b"\\f"),
                    0..=0x1f => line.extend(format!("\\u{byte:04X}").as_bytes()),
                    _ => line.push(byte),
                }
            }
        }
    }
}

#[test]
fn text_of_a_client_stays_between_its_quotes() {
    assert_eq!(
        shown("/é\", host: \"b\\".as_bytes()),
        r"/é\x22, host: \x22b\x5C"
    );
}

#[test]
fn memory_has_the_last_messages() {
    let mut ring = Ring {
        bytes: vec![b'.'; 8],
        at: 0,
    };
    let mut after = |line: &[u8]| {
        ring.write(line);
        String::from_utf8_lossy(&ring.bytes).into_owned()
    };
    assert_eq!(after(b"abcde"), "abcde...");
    assert_eq!(after(b"fghij"), "ijcdefgh");
    assert_eq!(after(b"0123456789"), "89234567");
}
