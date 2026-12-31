//! What a program tells: its results, the lines for a person, and the status lines for another
//! program. What comes from a key or a message is data, so nothing in it can end a line, or move
//! the cursor of a terminal.
use bu_time::{Timestamp, Zone};
use std::{
    cell::{Cell, OnceCell, RefCell},
    fmt::Display,
    fs::File,
    io::{self, Write},
    sync::OnceLock,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// Why something was not done, with the number that a status line gives for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub text: String,
    pub code: u32,
}
/// Where the numbers of errors from the program itself begin.
const OWN: u32 = 2 << 24;
impl Failure {
    pub fn new(text: impl Into<String>, code: u32) -> Self {
        let text = text.into();
        Self { text, code }
    }
    pub fn general() -> Self {
        Self::new("General error", OWN + 1)
    }
    pub fn no_key() -> Self {
        Self::new("No public key", 9)
    }
    pub fn unexpected() -> Self {
        Self::new("Unexpected error", 38)
    }
    pub fn bad_data() -> Self {
        Self::new("Bad data", 89)
    }
    pub fn invalid_packet() -> Self {
        Self::new("Invalid packet", 14)
    }
    pub fn armor() -> Self {
        Self::new("Invalid armor", 30)
    }
    /// The input ended where nothing was expected to.
    pub fn end() -> Self {
        Self::new("Unknown system error", u32::MAX)
    }
}
impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        // A reader below may have a failure of its own to tell.
        if let Some(own) = e.get_ref().and_then(|own| own.downcast_ref::<Told>()) {
            return own.0.clone();
        }
        let number = match e.kind() {
            io::ErrorKind::NotFound => 81,
            io::ErrorKind::PermissionDenied => 1,
            io::ErrorKind::AlreadyExists => 35,
            io::ErrorKind::IsADirectory => 59,
            io::ErrorKind::UnexpectedEof => return Self::new("Unexpected end of file", OWN + 1),
            _ => return Self::new(bu_diag::file_error(&e), OWN + 1),
        };
        Self::new(bu_diag::file_error(&e), OWN + (1 << 15) + number)
    }
}
/// A failure on its way through a reader.
#[derive(Debug)]
struct Told(Failure);
impl Display for Told {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.text)
    }
}
impl std::error::Error for Told {}
impl From<Failure> for io::Error {
    fn from(own: Failure) -> Self {
        Self::other(Told(own))
    }
}
pub type Result<T> = std::result::Result<T, Failure>;

/// Text as a terminal can have it: what is no character is shown by its number.
pub fn shown(raw: &[u8]) -> String {
    written(raw, None)
}
/// The same between the colons of a listing.
pub fn between(raw: &[u8]) -> String {
    written(raw, Some(':'))
}
fn written(raw: &[u8], colon: Option<char>) -> String {
    let mut out = String::with_capacity(raw.len());
    let hex = |out: &mut String, bytes: &[u8]| {
        for b in bytes {
            out.push_str(&format!("\\x{b:02x}"));
        }
    };
    let mut rest = raw;
    while !rest.is_empty() {
        let (good, bad) = match std::str::from_utf8(rest) {
            Ok(own) => (own, &[][..]),
            Err(e) => {
                let (good, after) = rest.split_at(e.valid_up_to());
                // A sequence that is cut short takes what stands in its way along.
                let size = match after[0] {
                    0xc2..=0xdf => 2,
                    0xe0..=0xef => 3,
                    0xf0..=0xf7 => 4,
                    0xf8..=0xfb => 5,
                    0xfc | 0xfd => 6,
                    _ => 1,
                };
                let continued = after[1..].iter().take(size - 1);
                let continued = continued.take_while(|b| **b & 0xc0 == 0x80).count();
                let size = (1 + continued + usize::from(1 + continued < size)).min(after.len());
                (std::str::from_utf8(good).unwrap_or(""), &after[..size])
            }
        };
        rest = &rest[good.len() + bad.len()..];
        for c in good.chars() {
            match c {
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\x0c' => out.push_str("\\f"),
                '\x0b' => out.push_str("\\v"),
                '\x08' => out.push_str("\\b"),
                '\0' => out.push_str("\\0"),
                '\\' if colon.is_some() => out.push_str("\\x5c"),
                c if Some(c) == colon => out.push_str("\\x3a"),
                // One of the latter would show the rest of the line backward.
                c if c.is_control()
                    || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') =>
                {
                    hex(&mut out, c.to_string().as_bytes())
                }
                c => out.push(c),
            }
        }
        hex(&mut out, bad);
    }
    out
}
/// A name within a line of the log, where a backslash counts for itself.
pub fn quoted(raw: &[u8]) -> String {
    shown(raw).replace('\\', "\\\\")
}
/// Bytes in a status line, `plus` for the ones that have a space as `+` or `%20`.
pub fn percent(raw: &[u8], space: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    for b in raw {
        match b {
            b' ' => out.extend(space.as_bytes()),
            0..=31 | 127 | b'%' => out.extend(format!("%{b:02X}").bytes()),
            b => out.push(*b),
        }
    }
    out
}
pub fn hex(raw: &[u8]) -> String {
    raw.iter().map(|b| format!("{b:02X}")).collect()
}
/// The number that hexadecimal digits give, each of them.
pub fn unhex(text: &[u8]) -> Option<Vec<u8>> {
    let digit = |b: &u8| (*b as char).to_digit(16).map(|own| own as u8);
    // It can be a secret, so nothing of it stays in a buffer that was too small.
    let mut out = Vec::with_capacity(text.len().div_ceil(2));
    for own in text.chunks(2) {
        out.push(digit(own.first()?)? << 4 | digit(own.get(1)?)?);
    }
    Some(out)
}
/// A time that stands for the one of the system, and since when, unless it stands still.
static FAKE: OnceLock<(u64, Option<Instant>)> = OnceLock::new();
pub fn set_now(time: u64, stands: bool) {
    let _ = FAKE.set((time, (!stands).then(Instant::now)));
}
/// Seconds since 1970.
pub fn now() -> u64 {
    if let Some((time, since)) = FAKE.get() {
        return time + since.map_or(0, |own| own.elapsed().as_secs());
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |own| own.as_secs())
}
/// The seconds of a day like 20240105 and a clock like 101640 in universal time.
pub fn seconds(day: &str, clock: &str) -> Option<u64> {
    let part = |own: &str, at: std::ops::Range<usize>| own.get(at)?.parse::<u64>().ok();
    let (year, month, day) = (part(day, 0..4)?, part(day, 4..6)?, part(day, 6..8)?);
    let (hour, minute, second) = (part(clock, 0..2)?, part(clock, 2..4)?, part(clock, 4..6)?);
    if year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    // Years that begin in March have their odd day at the end.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let days = year * 365 + year / 4 - year / 100 + year / 400 + (month * 153 + 2) / 5 + day - 1;
    Some((days - 719_468) * 86400 + hour * 3600 + minute * 60 + second)
}

/// Where everything goes that the program says, and whether anything went wrong on the way.
pub struct Console {
    pub name: &'static str,
    status: RefCell<Option<File>>,
    log: RefCell<Option<(File, bool)>>,
    out: RefCell<Vec<u8>>,
    lost: Cell<bool>,
    silent: Cell<bool>,
    pub quiet: Cell<bool>,
    pub verbose: Cell<u8>,
    pub batch: Cell<bool>,
    /// Something was not done, or not understood: the program ends with 2.
    failed: Cell<bool>,
    /// A signature is bad: it ends with 1.
    bad: Cell<bool>,
    zone: OnceCell<Zone>,
    /// The notes that are only made once.
    once: RefCell<Vec<String>>,
    /// What waits until something is known to be so, and the number of what it claims.
    held: RefCell<Option<Vec<(Option<usize>, Held)>>>,
    claim: Cell<Option<usize>>,
}
enum Held {
    Out(Vec<u8>),
    Status(Vec<u8>),
    Plain(String),
}
impl Console {
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            status: RefCell::new(None),
            log: RefCell::new(None),
            out: RefCell::new(Vec::new()),
            lost: Cell::new(false),
            silent: Cell::new(false),
            quiet: Cell::new(false),
            verbose: Cell::new(0),
            batch: Cell::new(false),
            failed: Cell::new(false),
            bad: Cell::new(false),
            zone: OnceCell::new(),
            once: RefCell::new(Vec::new()),
            held: RefCell::new(None),
            claim: Cell::new(None),
        }
    }
    pub fn set_status(&self, to: File) {
        self.status.replace(Some(to));
    }
    /// `dated` for a file, whose lines have the time and the process in front.
    pub fn set_log(&self, to: File, dated: bool) {
        self.log.replace(Some((to, dated)));
    }
    /// One that says nothing, for a second look.
    pub fn silent() -> Self {
        let own = Self::new("");
        own.silent.set(true);
        own
    }
    pub fn has_status(&self) -> bool {
        self.status.borrow().is_some()
    }
    /// Say nothing from now on until it is released.
    pub fn hold(&self) {
        let mut held = self.held.borrow_mut();
        held.get_or_insert_default();
    }
    /// What comes now claims that this is so.
    pub fn claim(&self, what: Option<usize>) {
        self.claim.set(what);
    }
    /// Keep something until later, or give it back where nothing has to wait.
    fn kept(&self, own: Held) -> Option<Held> {
        match &mut *self.held.borrow_mut() {
            Some(held) => {
                held.push((self.claim.get(), own));
                None
            }
            None => Some(own),
        }
    }
    /// Say all that waited, but nothing that claims what is not so.
    pub fn release(&self, is_so: impl Fn(usize) -> bool) {
        self.flush();
        self.claim.set(None);
        for (claim, own) in self.held.take().unwrap_or_default() {
            if !claim.is_none_or(&is_so) {
                continue;
            }
            match own {
                Held::Out(own) => self.out(own),
                Held::Status(own) => self.status(own),
                Held::Plain(own) => self.plain(own),
            }
        }
    }
    /// Results, for standard output.
    pub fn out(&self, text: impl AsRef<[u8]>) {
        let mut out = self.out.borrow_mut();
        out.extend(text.as_ref());
        if out.len() >= 1 << 16 {
            drop(out);
            self.flush();
        }
    }
    pub fn line(&self, text: impl AsRef<[u8]>) {
        self.out.borrow_mut().extend(text.as_ref());
        self.out("\n");
    }
    pub fn flush(&self) {
        let out = self.out.take();
        if out.is_empty() || self.lost.get() {
            return;
        }
        let Some(Held::Out(out)) = self.kept(Held::Out(out)) else {
            return;
        };
        let mut to = bu_sys::Stdout;
        if let Err(e) = to.write_all(&out).and_then(|()| to.flush()) {
            self.lost.set(true);
            self.error(format!(
                "[stdout]: write error: {}",
                bu_diag::file_error(&e)
            ));
        }
    }
    /// Whether standard output takes nothing more.
    pub fn is_lost(&self) -> bool {
        self.lost.get()
    }
    /// A status line, whose words are safe already. No command tells a script of an error and ends
    /// well: this is where that is seen to. Only a passphrase may be missing or wrong without harm,
    /// as something else can open the message.
    pub fn status(&self, text: impl AsRef<[u8]>) {
        self.flush();
        let Some(Held::Status(text)) = self.kept(Held::Status(text.as_ref().to_vec())) else {
            return;
        };
        let harmless = [
            &b"ERROR get_passphrase "[..],
            b"ERROR symkey_decrypt.maybe_error ",
        ];
        if text.starts_with(b"ERROR ") && !harmless.iter().any(|own| text.starts_with(own)) {
            self.set_failed();
        }
        if let Some(to) = &mut *self.status.borrow_mut() {
            let mut line = b"[GNUPG:] ".to_vec();
            line.extend(text);
            line.push(b'\n');
            let _ = to.write_all(&line);
        }
    }
    /// A status line with something that is not: `text`, a space, and the bytes in their safe form.
    pub fn status_of(&self, text: impl AsRef<[u8]>, raw: &[u8]) {
        let safe = percent(raw, " ");
        self.status([text.as_ref(), b" ", &safe].concat());
    }
    /// Lines for a person, as they are.
    pub fn plain(&self, text: impl Display) {
        if self.silent.get() {
            return;
        }
        self.flush();
        let Some(Held::Plain(text)) = self.kept(Held::Plain(text.to_string())) else {
            return;
        };
        match &mut *self.log.borrow_mut() {
            Some((to, _)) => drop(writeln!(to, "{text}")),
            None => bu_sys::eprintln!("{text}"),
        }
    }
    /// A line for a person, with the name of the program.
    pub fn log(&self, text: impl Display) {
        let front = match &*self.log.borrow() {
            Some((_, true)) => {
                let now = self.time(now(), "%Y-%m-%d %H:%M:%S");
                format!("{now} {}[{}]", self.name, std::process::id())
            }
            _ => format!("{}:", self.name),
        };
        self.plain(format_args!("{front} {text}"));
    }
    /// The same without the option that asks for quiet.
    pub fn info(&self, text: impl Display) {
        if !self.quiet.get() {
            self.log(text);
        }
    }
    pub fn verbose(&self, text: impl Display) {
        if self.verbose.get() > 0 {
            self.log(text);
        }
    }
    /// Something that makes the program end with 2.
    pub fn error(&self, text: impl Display) {
        self.failed.set(true);
        self.log(text);
    }
    pub fn once(&self, text: &str) {
        let mut once = self.once.borrow_mut();
        if !once.iter().any(|own| own == text) {
            once.push(text.to_owned());
            drop(once);
            self.info(text);
        }
    }
    pub fn set_failed(&self) {
        self.failed.set(true);
    }
    pub fn set_bad(&self) {
        self.bad.set(true);
    }
    pub fn is_failed(&self) -> bool {
        self.failed.get()
    }
    pub fn is_bad(&self) -> bool {
        self.bad.get()
    }
    /// How the program ends.
    pub fn code(&self) -> u8 {
        self.flush();
        match (self.failed.get(), self.bad.get()) {
            (true, _) => 2,
            (_, bad) => bad.into(),
        }
    }
    /// A time where the person is.
    pub fn time(&self, seconds: u64, format: &str) -> String {
        let zone = self.zone.get_or_init(|| {
            let tz = std::env::var("TZ").ok();
            Zone::load(tz.as_deref()).unwrap_or_else(|_| Zone::utc())
        });
        let told = i64::try_from(seconds).ok();
        let told = told.and_then(|own| Timestamp::new(own, 0).ok());
        let told = told.and_then(|own| zone.format(own, format).ok());
        told.unwrap_or_else(|| "????-??-??".into())
    }
    pub fn long_time(&self, seconds: u64) -> String {
        self.time(seconds, "%a %b %e %H:%M:%S %Y %Z")
    }
}
/// The day of a time, in universal time.
pub fn day(seconds: u64) -> String {
    universal(seconds, "%Y-%m-%d")
}
pub fn moment(seconds: u64) -> String {
    universal(seconds, "%Y-%m-%d %H:%M:%S")
}
/// A time in the form of the files with private keys.
pub fn stamp(seconds: u64) -> String {
    universal(seconds, "%Y%m%dT%H%M%S")
}
fn universal(seconds: u64, format: &str) -> String {
    let told = i64::try_from(seconds).ok();
    let told = told.and_then(|own| Timestamp::new(own, 0).ok());
    let told = told.and_then(|own| Zone::utc().format(own, format).ok());
    told.unwrap_or_else(|| "????-??-??".into())
}

#[test]
fn days_are_counted_from_1970() {
    assert_eq!(seconds("19700101", "000000"), Some(0));
    assert_eq!(seconds("20240105", "101640"), Some(1_704_449_800));
    assert_eq!(seconds("20240229", "000000"), Some(1_709_164_800));
    assert_eq!(seconds("20241301", "000000"), None);
    assert_eq!(moment(1_704_449_800), "2024-01-05 10:16:40");
}

#[test]
fn names_stay_in_their_line() {
    let evil = b"a\n\x1b[31m\x07\xff\x7f\xc2\x9b\\:\xc3\xa9 \xc3 x";
    assert_eq!(
        shown(evil),
        "a\\n\\x1b[31m\\x07\\xff\\x7f\\xc2\\x9b\\:é \\xc3\\x20x"
    );
    assert_eq!(between(b"a:\\"), "a\\x3a\\x5c");
    assert_eq!(
        shown("\u{202e}b\u{2066}".as_bytes()),
        "\\xe2\\x80\\xaeb\\xe2\\x81\\xa6"
    );
    assert_eq!(percent(b"a\n%b c", " "), b"a%0A%25b c");
}
