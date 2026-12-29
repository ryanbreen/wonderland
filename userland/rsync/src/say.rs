//! What is said, and to whom: standard output, standard error, the other side, and the log file.
use crate::options::{Errors, Options};
use crate::link::Out;
use bu_rsync::frame::kind;
use std::{
    fmt,
    fs::File,
    io::{self, IsTerminal, Write},
    os::{fd::{AsFd, AsRawFd, BorrowedFd}, unix::net::UnixDatagram},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        Mutex, OnceLock,
    },
};

/// The version of rsync that this one follows. It stands in the messages, where scripts look for it.
pub const LIKE: &str = "3.5.0";

/// A name or another text as it is shown: a byte that cannot be printed as `\#` and three octal digits.
pub struct Shown<'a>(pub &'a [u8]);
impl fmt::Display for Shown<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(&shown(self.0, false)))
    }
}
/// A whole path in quotation marks. A client of a daemon knows it by its place in the module.
pub struct Full<'a>(pub &'a [u8]);
impl fmt::Display for Full<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (name, module) = in_module(self.0);
        write!(f, "\"{}\"{module}", Shown(name))
    }
}
/// Whether the paths of the files in a module are told with a slash ahead of them: always if the system holds this process
/// in the module's folder, and otherwise once a copy is in a folder below it.
static SLASH: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];
pub fn rooted(there: bool) {
    SLASH[0].store(there, Relaxed);
}
/// The copy goes on in the folder PATH.
pub fn in_folder(path: &[u8]) {
    SLASH[1].store(path.len() > 1, Relaxed);
}
/// How a message to a daemon's client names a whole path, and what stands behind it.
fn in_module(name: &[u8]) -> (&[u8], String) {
    match (crate::guest::get(), name.strip_prefix(b"/")) {
        (Some(guest), Some(rest)) => (if SLASH.iter().any(|slash| slash.load(Relaxed)) { name } else { rest }, format!(" (in {})", Shown(&guest.module))),
        _ => (name, String::new()),
    }
}
/// Bytes that cannot be printed are written in octal, and so is `\#` ahead of three digits, to tell it from those.
pub fn shown(name: &[u8], eight_bit: bool) -> std::borrow::Cow<'_, [u8]> {
    let plain = |b: &u8| (0x20..0x80).contains(b) && *b != b'\\' || *b == b'\t';
    if name.iter().all(plain) {
        return name.into();
    }
    let mut out = Vec::new();
    let octal = |out: &mut Vec<u8>, b: u8| out.extend_from_slice(format!("\\#{b:03o}").as_bytes());
    let ascii = bu_bytes::Charset::of_locale() == bu_bytes::Charset::Bytes;
    for chunk in name.utf8_chunks() {
        let valid = chunk.valid().as_bytes();
        for (i, b) in valid.iter().enumerate() {
            let digits = |rest: &[u8]| rest.len() >= 5 && rest[1] == b'#' && rest[2..5].iter().all(u8::is_ascii_digit);
            match b {
                b'\\' if digits(&valid[i..]) => octal(&mut out, b'\\'),
                b if plain(b) || *b == b'\\' || *b >= 0x80 && (eight_bit || !ascii) => out.push(*b),
                b => octal(&mut out, *b),
            }
        }
        for b in chunk.invalid() {
            if eight_bit {
                out.push(*b);
            } else {
                octal(&mut out, *b);
            }
        }
    }
    out.into()
}

/// A text that the other side wrote, without what a terminal would take for an order.
pub fn tame(text: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    let wild = |b: &u8| (*b < 0x20 && !matches!(b, b'\n' | b'\t' | b'\r')) || *b == 0x7f;
    if !text.iter().any(wild) {
        return text.into();
    }
    let mut out = Vec::new();
    for b in text {
        if wild(b) { out.extend_from_slice(format!("\\#{b:03o}").as_bytes()) } else { out.push(*b) }
    }
    out.into()
}

/// The end of a run ahead of time.
#[derive(Debug, Clone, Default)]
pub struct Quit {
    pub code: u8,
    /// Where the program that this one follows says the same.
    pub place: &'static str,
    /// Lines ahead of the last one.
    pub said: String,
    /// It is no error: this goes to standard output.
    pub fine: bool,
    /// The other side ended with this status, and has said why.
    pub told: bool,
    /// The part of the program that ends, if it is not the one that says so.
    pub role: &'static str,
}
impl Quit {
    pub fn new(code: u8, place: &'static str) -> Self {
        Self { code, place, ..Self::default() }
    }
    pub fn saying(code: u8, place: &'static str, text: impl Into<String>) -> Self {
        Self { code, place, said: text.into(), ..Self::default() }
    }
    pub fn usage(text: impl Into<String>, place: &'static str) -> Self {
        Self::saying(1, place, text)
    }
    pub fn of(mut self, role: &'static str) -> Self {
        self.role = role;
        self
    }
    pub fn text(text: impl Into<String>) -> Self {
        Self { said: text.into(), fine: true, ..Self::default() }
    }
}
/// The words of an exit status.
pub fn meaning(code: u8) -> &'static str {
    match code {
        1 => "syntax or usage error",
        2 => "protocol incompatibility",
        3 => "errors selecting input/output files, dirs",
        4 => "requested action not supported",
        5 => "error starting client-server protocol",
        6 => "daemon unable to append to log-file",
        10 => "error in socket IO",
        11 => "error in file IO",
        12 => "error in rsync protocol data stream",
        13 => "errors with program diagnostics",
        14 => "error in IPC code",
        15 => "sibling process crashed",
        16 => "sibling process terminated abnormally",
        19 => "received SIGUSR1",
        20 => "received SIGINT, SIGTERM, or SIGHUP",
        21 => "waitpid() failed",
        22 => "error allocating core memory buffers",
        23 => "some files/attrs were not transferred (see previous errors)",
        24 => "some files vanished before they could be transferred",
        25 => "the --max-delete limit stopped deletions",
        30 => "timeout in data send/receive",
        35 => "timeout waiting for daemon connection",
        124 => "remote shell failed",
        125 => "remote shell killed",
        126 => "remote command could not be run",
        127 => "remote command not found",
        _ => "unexplained error",
    }
}

/// The place of the error that a daemon does not do what its client asked for.
pub const REFUSED: &str = "clientserver.c(1267)";

/// The bits of the error number that the sender tells.
pub const IO_ANY: u32 = 1;
pub const IO_VANISHED: u32 = 2;
pub const IO_DELETIONS: u32 = 4;

/// Where the lines of the log go.
pub enum Log {
    File(File),
    /// The log of the system: a socket that leads to it, a kind and importance, and the name of this program there.
    System(Option<UnixDatagram>, u8, Vec<u8>),
}
impl Log {
    pub fn system(facility: u8, tag: Vec<u8>) -> Self {
        // Behind the root of a daemon there may be no way to it, and the first one is kept.
        static FIRST: OnceLock<UnixDatagram> = OnceLock::new();
        let socket = UnixDatagram::unbound().and_then(|socket| socket.connect(bu_syslog::SOCKET).map(|()| socket)).ok();
        if let Some(Ok(socket)) = socket.as_ref().filter(|_| FIRST.get().is_none()).map(UnixDatagram::try_clone) {
            let _ = FIRST.set(socket);
        }
        Self::System(socket.or_else(|| FIRST.get()?.try_clone().ok()), facility, tag)
    }
    /// Another way to the same place.
    fn again(&self) -> Option<Self> {
        Some(match self {
            Self::File(file) => Self::File(file.try_clone().ok()?),
            Self::System(socket, facility, tag) => Self::System(socket.as_ref().and_then(|socket| socket.try_clone().ok()), *facility, tag.clone()),
        })
    }
    /// Write each line of TEXT, whose end can be missing.
    pub fn line(&mut self, text: &[u8]) {
        for line in text.strip_suffix(b"\n").unwrap_or(text).split(|b| *b == b'\n') {
            match self {
                Self::File(file) => {
                    let _ = file.write_all(&[crate::time::log_stamp().as_bytes(), line, b"\n"].concat());
                }
                Self::System(socket, pri, tag) => {
                    let (stamp, pid) = (crate::time::system_stamp(), std::process::id().to_string());
                    if cfg!(target_os = "macos") {
                        let _ = bu_syslog::local(*pri, tag, line);
                        continue;
                    }
                    let message = bu_syslog::Message { pri: *pri, host: b"", stamp: stamp.as_bytes(), tag, pid: pid.as_bytes(), modern: false };
                    let _ = socket.as_ref().map(|socket| socket.send(&message.encode(line)));
                }
            }
        }
    }
}

pub struct Say {
    server: bool,
    errors: Errors,
    pub eight_bit: bool,
    pub level: u8,
    quiet: bool,
    now: bool,
    lines: bool,
    out: Mutex<Vec<u8>>,
    /// The other side, once there are frames.
    wire: OnceLock<Out>,
    convert: OnceLock<crate::convert::Convert>,
    log: OnceLock<Mutex<Log>>,
    pub io_error: AtomicU32,
    /// The receiver has left out names that it could not convert.
    pub lost_names: AtomicBool,
    /// The last line that was shown has no end yet.
    open: AtomicBool,
    /// Whether the other side knows protocol 30.
    modern: AtomicBool,
    /// Something was not copied.
    pub failed: AtomicU32,
    /// Whether the files of a list are counted while it is made: no, not yet, or already.
    counts: AtomicU32,
}
impl Say {
    pub fn new(o: &Options) -> Self {
        let tty = !o.server && io::stdout().is_terminal();
        Self {
            server: o.server,
            errors: o.errors,
            eight_bit: o.eight_bit,
            level: o.human.unwrap_or(1),
            quiet: o.quiet && !o.server,
            now: o.outbuf == Some(b'N'),
            lines: tty && o.outbuf.is_none() || o.outbuf == Some(b'L'),
            out: Mutex::default(),
            wire: OnceLock::new(),
            convert: OnceLock::new(),
            log: OnceLock::new(),
            io_error: AtomicU32::new(0),
            lost_names: AtomicBool::new(false),
            open: AtomicBool::new(false),
            modern: AtomicBool::new(false),
            failed: AtomicU32::new(0),
            counts: AtomicU32::new(0),
        }
    }
    /// Open the log file of the user, or say why it cannot be.
    pub fn log_to(&self, name: &[u8]) {
        match crate::trust::open(name, crate::trust::Want::Log) {
            Ok(file) => self.log_into(Log::File(file)),
            Err(e) => {
                let reason = bu_sys::errno::reason(&e);
                let role = if self.server { "server" } else { "client" };
                self.error(format!("rsync: [{role}] failed to open log-file {}: {reason} ({})\n", Shown(name), e.raw_os_error().unwrap_or(0)).as_bytes());
                self.error(b"Ignoring \"log file\" setting.\n");
            }
        }
    }
    pub fn log_into(&self, log: Log) {
        let _ = self.log.set(Mutex::new(log));
    }
    /// Another way to the log of this one.
    pub fn its_log(&self) -> Option<Log> {
        self.log.get().and_then(|log| log.lock().unwrap_or_else(std::sync::PoisonError::into_inner).again())
    }
    pub fn has_log(&self) -> bool {
        self.log.get().is_some()
    }
    pub fn connect(&self, wire: Out, convert: Option<crate::convert::Convert>, protocol: i32) {
        self.modern.store(protocol >= 30, Relaxed);
        let _ = self.wire.set(wire);
        convert.map(|convert| self.convert.set(convert));
    }
    /// The other side gets a text in UTF-8, so names of this side are changed to it.
    fn send(&self, wire: &Out, kind: u8, bytes: &[u8]) {
        let Some(convert) = self.convert.get() else { return wire.message(kind, bytes) };
        let mut own = Vec::new();
        let mut rest = bytes;
        while let Some(b) = rest.first() {
            let code = rest.strip_prefix(b"\\#").and_then(|code| code.get(..3)).and_then(|code| std::str::from_utf8(code).ok());
            let (b, size) = match code.and_then(|code| u8::from_str_radix(code, 8).ok()).filter(|b| *b >= 0x80) {
                Some(b) => (b, 5),
                None => (*b, 1),
            };
            own.push(b);
            rest = &rest[size..];
        }
        wire.message(kind, &convert.out(&own).unwrap_or_else(|_| bytes.to_vec()));
    }
    pub fn name<'a>(&self, name: &'a [u8]) -> std::borrow::Cow<'a, [u8]> {
        shown(name, self.eight_bit)
    }
    pub fn number(&self, n: i64) -> String {
        crate::human::human(n, self.level)
    }
    /// Bytes for standard output, or for the client.
    pub fn info(&self, bytes: &[u8]) {
        if self.quiet {
            return;
        }
        self.log(bytes);
        self.close();
        self.show(bytes);
    }
    /// The same for what does not belong in the log.
    pub fn show(&self, bytes: &[u8]) {
        if self.quiet {
            return;
        }
        if self.errors == Errors::All {
            return direct(bytes);
        }
        if self.server {
            if let Some(wire) = self.wire.get() {
                return self.send(wire, kind::INFO, bytes);
            }
            return direct(bytes);
        }
        let mut out = self.out.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(last) = bytes.last() {
            self.open.store(*last != b'\n', Relaxed);
        }
        out.extend_from_slice(bytes);
        if out.len() >= 4096 || self.now || self.lines && matches!(bytes.last(), Some(b'\n' | b'\r' | b' ')) {
            write_out(&mut out);
        }
    }
    /// A list begins that comes in one piece. COUNTS says whether to show how far it is.
    pub fn list(&self, what: &str, counts: bool) {
        self.show(what.as_bytes());
        self.flush_if_seen();
        self.counts.store(u32::from(counts), Relaxed);
    }
    /// It has N files by now.
    pub fn count(&self, n: usize) {
        if n % 100 != 0 || self.counts.load(Relaxed) == 0 {
            return;
        }
        let first = if self.counts.swap(2, Relaxed) == 1 { "\n" } else { "" };
        self.show(format!("{first} {n} files...\r").as_bytes());
        self.flush_if_seen();
    }
    /// It is whole, with N files.
    pub fn listed(&self, n: usize) {
        match (self.counts.swap(0, Relaxed), n) {
            (0, _) => self.show(b"done\n"),
            (_, 1) => self.show(b"1 file to consider\n"),
            _ => self.show(format!("{n} files to consider\n").as_bytes()),
        }
    }
    /// End a line that is open.
    pub fn close(&self) {
        if self.open.load(Relaxed) {
            self.show(b"\n");
        }
    }
    pub fn line(&self, text: impl fmt::Display) {
        self.info(format!("{text}\n").as_bytes());
    }
    pub fn flush(&self) {
        write_out(&mut self.out.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
    }
    /// Send off a line that has no end yet, if somebody watches.
    pub fn flush_if_seen(&self) {
        if self.lines || self.now {
            self.flush();
        }
    }
    /// An error message. Its end of line is in it.
    pub fn error(&self, bytes: &[u8]) {
        self.tell(kind::ERROR, bytes);
    }
    /// The same for what is wrong with the options, which by itself leaves nothing out. Up to protocol 29 there is no
    /// difference.
    pub fn refusal(&self, bytes: &[u8]) {
        self.tell(if self.modern.load(Relaxed) { kind::REFUSED } else { kind::ERROR }, bytes);
    }
    /// The same for what the status of the run knows of, or does not have to.
    pub fn warning(&self, bytes: &[u8]) {
        self.tell(if self.modern.load(Relaxed) { kind::WARNING } else { kind::INFO }, bytes);
    }
    fn tell(&self, kind: u8, bytes: &[u8]) {
        self.log(bytes);
        if let (Errors::Client, true, Some(wire)) = (self.errors, self.server, self.wire.get()) {
            return self.send(wire, kind, bytes);
        }
        if !self.server {
            self.close();
            self.flush();
        }
        // The client of a daemon does not understand it yet, and the log has it.
        if crate::guest::get().is_none() {
            direct(bytes);
        }
    }
    /// An error that leaves something out: `rsync: [sender] WHAT "NAME" failed: REASON (N)`.
    pub fn lost(&self, role: &str, what: &str, name: Option<&[u8]>, error: &io::Error) {
        self.failed.store(1, Relaxed);
        self.trouble(role, what, name, error);
    }
    /// The same without a mark, for what does not count.
    pub fn trouble(&self, role: &str, what: &str, name: Option<&[u8]>, error: &io::Error) {
        if error.kind() == io::ErrorKind::Interrupted && crate::link::signal().is_some() {
            return;
        }
        // Some are told as a call with the name in it.
        let call = what.ends_with('(');
        let mut text = format!("rsync: [{role}] {what}{}", if call { "" } else { " " }).into_bytes();
        if let Some(name) = name {
            let (name, module) = in_module(name);
            text.push(b'"');
            text.extend_from_slice(&self.name(name));
            text.push(b'"');
            text.extend_from_slice(module.as_bytes());
            text.extend_from_slice(if call { b") " } else { b" " });
        }
        let number = error.raw_os_error().map_or(String::new(), |n| format!(" ({n})"));
        text.extend_from_slice(format!("failed: {}{number}\n", bu_sys::errno::reason(error)).as_bytes());
        self.error(&text);
    }
    /// A line of the log file, with the time and the number of the process.
    pub fn log(&self, bytes: &[u8]) {
        let Some(log) = self.log.get() else { return };
        // On a server any text may be a stranger's, and none makes a line of its own.
        let wild = |b: &u8| self.server && b.is_ascii_control();
        let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
        let mut text = std::borrow::Cow::from(bytes);
        if bytes.iter().any(wild) {
            text = bytes.iter().flat_map(|b| if wild(b) { format!("\\#{b:03o}").into_bytes() } else { vec![*b] }).collect::<Vec<_>>().into();
        }
        log.lock().unwrap_or_else(std::sync::PoisonError::into_inner).line(&text);
    }
    /// The status when all else went well.
    pub fn status(&self) -> u8 {
        let io = self.io_error.load(Relaxed);
        match () {
            () if io & IO_ANY != 0 || self.failed.load(Relaxed) != 0 => 23,
            () if io & IO_VANISHED != 0 => 24,
            () if io & IO_DELETIONS != 0 => 25,
            () => 0,
        }
    }
    pub fn end(&self, role: &str, quit: &Quit) {
        if quit.fine {
            self.show(quit.said.as_bytes());
            return self.flush();
        }
        if !quit.said.is_empty() {
            let text = format!("{}\n", quit.said.trim_end_matches('\n'));
            // It is the options that are wrong.
            if quit.code == 1 || quit.place == REFUSED { self.refusal(text.as_bytes()) } else { self.error(text.as_bytes()) }
        }
        if quit.code != 0 && !quit.told {
            let (meaning, code, place) = (meaning(quit.code), quit.code, quit.place);
            let role = if quit.role.is_empty() { role } else { quit.role };
            let kind = if code == 24 { "warning" } else { "error" };
            let line = format!("rsync {kind}: {meaning} (code {code}) at {place} [{role}={LIKE}]\n");
            // A client that asked for what it may not have has heard why.
            if place == REFUSED && self.errors == Errors::Client { self.log(line.as_bytes()) } else { self.error(line.as_bytes()) }
        }
        self.flush();
    }
}
fn write_out(out: &mut Vec<u8>) {
    give(io::stdout().as_fd(), out);
    out.clear();
}
pub fn direct(bytes: &[u8]) {
    give(io::stderr().as_fd(), bytes);
}
/// Write all, as far as that goes. Once a signal came, nothing waits for somebody who does not read.
fn give(to: BorrowedFd<'_>, mut bytes: &[u8]) {
    let mut left = 10;
    while !bytes.is_empty() {
        let hurry = crate::link::signal().is_some();
        if hurry && !bu_sys::terminal::poll_output(to, 10).unwrap_or(true) {
            left -= 1;
            if left == 0 {
                return;
            }
            continue;
        }
        match bu_sys::shell::write(to.as_raw_fd(), if hurry { &bytes[..bytes.len().min(512)] } else { bytes }) {
            Ok(n @ 1..) => bytes = &bytes[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => drop(bu_sys::terminal::poll_output(to, 100)),
            _ => return,
        }
    }
}
