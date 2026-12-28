//! The files of access_log and error_log, and the lines in them.
use crate::{
    conf::Level,
    value::{Names, Value},
};
use bu_time::{Timestamp, Zone};
use std::{
    cell::{Cell, RefCell},
    fs::{File, OpenOptions},
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{fchown, OpenOptionsExt},
    },
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// A log file by its number. The first one is standard error.
pub type LogFile = usize;
pub const STDERR: LogFile = 0;

struct Entry {
    path: Vec<u8>,
    /// Nothing for standard error.
    file: Option<File>,
    /// What waits to be written, how much of it may, and until when.
    waiting: Vec<u8>,
    due: Option<Instant>,
}

/// The files that a configuration writes to, each opened once.
pub struct Files(RefCell<Vec<Entry>>);
impl Default for Files {
    fn default() -> Self {
        Self(RefCell::new(vec![Entry {
            path: Vec::new(),
            file: None,
            waiting: Vec::new(),
            due: None,
        }]))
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
        let mut files = self.0.borrow_mut();
        if let Some(known) = files.iter().skip(1).position(|entry| entry.path == path) {
            return known + 1;
        }
        files.push(Entry {
            path: path.into(),
            file: None,
            waiting: Vec::new(),
            due: None,
        });
        files.len() - 1
    }
    /// Open the files, again if they are open. Those that fail stay as they were. With an
    /// owner, the files become that user's, who can then open them alone.
    pub fn open(&self, owner: Option<u32>) -> Result<(), String> {
        self.flush(None);
        let mut result = Ok(());
        for entry in self.0.borrow_mut().iter_mut().skip(1) {
            match open(&entry.path) {
                Ok(file) => {
                    if let Some(uid) = owner {
                        let _ = fchown(&file, Some(uid), None);
                    }
                    entry.file = Some(file);
                }
                Err(error) => result = Err(failure("open()", &entry.path, &error)),
            }
        }
        result
    }
    /// Let standard error lead to a file, for a server that has left its terminal.
    pub fn take_errors(&self, file: LogFile) -> io::Result<()> {
        match &self.0.borrow()[file].file {
            Some(file) => bu_sys::launch::redirect(file, 2),
            None => Ok(()),
        }
    }
    /// Write a line, or keep it until there are `buffer` bytes, or for the time `flush`.
    pub fn append(&self, file: LogFile, line: &[u8], buffer: usize, flush: Option<Duration>) {
        let mut files = self.0.borrow_mut();
        let entry = &mut files[file];
        if buffer == 0 {
            entry.write(line);
            return;
        }
        if entry.waiting.len() + line.len() > buffer {
            entry.flush();
        }
        entry.waiting.extend(line);
        if entry.due.is_none() {
            entry.due = flush.map(|time| Instant::now() + time);
        }
        if entry.waiting.len() >= buffer {
            entry.flush();
        }
    }
    /// Write what waits, all of it or what is due.
    pub fn flush(&self, now: Option<Instant>) {
        for entry in self.0.borrow_mut().iter_mut() {
            if now.is_none_or(|now| entry.due.is_some_and(|due| due <= now)) {
                entry.flush();
            }
        }
    }
    /// When the next of them is due.
    pub fn due(&self) -> Option<Instant> {
        self.0.borrow().iter().filter_map(|entry| entry.due).min()
    }
}
impl Entry {
    fn write(&mut self, bytes: &[u8]) {
        // A disk that is full must not end the server, and it has nobody else to tell.
        let _ = match &mut self.file {
            Some(file) => file.write_all(bytes),
            None if self.path.is_empty() => io::stderr().write_all(bytes),
            None => Ok(()),
        };
    }
    fn flush(&mut self) {
        self.due = None;
        if !self.waiting.is_empty() {
            let waiting = std::mem::take(&mut self.waiting);
            self.write(&waiting);
        }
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
    /// For a header field, for the error log, for $time_local, and for $time_iso8601.
    pub header: String,
    pub error: String,
    pub local: String,
    pub iso: String,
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
            files.append(*file, line.as_bytes(), 0, None);
        }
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
