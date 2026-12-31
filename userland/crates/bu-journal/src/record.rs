//! The files of the journal, which syslogd writes and journalctl(1) reads: /var/log/journal has a file for each few
//! megabytes, whose name is the number of the first entry in it. Syslogd makes a file once, with a name that is new,
//! and never writes to it again after it made the next one. It also begins a file when it starts, so all entries of a
//! file are of one start of the system. An entry is a line with these fields, and - for one that is not known:
//!
//!   NUMBER BOOT SINCE TIME PRIORITY PID UID SERVICE HOST TAG TAGPID TEXT
//!
//! The number goes up by one from entry to entry, over all files. SINCE counts microseconds from the start of the
//! system, and TIME from 1970. PID, UID, and SERVICE are the sender's as the kernel and init know it, and TAG and
//! TAGPID are what the text says of itself.
use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    str::FromStr,
};

pub const FOLDER: &str = "/var/log/journal";
const NAME: &str = "messages-";
const DIGITS: usize = 20;

/// An entry as a line has it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Record<'a> {
    pub number: u64,
    pub boot: Option<&'a str>,
    pub since: Option<i64>,
    pub at: Option<i64>,
    pub priority: Option<u8>,
    pub pid: Option<u32>,
    pub uid: Option<u32>,
    pub service: Option<&'a str>,
    pub host: &'a [u8],
    pub tag: &'a [u8],
    pub tag_pid: Option<u32>,
    pub text: &'a [u8],
}

/// Whether the bytes can be one field.
fn word(bytes: &[u8]) -> bool {
    !bytes.is_empty() && bytes != b"-" && !bytes.iter().any(|&b| b <= b' ')
}

impl<'a> Record<'a> {
    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(self.number.to_string().as_bytes());
        let mut add = |field: &[u8]| {
            out.push(b' ');
            out.extend_from_slice(if word(field) { field } else { b"-" });
        };
        let text = |number: Option<String>| number.unwrap_or_default().into_bytes();
        add(self.boot.unwrap_or("").as_bytes());
        add(&text(self.since.map(|n| n.to_string())));
        add(&text(self.at.map(|n| n.to_string())));
        add(&text(self.priority.map(|n| n.to_string())));
        add(&text(self.pid.map(|n| n.to_string())));
        add(&text(self.uid.map(|n| n.to_string())));
        add(self.service.unwrap_or("").as_bytes());
        add(self.host);
        add(self.tag);
        add(&text(self.tag_pid.map(|n| n.to_string())));
        out.push(b' ');
        out.extend(self.text.iter().map(|&b| if b == b'\n' { b' ' } else { b }));
        out.push(b'\n');
    }

    /// A line without its end. None is no entry.
    pub fn decode(line: &'a [u8]) -> Option<Self> {
        fn number<T: FromStr>(field: &str) -> Option<Option<T>> {
            match field {
                "-" => Some(None),
                _ => field.parse().ok().map(Some),
            }
        }
        let mut fields = line.splitn(12, |&b| b == b' ');
        let mut next = || std::str::from_utf8(fields.next()?).ok();
        let known = |field: &'a str| Some(field).filter(|field| *field != "-");
        let mut record = Self {
            number: next()?.parse().ok()?,
            boot: known(next()?),
            since: number(next()?)?,
            at: number(next()?)?,
            priority: number(next()?)?.filter(|&p| p < 192),
            pid: number(next()?)?,
            uid: number(next()?)?,
            service: known(next()?),
            ..Self::default()
        };
        let mut next = || {
            fields
                .next()
                .map(|field| if field == b"-" { b"" } else { field })
        };
        (record.host, record.tag) = (next()?, next()?);
        record.tag_pid = number(std::str::from_utf8(fields.next()?).ok()?)?;
        record.text = fields.next()?;
        Some(record)
    }
}

/// NAME[PID]: TEXT, as a message to syslogd has it. Without a name all of it is the text.
pub fn parts(body: &[u8]) -> (&[u8], Option<u32>, &[u8]) {
    let found = crate::line::sender(body, b":").filter(|(tag, ..)| word(tag));
    let (tag, pid, text) = found.unwrap_or((b"", None, body));
    (
        tag,
        pid,
        if tag.is_empty() {
            text
        } else {
            text.strip_prefix(b" ").unwrap_or(text)
        },
    )
}

fn first(name: &str) -> Option<u64> {
    let digits = name.strip_prefix(NAME)?;
    let good = digits.len() == DIGITS && digits.bytes().all(|b| b.is_ascii_digit());
    good.then(|| digits.parse().ok()).flatten()
}

pub fn path(folder: &Path, first: u64) -> PathBuf {
    folder.join(format!("{NAME}{first:0DIGITS$}"))
}

/// The files of a folder by their first numbers, the oldest first.
pub fn files(folder: &Path) -> io::Result<Vec<u64>> {
    let names: io::Result<Vec<_>> = fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect();
    Ok(numbers(&names?))
}

/// The first numbers of those that are files of the journal, the lowest first.
pub fn numbers(names: &[OsString]) -> Vec<u64> {
    let names = names.iter().filter_map(|name| name.to_str());
    let mut found: Vec<_> = names.filter_map(first).collect();
    found.sort_unstable();
    found
}

/// The identity of this start of the system: init's, or the kernel's in the same form if init could not write its own.
pub fn boot(root: &Path) -> Option<String> {
    let read = |path: &str| {
        fs::read_to_string(root.join(path))
            .ok()
            .map(|text| text.trim().to_owned())
    };
    let own = read("run/breenix/boot-id").filter(|id| crate::line::is_id(id));
    own.or_else(|| {
        let id = read("proc/sys/kernel/random/boot_id")?.replace('-', "");
        let good = id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit());
        good.then(|| format!("{}-{}-{}", &id[..8], &id[8..20], &id[20..]))
    })
}
