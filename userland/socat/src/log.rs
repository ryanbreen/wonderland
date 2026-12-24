//! Diagnostics, from the DIAGNOSTICS and -l options of socat(1).
use std::{
    borrow::Cow,
    fs::File,
    io::{self, Write},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, PartialEq, PartialOrd)]
pub(super) enum Level {
    Debug,
    Info,
    Notice,
    Warning,
    Error,
}
pub(super) use Level::*;

/// Why socat stops: one message, and the exit status.
#[derive(Debug)]
pub(super) struct Failure {
    pub text: Vec<u8>,
    pub status: u8,
}
pub(super) type Result<T> = std::result::Result<T, Failure>;
pub(super) fn fail(text: impl Into<Vec<u8>>) -> Failure {
    Failure {
        text: text.into(),
        status: 1,
    }
}
impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        fail(bu_inet::reason(&error))
    }
}

/// Text from the command line or a socket, for the inside of a message.
pub(super) fn show(bytes: &[u8]) -> Cow<'_, str> {
    String::from_utf8_lossy(bytes)
}

pub(super) enum Target {
    Stderr,
    File(File),
    Syslog(u8),
}
pub(super) struct Log {
    pub threshold: Level,
    pub target: Target,
    /// The facility that -lm changes to when the transfer starts.
    pub later: Option<u8>,
    pub name: Vec<u8>,
    pub micros: bool,
    pub host: Option<Vec<u8>>,
    zone: Option<bu_time::Zone>,
}
impl Log {
    pub fn new() -> Self {
        Self {
            threshold: Warning,
            target: Target::Stderr,
            later: None,
            name: b"socat".to_vec(),
            micros: false,
            host: None,
            zone: None,
        }
    }
    /// The local date and time, with the microseconds.
    fn clock(&mut self) -> (String, String, u32) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let zone = self.zone.get_or_insert_with(|| {
            bu_time::Zone::load(std::env::var("TZ").ok().as_deref())
                .unwrap_or_else(|_| bu_time::Zone::utc())
        });
        let part = |form: &str| {
            bu_time::Timestamp::new(now.as_secs() as i64, 0)
                .and_then(|t| zone.format(t, form))
                .unwrap_or_default()
        };
        (part("%Y/%m/%d"), part("%H:%M:%S"), now.subsec_micros())
    }
    pub fn say(&mut self, level: Level, text: impl AsRef<[u8]>) {
        if level >= self.threshold {
            self.always(level, text);
        }
    }
    /// Log at any threshold, for what an option asks for.
    pub fn always(&mut self, level: Level, text: impl AsRef<[u8]>) {
        let mark = ["D", "I", "N", "W", "E"][level as usize];
        let text = text.as_ref();
        let id = std::process::id();
        if let Target::Syslog(facility) = self.target {
            let severity = [7, 6, 5, 4, 3][level as usize];
            let tag = [&self.name[..], format!("[{id}]").as_bytes()].concat();
            let body = [mark.as_bytes(), b" ", text].concat();
            let _ = bu_syslog::local(facility | severity, &tag, &body);
            return;
        }
        let (date, time, micros) = self.clock();
        let mut line = format!("{date} {time}").into_bytes();
        if self.micros {
            line.extend(format!(".{micros:06}").bytes());
        }
        line.push(b' ');
        if let Some(host) = &self.host {
            line.extend(host);
            line.push(b' ');
        }
        line.extend(&self.name);
        line.extend(format!("[{id}] {mark} ").bytes());
        line.extend(text);
        line.push(b'\n');
        // Nothing is left to tell about a diagnostic that cannot be written.
        let _ = match &mut self.target {
            Target::File(file) => file.write_all(&line),
            _ => io::stderr().write_all(&line),
        };
    }
    /// Change to the system log if -lm asks for that.
    pub fn settle(&mut self) {
        if let Some(facility) = self.later.take() {
            self.target = Target::Syslog(facility);
        }
    }
    /// The heading of a block that -v or -x shows. The fraction has nine
    /// digits, of which the last six are the microseconds.
    pub fn heading(&mut self, way: usize, size: usize, from: u64) -> Vec<u8> {
        let (date, time, micros) = self.clock();
        let to = (from + size as u64).wrapping_sub(1);
        format!(
            "{} {date} {time}.{micros:09}  length={size} from={from} to={to}\n",
            [">", "<"][way]
        )
        .into_bytes()
    }
}
