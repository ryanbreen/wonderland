//! Each open input owns its read-ahead so a change to RS between records
//! also affects data already read from a file or coprocess.
use super::{
    code::{Dest, Source},
    held::Held,
    network::{self, Link},
    pattern::Pattern,
    table::{Look, Table},
    value::{Array, Text, Value},
    ByteSlice, Failure, Flow, OsStr, OsStrExt, Res,
};
use bu_bytes::find_last_byte;
use bu_regex::find_byte;
use bu_sys::places;
use std::{
    cell::RefCell,
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, IsTerminal, Read, Write},
    ops::Range,
    os::{
        fd::{AsFd, OwnedFd},
        unix::{ffi::OsStringExt, process::CommandExt},
    },
    path::PathBuf,
    process::{Child, ChildStdout, Command, Stdio},
    rc::Rc,
    sync::{Arc, OnceLock},
};

/// What ends a record, by RS.
pub(super) enum Separator {
    Byte(u8),
    /// One character, or a text.
    Text(Vec<u8>),
    Paragraph,
    Regex(Rc<Pattern>),
    Csv,
}

fn terminal() -> bool {
    static TERMINAL: OnceLock<bool> = OnceLock::new();
    *TERMINAL.get_or_init(|| io::stdout().is_terminal())
}

/// The open descriptor that a name such as /dev/fd/3 stands for. Another open
/// of the name would start at the beginning of the file and could empty it.
fn descriptor(path: &[u8]) -> Option<File> {
    bu_sys::shell::duplicate_number(numbered(path)?)
        .ok()
        .map(File::from)
}
/// The number in a name such as /dev/fd/3.
fn numbered(path: &[u8]) -> Option<i32> {
    let digits = path.strip_prefix(b"/dev/fd/")?;
    let digits = digits.iter().all(u8::is_ascii_digit).then_some(digits)?;
    std::str::from_utf8(digits).ok()?.parse().ok()
}

/// Input from a descriptor that others may read too: the main input, a getline
/// from "-", and the commands that the program starts. Each has a buffer of its
/// own, so the first reads take little and leave the rest to the others.
struct Shared {
    file: File,
    buf: Vec<u8>,
    at: usize,
    end: usize,
}

impl Shared {
    /// What the original takes at a time.
    const FIRST: usize = 4096;
    const MOST: usize = 64 * 1024;
    fn new(file: File) -> Self {
        let (buf, at, end) = (Vec::new(), 0, 0);
        Self { file, buf, at, end }
    }
}

impl Read for Shared {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.fill_buf()?.read(out)?;
        self.consume(n);
        Ok(n)
    }
}

impl BufRead for Shared {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.at == self.end {
            let size = (self.buf.len() * 2).clamp(Self::FIRST, Self::MOST);
            self.buf.resize(size, 0);
            self.end = loop {
                match self.file.read(&mut self.buf) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    n => break n?,
                }
            };
            self.at = 0;
        }
        Ok(&self.buf[self.at..self.end])
    }
    fn consume(&mut self, n: usize) {
        self.at += n;
    }
}

/// Where a reader takes its text from.
trait Input: BufRead {
    /// Wait until the next read has something to give, for LIMIT milliseconds at most.
    fn ready(&self, limit: i32) -> io::Result<bool>;
}
/// Whether something comes from HANDLE within LIMIT milliseconds.
pub(super) fn readable(handle: impl AsFd, limit: i32) -> io::Result<bool> {
    let ready = bu_sys::terminal::poll_inputs(&[handle.as_fd()], limit)?;
    Ok(ready.contains(&true))
}
impl Input for Shared {
    fn ready(&self, limit: i32) -> io::Result<bool> {
        Ok(self.at < self.end || readable(&self.file, limit)?)
    }
}
impl Input for BufReader<File> {
    fn ready(&self, limit: i32) -> io::Result<bool> {
        Ok(!self.buffer().is_empty() || readable(self.get_ref(), limit)?)
    }
}
impl Input for BufReader<ChildStdout> {
    fn ready(&self, limit: i32) -> io::Result<bool> {
        Ok(!self.buffer().is_empty() || readable(self.get_ref(), limit)?)
    }
}
impl Input for BufReader<Link> {
    fn ready(&self, limit: i32) -> io::Result<bool> {
        Ok(!self.buffer().is_empty() || self.get_ref().ready(limit)?)
    }
}
impl Input for io::Cursor<Vec<u8>> {
    fn ready(&self, _: i32) -> io::Result<bool> {
        Ok(true)
    }
}

/// How long a read may take, which PROCINFO can change at any time.
#[derive(Default)]
pub(super) struct Patience {
    pub(super) info: Option<Array>,
    /// The subscripts of the time in milliseconds, and of the wish to try again.
    pub(super) limit: Vec<u8>,
    pub(super) again: Vec<u8>,
    /// The time from the environment.
    pub(super) usual: f64,
}
impl Patience {
    /// Wait until SOURCE has something to read.
    fn wait(&self, source: &dyn Input) -> Res<()> {
        let info = self.info.as_ref().map(|info| info.borrow());
        let find = |key: &[u8]| info.as_ref().and_then(|info| info.get(Look::text(key)));
        let limit = find(&self.limit).map_or(self.usual, Value::num);
        if limit < 1. || source.ready(limit as i32)? {
            return Ok(());
        }
        let again = find(&self.again).is_some();
        // The original has the words of ETIMEDOUT on Linux.
        let why = "Connection timed out".into();
        Err(Flow::Fail(Box::new(Failure::Late(why, again))))
    }
}

pub(super) struct Reader {
    source: Box<dyn Input>,
    /// The record of the program can be a part of this, and so can values.
    buf: Rc<Held>,
    /// Another buffer to go on with while one of them is.
    spare: Rc<Held>,
    start: usize,
    eof: bool,
    pending: Vec<u8>,
    /// Take all of the file as one record.
    pub(super) whole: bool,
    /// The ends of records that are known already. Many records are shorter than a search for
    /// the end of one takes to begin, so the ends are looked for in a block at a time.
    ends: Ends,
    /// Whether all of the buffer is ASCII. If not, this may still say so of none of it.
    ascii: bool,
    /// Where the last line of the buffer that is all there starts, once that is asked for.
    last: Option<usize>,
    /// The latest searches of many lines at a time, and how many lines they passed over.
    searches: (usize, usize),
    /// What a program sends to the module revtwoway, and reads from it.
    glass: Option<Glass>,
    pub(super) patience: Option<Patience>,
}

/// Where the byte `byte` is in the buffer of a reader, from the start of the record on. Every
/// place before `next` is in `bits`, where the last one stands for the byte before `next`.
#[derive(Default)]
struct Ends {
    byte: u8,
    bits: u64,
    next: usize,
}

/// Text on its way from the output of a two-way pipe to its input.
#[derive(Clone, Default)]
struct Glass(Rc<RefCell<Vec<u8>>>);
impl Write for Glass {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The command that the module revtwoway answers itself.
const MIRROR: &[u8] = b"/magic/mirror";

impl Reader {
    /// Open PATH, which can be the name of a connection if LINKS.
    pub(super) fn open(path: &[u8], links: bool) -> Res<Self> {
        if links && network::named(path) {
            return Ok(Self::linked(Link::open(path)?));
        }
        let file = if matches!(path, b"-" | b"/dev/stdin") {
            bu_sys::stdin_file().map(Some)
        } else {
            Ok(descriptor(path))
        };
        let source = file.and_then(|file| match file {
            Some(file) => Ok(Box::new(Shared::new(file)) as Box<dyn Input>),
            None => {
                let file = File::open(OsStr::from_bytes(path))?;
                Ok(Box::new(BufReader::with_capacity(Shared::MOST, file)))
            }
        });
        Ok(Self::new(source.map_err(|e| bu_diag::file_error(&e))?))
    }
    /// Read text that is at hand.
    pub(super) fn memory(data: Vec<u8>) -> Self {
        Self::new(Box::new(io::Cursor::new(data)))
    }
    fn linked(link: Link) -> Self {
        // A datagram that is read in part loses the rest.
        Self::new(Box::new(BufReader::with_capacity(network::DATAGRAM, link)))
    }
    fn new(source: Box<dyn Input>) -> Self {
        Self {
            source,
            buf: Rc::default(),
            spare: Rc::default(),
            start: 0,
            eof: false,
            pending: Vec::new(),
            whole: false,
            ends: Ends::default(),
            ascii: false,
            last: None,
            searches: (0, 0),
            glass: None,
            patience: None,
        }
    }
    /// Leave out what is before FROM, and get a buffer that nothing else looks at.
    fn turn(&mut self, from: usize) -> &mut Vec<u8> {
        if Rc::get_mut(&mut self.buf).is_some() {
            let buf = Rc::make_mut(&mut self.buf);
            buf.drain(..from);
            return buf;
        }
        if Rc::get_mut(&mut self.spare).is_none() {
            self.spare = Rc::default();
        }
        std::mem::swap(&mut self.buf, &mut self.spare);
        let buf = Rc::make_mut(&mut self.buf);
        buf.clear();
        buf.extend_from_slice(&self.spare[from..]);
        buf
    }
    fn refill(&mut self, bytes: bool) -> Res<()> {
        // Keep the preceding scalar for ^ and word assertions.
        let keep = match self.start {
            0 => 0,
            _ if bytes => 1,
            _ => self.buf[..self.start].units().next_back().unwrap().width(),
        };
        self.turn(self.start - keep);
        self.start = keep;
        // A prompt may have no newline when getline blocks on a tty.
        if terminal() {
            io::stdout().flush()?;
        }
        if let Some(patience) = &self.patience {
            if let Err(e) = patience.wait(&*self.source) {
                if !matches!(&e, Flow::Fail(e) if matches!(**e, Failure::Late(_, true))) {
                    // Nothing more is read, and what there was of a record is lost.
                    Rc::make_mut(&mut self.buf).truncate(self.start);
                    self.pending.clear();
                    self.eof = true;
                }
                return Err(e);
            }
        }
        let chunk = self.source.fill_buf()?;
        self.eof = chunk.is_empty();
        let rest = &self.buf[self.start..];
        self.ascii = (self.ascii || rest.len() < 4096 && rest.is_ascii())
            && self.pending.is_empty()
            && chunk.is_ascii();
        let buf = Rc::make_mut(&mut self.buf);
        buf.append(&mut self.pending);
        buf.extend_from_slice(chunk);
        // Only a trailing, incomplete UTF-8 sequence can change on refill.
        // Earlier malformed bytes must not hide that suffix.
        if !self.eof && !bytes {
            let start = buf.len().saturating_sub(3);
            if let Some(i) = buf[start..].iter().rposition(|b| b & 0xc0 != 0x80) {
                let tail = start + i;
                if std::str::from_utf8(&buf[tail..]).is_err_and(|e| e.error_len().is_none()) {
                    self.pending.extend(buf.drain(tail..));
                }
            }
        }
        let n = chunk.len();
        self.source.consume(n);
        Ok(())
    }
    /// The lines that are all there, but for the last one.
    #[inline]
    pub(super) fn lines(&mut self) -> &[u8] {
        let last = *self.last.get_or_insert_with(|| {
            let before = |end: usize| find_last_byte(&self.buf[..end], b'\n');
            before(before(self.buf.len()).unwrap_or(0)).map_or(0, |i| i + 1)
        });
        self.buf.get(self.start..last).unwrap_or_default()
    }
    /// A search of many lines at a time passed over COUNT of them. Where that is fewer than LEAST
    /// on average, a look at each line is quicker, until others are read.
    #[inline]
    pub(super) fn weigh(&mut self, count: usize, least: usize) {
        let (searches, passed) = &mut self.searches;
        *searches += 1;
        *passed += count;
        if *searches == 32 {
            if *passed < 32 * least {
                self.last = Some(0);
            }
            self.searches = (0, 0);
        }
    }
    /// Go on with the line that starts N bytes from here.
    pub(super) fn pass(&mut self, n: usize) {
        self.start += n;
        if self.ends.byte == b'\n' && self.ends.next > self.start {
            // The block that was looked at last starts before this line or in it.
            let block = self.ends.next - places::BLOCK;
            self.ends.bits &= u64::MAX << self.start.saturating_sub(block);
        } else {
            (self.ends.bits, self.ends.next) = (0, self.start);
        }
    }
    /// The next record as a part of the buffer, if BYTE ends it and all of it is there. The flag
    /// says that it is known to be ASCII.
    #[inline(always)]
    pub(super) fn quick(&mut self, byte: u8) -> Option<(&Rc<Held>, Range<usize>, bool)> {
        let ends = &mut self.ends;
        if ends.byte != byte {
            *ends = Ends {
                byte,
                bits: 0,
                next: self.start,
            };
        }
        while ends.bits == 0 {
            let block = self.buf.get(ends.next..).and_then(<[u8]>::first_chunk);
            ends.bits = places::in_block(block?, byte);
            ends.next += places::BLOCK;
        }
        let end = ends.next - places::BLOCK + ends.bits.trailing_zeros() as usize;
        ends.bits &= ends.bits - 1;
        let start = std::mem::replace(&mut self.start, end + 1);
        Some((&self.buf, start..end, self.ascii))
    }
    /// Read a record into OUT and return the text that ended it.
    pub(super) fn next(
        &mut self,
        separator: &Separator,
        bytes: bool,
        out: &mut Vec<u8>,
    ) -> Res<Option<Value>> {
        let next = self.search(separator, bytes, out);
        // This may have gone on, and may have moved the buffer.
        (self.ends.bits, self.ends.next) = (0, self.start);
        self.last = None;
        next
    }
    fn search(
        &mut self,
        separator: &Separator,
        bytes: bool,
        out: &mut Vec<u8>,
    ) -> Res<Option<Value>> {
        out.clear();
        if let Some(glass) = &self.glass {
            // All that was sent since the last time is one record.
            out.append(&mut glass.0.borrow_mut());
            let ended = out.ends_with(b"\n");
            let found = ended || !out.is_empty();
            out.truncate(out.len() - usize::from(ended));
            return Ok(found.then(|| Value::text(if ended { b"\n" } else { b"" })));
        }
        if self.whole {
            let read = self.source.read_to_end(out)?;
            return Ok((read > 0).then(|| Value::text(b"")));
        }
        let paragraph = matches!(separator, Separator::Paragraph);
        let mut paragraph_end = None;
        let (mut scanned, mut quoted, mut field_start) = (0, false, true);
        loop {
            if paragraph {
                self.start += skip_newlines(&self.buf[self.start..]);
            }
            let text = &self.buf[self.start..];
            // Whether more input could make the separator longer.
            let mut open = false;
            let sep = match separator {
                Separator::Byte(b) => {
                    let at = find_byte(&text[scanned..], *b).map(|i| scanned + i);
                    scanned = text.len();
                    at.map(|i| i..i + 1)
                }
                Separator::Csv => {
                    csv_end(text, &mut scanned, &mut quoted, &mut field_start, self.eof)
                        .map(|i| i..i + 1)
                }
                Separator::Paragraph => {
                    open = true;
                    // A newline pair can straddle a refill. Once found, only
                    // extend RT over newly arrived newlines.
                    if paragraph_end.is_none() {
                        let mut at = scanned;
                        while let Some(i) = find_byte(&text[at..], b'\n') {
                            at += i;
                            if text.get(at + 1).is_none_or(|&b| b == b'\n') {
                                break;
                            }
                            at += 1;
                        }
                        if text.get(at..at + 2) == Some(b"\n\n") {
                            paragraph_end = Some(at);
                            scanned = at;
                        } else {
                            scanned = text.len() - usize::from(text.ends_with(b"\n"));
                        }
                    }
                    paragraph_end.map(|start| {
                        scanned += skip_newlines(&text[scanned..]);
                        start..scanned
                    })
                }
                Separator::Regex(rx) => {
                    open = true;
                    let (span, live) = rx.separator_at(&self.buf, self.start + scanned)?;
                    scanned = live - self.start;
                    span.filter(|m| self.eof || m.start < live)
                        .map(|m| m.start - self.start..m.end - self.start)
                }
                Separator::Text(rs) => {
                    let whole = |i| bytes || text.is_boundary(i) && text.is_boundary(i + rs.len());
                    loop {
                        scanned +=
                            find_byte(&text[scanned..], rs[0]).unwrap_or(text.len() - scanned);
                        let rest = &text[scanned..];
                        if rest.starts_with(rs) && whole(scanned) {
                            break Some(scanned..scanned + rs.len());
                        }
                        // Its end can be still to come.
                        if rest.len() < rs.len() && rs.starts_with(rest) {
                            break None;
                        }
                        scanned += 1;
                    }
                }
            };
            // A variable-length separator can continue in the next buffer.
            if let Some(span) = sep.filter(|s| !open || self.eof || s.end < text.len()) {
                let data = &text[..span.start];
                if matches!(separator, Separator::Csv) {
                    csv_record(data.strip_suffix(b"\r").unwrap_or(data), out);
                } else {
                    out.extend_from_slice(data);
                }
                let rt = Value::text(&text[span.clone()]);
                self.start += span.end;
                return Ok(Some(rt));
            }
            if self.eof {
                if text.is_empty() {
                    return Ok(None);
                }
                let data = match separator {
                    Separator::Paragraph => {
                        let blank = text.iter().rev().take_while(|&&b| b == b'\n').count();
                        &text[..text.len() - blank]
                    }
                    _ => text,
                };
                let rt = Value::text(&text[data.len()..]);
                if matches!(separator, Separator::Csv) {
                    csv_record(text, out);
                } else {
                    out.extend_from_slice(data);
                }
                self.start = self.buf.len();
                return Ok(Some(rt));
            }
            self.refill(bytes)?;
        }
    }
}

#[cfg(test)]
impl Input for BufReader<&[u8]> {
    fn ready(&self, _: i32) -> io::Result<bool> {
        Ok(true)
    }
}

#[cfg(test)]
fn records(rs: &str, size: usize, data: &'static [u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut reader = Reader::new(Box::new(BufReader::with_capacity(size, data)));
    let separator = match rs {
        "" => Separator::Paragraph,
        _ => Separator::Regex(Rc::new(
            Pattern::new(rs.as_bytes(), Default::default()).unwrap(),
        )),
    };
    let (mut all, mut out) = (Vec::new(), Vec::new());
    while let Some(rt) = reader.next(&separator, false, &mut out).unwrap() {
        all.push((out.clone(), rt.plain().to_vec()));
    }
    all
}

#[test]
fn earlier_separator_can_win_after_refill() {
    assert_eq!(
        records("abcde|b", 4, b"xabcde!"),
        [("x".into(), "abcde".into()), ("!".into(), "".into())]
    );
}

#[test]
fn malformed_byte_before_split_separator() {
    assert_eq!(
        records("é+", 2, b"\xff\xc3\xa9\xc3\xa9!\xe2\x82"),
        [
            (vec![0xff], "éé".into()),
            (b"!\xe2\x82".to_vec(), Vec::new())
        ]
    );
}

#[test]
fn paragraphs_do_not_depend_on_the_buffer() {
    for size in 1..12 {
        assert_eq!(
            records("", size, b"\n\na\nb\n\n\nc\n\nd\n"),
            [
                ("a\nb".into(), "\n\n\n".into()),
                ("c".into(), "\n\n".into()),
                ("d".into(), "\n".into())
            ]
        );
    }
}

fn skip_newlines(s: &[u8]) -> usize {
    s.iter().take_while(|&&b| b == b'\n').count()
}
fn csv_record(s: &[u8], out: &mut Vec<u8>) {
    for &b in s {
        if b == b'\n' && out.last() == Some(&b'\r') {
            out.pop();
        }
        out.push(b);
    }
}
fn csv_end(
    bytes: &[u8],
    scanned: &mut usize,
    quoted: &mut bool,
    field_start: &mut bool,
    eof: bool,
) -> Option<usize> {
    while let Some(&b) = bytes.get(*scanned) {
        match b {
            // A doubled quote can straddle the next refill.
            b'"' if *quoted && *scanned + 1 == bytes.len() && !eof => break,
            b'"' if *quoted && bytes.get(*scanned + 1) == Some(&b'"') => *scanned += 1,
            b'"' if *field_start || *quoted => *quoted = !*quoted,
            b'\n' if !*quoted => return Some(*scanned),
            _ => {}
        }
        *field_start = b == b',' && !*quoted;
        *scanned += 1;
    }
    None
}

/// What ENVIRON holds for these when the environment does not have them.
pub(super) const DEFAULTS: [(&str, &str); 2] =
    [("AWKPATH", ".:/usr/share/awk"), ("AWKLIBPATH", "")];

/// The environment of commands and of the time zone, which is ENVIRON.
/// With --posix it stays what it was at the start.
#[derive(Default)]
pub(super) struct Environment {
    pub(super) table: Option<Rc<RefCell<Table>>>,
    /// The values of DEFAULTS, which children do not see.
    pub(super) defaults: Vec<Rc<[u8]>>,
}

/// The text of an element of ENVIRON. One that was only read has none, and
/// one that is an array has an empty one.
fn exported(value: &Value) -> Option<Text<'_>> {
    match value {
        Value::Unset | Value::Pending(_) if value.is_unset() => None,
        _ => Some(value.plain()),
    }
}

impl Environment {
    pub(super) fn get(&self, name: &[u8]) -> Option<Vec<u8>> {
        match &self.table {
            Some(table) => Some(exported(table.borrow().get(Look::Bytes(name))?)?.to_vec()),
            None => std::env::var_os(OsStr::from_bytes(name)).map(OsString::into_vec),
        }
    }
    fn apply(&self, command: &mut Command) {
        let Some(table) = &self.table else {
            return;
        };
        command.env_clear();
        for (key, value) in table.borrow().iter() {
            let Some(text) = exported(value) else {
                continue;
            };
            let key = key.spelled();
            // A copy of such a value in another element is a value like any other.
            let default = DEFAULTS.iter().any(|(name, _)| name.as_bytes() == &*key)
                && matches!(value, Value::Whole { buf, .. }
                if self.defaults.iter().any(|d| Rc::ptr_eq(d, buf)));
            let named = !key.is_empty() && !key.contains(&b'=');
            let whole = !key.contains(&0) && !text.contains(&0);
            if named && whole && !default {
                command.env(OsStr::from_bytes(&key), OsStr::from_bytes(&text));
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Streams {
    open: Vec<Channel>,
    /// In a cell for a warning, which can come where nothing else may change.
    stdout: RefCell<Stream>,
    pub(super) environ: Environment,
    /// Whether names such as /inet/tcp/0/HOST/PORT are connections.
    pub(super) links: bool,
    /// Whether the module revtwoway is there.
    pub(super) glass: bool,
    /// Whether a file that is opened now gets its output turned around.
    pub(super) turns: bool,
    /// How often something open was used.
    uses: u64,
    pub(super) room: Room,
}
/// Whether there is room for more open files.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Room {
    #[default]
    Enough,
    /// Something could not be opened, and no output file gave up its place yet. The program can
    /// be told, and then try again.
    Short,
    /// Output files give up their places for others.
    Shared,
}
#[derive(Clone, Copy, PartialEq, PartialOrd, Eq, Ord)]
pub(super) enum Kind {
    Input,
    Output,
    PipeInput,
    PipeOutput,
    Coprocess,
}
impl Kind {
    pub(super) fn of(dest: Dest) -> Self {
        match dest {
            Dest::Pipe => Self::PipeOutput,
            Dest::Coprocess => Self::Coprocess,
            _ => Self::Output,
        }
    }
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Input | Self::Output => "file",
            Self::PipeInput | Self::PipeOutput => "pipe",
            Self::Coprocess => "co-process",
        }
    }
    /// What a file or a command of this kind is used for.
    pub(super) fn used(self) -> &'static str {
        match self {
            Self::Input => "input file",
            Self::Output => "output file",
            Self::PipeInput => "input pipe",
            Self::PipeOutput => "output pipe",
            Self::Coprocess => "two-way pipe",
        }
    }
}
/// Output that did not reach its file.
#[derive(Clone)]
pub(super) struct Lost {
    /// What the program called the file when it printed that, or nothing for standard output.
    pub(super) names: Vec<Vec<u8>>,
    pub(super) why: String,
    /// What to say if this ends the program.
    pub(super) text: String,
}
impl Lost {
    /// Output to PATH, which could not be opened, or is closed.
    fn refused(path: &[u8], text: String) -> Self {
        // The reason comes last, after what was tried.
        let why = text.rsplit(": ").next().unwrap_or_default().to_owned();
        let names = vec![path.to_vec()];
        Self { names, why, text }
    }
    /// The same, found by ACTION on what the program calls PATH here.
    pub(super) fn by(mut self, action: &str, path: &[u8]) -> Self {
        let name = match path {
            b"" => "standard output".into(),
            path => path.diagnostic().to_string(),
        };
        self.text = format!("{action} \"{name}\" failed: {}", self.why);
        self
    }
}

/// Output to one open file, whatever names lead to it. What a write or a flush loses is kept
/// here until the program has told of it, and no later success makes up for it.
pub(super) struct Stream {
    sink: Box<dyn Write>,
    held: Vec<u8>,
    /// How much is held before it is written.
    room: usize,
    /// Each line is written at once.
    lines: bool,
    /// Whether a pipe that nobody reads ends the program.
    standard: bool,
    /// The names under which what is held was printed.
    names: Vec<Vec<u8>>,
    lost: Option<Lost>,
    /// The new file of an edit that another process finishes. It is removed when something is
    /// lost, and that process finds it gone and keeps the old file.
    edited: Option<PathBuf>,
}
impl Default for Stream {
    fn default() -> Self {
        let mode = std::env::var("_STDBUF_O").ok();
        let (sink, room): (Box<dyn Write>, _) = match &mode {
            // Its own buffer is written when a line ends, and before input is read.
            None if terminal() => (Box::new(io::stdout()), 0),
            None => (Box::new(bu_sys::Stdout), Self::ROOM),
            Some(size) => {
                let size = size.parse().ok().filter(|&n| n <= isize::MAX as usize);
                (Box::new(bu_sys::Stdout), size.unwrap_or(Self::ROOM))
            }
        };
        let mut stream = Self::new(sink, room);
        stream.lines = mode.as_deref() == Some("L");
        stream.standard = true;
        stream
    }
}
impl Stream {
    const ROOM: usize = 8192;
    fn new(sink: Box<dyn Write>, room: usize) -> Self {
        Self {
            sink,
            held: Vec::new(),
            room,
            lines: false,
            standard: false,
            names: Vec::new(),
            lost: None,
            edited: None,
        }
    }
    fn file(file: File) -> Self {
        Self::new(Box::new(file), Self::ROOM)
    }
    /// Print DATA, for which the program used NAME.
    #[inline]
    fn write(&mut self, name: &[u8], data: &[u8]) -> Result<(), Lost> {
        if data.len() < self.room - self.held.len() && !self.lines {
            if self.names.last().is_none_or(|last| last != name) {
                self.note(name, data);
            }
            self.held.extend_from_slice(data);
            return Ok(());
        }
        self.write_now(name, data)
    }
    /// Remember that DATA was printed under NAME, if there is any.
    #[cold]
    fn note(&mut self, name: &[u8], data: &[u8]) {
        if !data.is_empty() && !self.names.iter().any(|n| n == name) {
            self.names.push(name.to_vec());
            self.held.reserve(self.room - self.held.len());
        }
    }
    /// Print two texts one behind the other under no name, if that takes no more than a copy.
    #[inline]
    fn write_both(&mut self, one: &[u8], other: &[u8]) -> bool {
        let quick = one.len() + other.len() < self.room - self.held.len()
            && !self.lines
            && self.names.last().is_some_and(Vec::is_empty);
        if quick {
            self.held.extend_from_slice(one);
            self.held.extend_from_slice(other);
        }
        quick
    }
    #[inline(never)]
    fn write_now(&mut self, name: &[u8], data: &[u8]) -> Result<(), Lost> {
        let ended = self.lines && data.contains(&b'\n');
        let mut sent = Ok(());
        if data.len() >= self.room - self.held.len() {
            sent = self.send();
            if sent.is_ok() {
                self.names.clear();
            }
        }
        self.note(name, data);
        if sent.is_ok() {
            if data.len() < self.room {
                self.held.extend_from_slice(data);
                if ended {
                    sent = self.send();
                }
            } else {
                sent = self.sink.write_all(data);
            }
        }
        match sent {
            Ok(()) => Ok(()),
            Err(e) => Err(self.keep(e).clone().by("print to", name)),
        }
    }
    /// Write what is held. Nothing of it is held any more, also if that fails.
    fn send(&mut self) -> io::Result<()> {
        let sent = self.sink.write_all(&self.held);
        self.held.clear();
        sent
    }
    /// Keep what an error lost with what was lost before.
    #[cold]
    fn keep(&mut self, e: io::Error) -> &Lost {
        if let Some(path) = self.edited.take() {
            let _ = std::fs::remove_file(path);
        }
        let why = || bu_diag::file_error(&outlived(e, self.standard)).to_string();
        let lost = self.lost.get_or_insert_with(|| Lost {
            names: Vec::new(),
            why: why(),
            text: String::new(),
        });
        for name in self.names.drain(..) {
            if !lost.names.contains(&name) {
                lost.names.push(name);
            }
        }
        lost
    }
    /// Write what is held. What fails is kept.
    fn flush(&mut self) {
        match self.send().and_then(|()| self.sink.flush()) {
            Ok(()) => self.names.clear(),
            Err(e) => {
                self.keep(e);
            }
        }
    }
    /// Write what is held, and give all that was lost, to be told of now.
    fn flushed(&mut self) -> Option<Lost> {
        self.flush();
        self.lost.take()
    }
    /// The same for what was printed under NAME, which is not used any more. What was lost
    /// under other names stays.
    fn closed(&mut self, name: &[u8]) -> Option<Lost> {
        self.flush();
        let lost = self.lost.as_mut()?;
        let i = lost.names.iter().position(|n| n == name)?;
        let mut own = lost.clone();
        own.names = vec![lost.names.remove(i)];
        if lost.names.is_empty() {
            self.lost = None;
        }
        Some(own.by("flush to", name))
    }
}
/// Whether PATH stands for standard output.
pub(super) fn standard(path: &[u8]) -> bool {
    matches!(path, b"" | b"-" | b"/dev/stdout") || numbered(path) == Some(1)
}
/// What a file writes to that gave up its place. Everything was written before.
struct Away;
impl Write for Away {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::NotConnected.into())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
/// The words for as many open files as a process may have, which is EMFILE.
pub(super) fn full() -> String {
    bu_diag::file_error(&io::Error::from_raw_os_error(24)).to_string()
}
struct Channel {
    kind: Kind,
    /// It was opened with >>.
    append: bool,
    path: Vec<u8>,
    input: Option<Reader>,
    output: Option<Stream>,
    /// What is printed here goes to standard output.
    shared: bool,
    /// The module revoutput turns around what is printed here.
    turned: bool,
    child: Option<Child>,
    link: Option<Link>,
    /// Another process may go on with the connection, so its end is not for this one to tell.
    lent: bool,
    /// Where the file is, if it is one that can be closed and opened again.
    place: Option<PathBuf>,
    /// It is a FIFO or a device. Whoever reads a FIFO sees an end when it is closed.
    special: bool,
    /// That file, unless it is closed for now, which the program does not know.
    file: Option<Arc<File>>,
    /// The number of its last use.
    used: u64,
}
/// The error of a redirection with no name behind OPERATOR.
pub(super) fn nameless(operator: &str) -> Flow {
    format!("expression for `{operator}' redirection has null string value").into()
}
fn shell(cmd: &[u8], environ: &Environment) -> Command {
    let mut sh = Command::new("/bin/sh");
    sh.arg0("sh").arg("-c").arg(OsStr::from_bytes(cmd));
    environ.apply(&mut sh);
    sh
}
/// The error of an output. Nobody reads standard output any more if it was a pipe, and that
/// ends the program as it does others. The commands of the program are no reason to.
fn outlived(e: io::Error, standard: bool) -> io::Error {
    if standard && e.kind() == io::ErrorKind::BrokenPipe {
        let _ = bu_sys::end_by_sigpipe();
        let _ = bu_sys::signal::kill(std::process::id() as i32, 13);
    }
    e
}
/// What a command came to: its status, or 256 and the signal that ended it.
fn ended(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    let core = if status.core_dumped() { 512 } else { 256 };
    let signal = || status.signal().map_or(-1, |signal| core + signal);
    status.code().unwrap_or_else(signal)
}
impl Channel {
    fn new(kind: Kind, path: &[u8], append: bool) -> Self {
        Self {
            kind,
            append,
            path: path.to_owned(),
            input: None,
            output: None,
            shared: kind == Kind::Output && standard(path),
            turned: false,
            child: None,
            link: None,
            lent: false,
            place: None,
            special: false,
            file: None,
            used: 0,
        }
    }
    /// Give up the place among the open files, until the next print.
    fn leave(&mut self) {
        let (Some(out), Some(file)) = (&mut self.output, self.file.take()) else {
            return;
        };
        // After a fork the other process has the same open file. Its position there does not move
        // any more with what is printed here, so it goes on at the end of the file too.
        let end = bu_sys::shell::O_APPEND as i32;
        if !self.special
            && !bu_sys::change_status(file.as_fd(), end, 0).is_ok_and(|now| now & end != 0)
        {
            self.place = None;
            return;
        }
        out.flush();
        out.sink = Box::new(Away);
        out.held = Vec::new();
    }
    /// Whether it gave up its place.
    fn away(&self) -> bool {
        self.place.is_some() && self.file.is_none()
    }
    /// Go on at the end of the file, or in a new one if it is not there any more. A FIFO waits
    /// for somebody who reads it.
    fn come_back(&mut self) -> Res<()> {
        if let (Some(out), Some(place)) = (&mut self.output, &self.place) {
            let mut how = OpenOptions::new();
            let file = how.create(!self.special).append(true).open(place)?;
            let file = self.file.insert(file.into());
            out.sink = Box::new(file.clone());
        }
        Ok(())
    }
    fn open(
        kind: Kind,
        path: &[u8],
        append: bool,
        environ: &Environment,
        links: bool,
    ) -> Res<Self> {
        let mut channel = Self::new(kind, path, append);
        match kind {
            Kind::Output | Kind::Coprocess if links && network::named(path) => {
                let link = Link::open(path)?;
                if kind == Kind::Coprocess {
                    channel.input = Some(Reader::linked(link.clone()));
                }
                channel.output = Some(Stream::new(Box::new(link.clone()), 0));
                channel.link = Some(link);
            }
            Kind::Input => channel.input = Some(Reader::open(path, links)?),
            Kind::Output => {
                channel.output = Some(match path {
                    // It is known by its name, but has no buffer of its own.
                    _ if channel.shared => return Ok(channel),
                    _ if path == b"/dev/stderr" || numbered(path) == Some(2) => {
                        Stream::new(Box::new(io::stderr()), 0)
                    }
                    _ => match descriptor(path) {
                        Some(file) => Stream::file(file),
                        None => {
                            let place = OsStr::from_bytes(path);
                            let file = OpenOptions::new()
                                .create(true)
                                .write(true)
                                .append(append)
                                .truncate(!append)
                                .open(place)?;
                            channel.special = !file.metadata()?.is_file();
                            channel.place = Some(place.into());
                            let file = channel.file.insert(file.into());
                            Stream::new(Box::new(file.clone()), Stream::ROOM)
                        }
                    },
                });
            }
            _ => {
                let mut command = shell(path, environ);
                if kind != Kind::PipeInput {
                    command.stdin(Stdio::piped());
                }
                if kind != Kind::PipeOutput {
                    command.stdout(Stdio::piped());
                }
                let mut child = command.spawn()?;
                if let Some(input) = child.stdout.take() {
                    channel.input = Some(Reader::new(Box::new(BufReader::new(input))))
                }
                if let Some(output) = child.stdin.take() {
                    channel.output = Some(Stream::new(Box::new(output), 0))
                }
                channel.child = Some(child);
            }
        }
        Ok(channel)
    }
    /// Close it, or one DIRECTION of a coprocess. What was lost comes with the status.
    fn close(&mut self, direction: &[u8]) -> Res<(i32, Option<Lost>)> {
        if direction != b"to" {
            self.input.take();
        }
        let output = (direction != b"from").then(|| self.output.take());
        let lost = output
            .flatten()
            .and_then(|mut out| out.flushed())
            .map(|lost| lost.by("flush to", &self.path));
        let over = self.input.is_none() && self.output.is_none();
        if let (Some(link), None) = (&self.link, &self.output) {
            if direction == b"to" || !self.lent {
                link.finish();
            }
        }
        let child = over.then(|| self.child.take()).flatten();
        // After a fork the command can be a child of the other process, or its end was told of
        // already.
        let gone = |e: &io::Error| e.raw_os_error() == Some(10);
        let status = match child.map(|mut child| child.wait()) {
            Some(Err(e)) if gone(&e) => None,
            status => status.transpose()?,
        };
        Ok((status.map_or(0, ended), lost))
    }
}

impl Streams {
    pub(super) fn new(links: bool) -> Self {
        Self {
            links,
            ..Self::default()
        }
    }
    /// This process is a copy, and has the connections of the old one too. If standard output is
    /// the new file at EDITED, only the old process knows when that is whole.
    pub(super) fn share(&mut self, edited: Option<PathBuf>) {
        if edited.is_some() {
            self.stdout.get_mut().edited = edited;
        }
        for channel in &mut self.open {
            channel.lent = true;
        }
    }
    /// Whether the module revtwoway is what PATH stands for.
    pub(super) fn mirrors(&self, kind: Kind, path: &[u8]) -> bool {
        self.glass && kind == Kind::Coprocess && path == MIRROR
    }
    /// Whether output to PATH is turned around, or would be if it were opened now.
    pub(super) fn is_turned(&self, path: &[u8]) -> bool {
        let mut open = self.open.iter();
        open.find(|c| c.kind == Kind::Output && c.path == path)
            .map_or(self.turns, |c| c.turned)
    }
    /// Open something. While there are as many open files as this process may have, the output
    /// file that was not used for the longest time gives up its place. FIFOs and devices do so
    /// only for OUTPUT to another file, and when no other file is left. The first time, this fails
    /// and leaves `room` as Short.
    pub(super) fn with_room<T>(
        &mut self,
        output: bool,
        mut open: impl FnMut(&mut Self) -> Res<T>,
    ) -> Res<T> {
        loop {
            let opened = open(self);
            let full = matches!(&opened, Err(Flow::Fail(e)) if e.text() == full());
            let files = self.open.iter_mut();
            let files = files.filter(|c| c.file.is_some() && (output || !c.special));
            match files.min_by_key(|c| (c.special, c.used)).filter(|_| full) {
                Some(file) if self.room == Room::Shared => file.leave(),
                Some(_) => {
                    self.room = Room::Short;
                    return opened;
                }
                None => return opened,
            }
        }
    }
    /// The working directory is about to change, which must not change where files are.
    pub(super) fn anchor(&mut self) {
        for place in self.open.iter_mut().filter_map(|c| c.place.as_mut()) {
            if let Ok(path) = std::path::absolute(&*place) {
                *place = path;
            }
        }
    }
    fn channel(&mut self, kind: Kind, path: &[u8], append: bool) -> Res<&mut Channel> {
        self.uses += 1;
        let used = self.uses;
        let refused = |e| match e {
            Flow::Fail(e) if kind == Kind::Output => {
                format!("cannot redirect to `{}': {}", path.diagnostic(), e.text()).into()
            }
            e => e,
        };
        // Mostly it is the last one, also where there are thousands.
        let mut open = self.open.iter();
        if let Some(i) = open.rposition(|c| c.kind == kind && c.path == path) {
            self.open[i].used = used;
            if self.open[i].away() {
                self.with_room(true, |streams| streams.open[i].come_back())
                    .map_err(refused)?;
            }
            return Ok(&mut self.open[i]);
        }
        if !matches!(kind, Kind::Input | Kind::Output) {
            self.settle();
        }
        if self.mirrors(kind, path) {
            let (mut channel, glass) = (Channel::new(kind, path, append), Glass::default());
            channel.output = Some(Stream::new(Box::new(glass.clone()), 0));
            let mut input = Reader::memory(Vec::new());
            input.glass = Some(glass);
            channel.input = Some(input);
            self.open.push(channel);
            return Ok(self.open.last_mut().unwrap());
        }
        let opened = self.with_room(kind == Kind::Output, |streams| {
            Channel::open(kind, path, append, &streams.environ, streams.links)
        });
        let mut channel = opened.map_err(refused)?;
        channel.used = used;
        channel.turned = kind == Kind::Output && self.turns;
        self.open.push(channel);
        Ok(self.open.last_mut().unwrap())
    }
    pub(super) fn reader(&mut self, source: Source, path: &[u8]) -> Res<&mut Reader> {
        let kind = match source {
            Source::Pipe => Kind::PipeInput,
            Source::Coprocess => Kind::Coprocess,
            _ => Kind::Input,
        };
        self.channel(kind, path, false)?
            .input
            .as_mut()
            .ok_or_else(|| "input end already closed".into())
    }
    /// Print DATA to PATH.
    pub(super) fn output(&mut self, dest: Dest, path: &[u8], data: &[u8]) -> Result<(), Lost> {
        let kind = Kind::of(dest);
        let channel = self.channel(kind, path, dest == Dest::Append);
        let c = channel.map_err(|e| {
            let why = match e {
                Flow::Fail(e) => e.text().to_owned(),
                _ => String::new(),
            };
            let text = match kind {
                Kind::Coprocess => format!(
                    "cannot open two way pipe `{}' for input/output: {why}",
                    path.diagnostic()
                ),
                Kind::PipeOutput => {
                    format!("cannot open pipe `{}' for output: {why}", path.diagnostic())
                }
                _ => why,
            };
            let mut lost = Lost::refused(path, text);
            if kind == Kind::Output && lost.why == full() {
                lost.text = "too many pipes or input files open".into();
            }
            lost
        })?;
        if let (Some(link), Some(_)) = (&c.link, &c.output) {
            // Also printing nothing waits for the other side.
            link.meet()
                .map_err(|e| Lost::refused(path, bu_diag::file_error(&e).to_string()))?;
        }
        match &mut c.output {
            Some(out) => out.write(path, data),
            None if c.shared => self.print(data, path),
            None => Err(Lost::refused(path, "output end already closed".into())),
        }
    }
    /// Write to standard output, which the program called PATH if it did. It is the last to be
    /// closed at the end, so that the output of pipes comes first.
    #[inline]
    pub(super) fn print(&mut self, data: &[u8], path: &[u8]) -> Result<(), Lost> {
        self.stdout.get_mut().write(path, data)
    }
    /// The same for a text and the one behind it. If this is false, nothing was written.
    #[inline]
    pub(super) fn print_both(&mut self, one: &[u8], other: &[u8]) -> bool {
        self.stdout.get_mut().write_both(one, other)
    }
    /// Let what the program prints to standard output go to FILE, or to standard output again.
    /// What commands print there does not follow.
    pub(super) fn divert(&mut self, file: Option<&File>) -> io::Result<()> {
        self.settle();
        let new = match file {
            Some(file) => Stream::file(file.try_clone()?),
            None => Stream::default(),
        };
        let lost = self.stdout.replace(new).lost;
        // The program was not told of that yet.
        self.stdout.get_mut().lost = lost;
        Ok(())
    }
    /// Send standard output to FILE. Return where it went before, and its buffer, with what was
    /// lost of it.
    pub(super) fn redirect(&mut self, file: &File) -> Res<(OwnedFd, Stream)> {
        self.settle();
        let before = io::stdout().as_fd().try_clone_to_owned()?;
        // Write to the file itself, because standard output may have been closed.
        let new = Stream::file(file.try_clone()?);
        bu_sys::launch::redirect(file, 1)?;
        Ok((before, self.stdout.replace(new)))
    }
    /// Send standard output to where it went BEFORE, and return what was lost since.
    pub(super) fn restore(&mut self, (before, stream): (OwnedFd, Stream)) -> Res<Option<Lost>> {
        let lost = self.stdout.replace(stream).flushed();
        bu_sys::launch::redirect(&before, 1)?;
        Ok(lost.map(|lost| lost.by("flush to", b"")))
    }
    /// Close what was opened last of what PATH is open as. The status is -1 if that is nothing,
    /// and if output for it was lost.
    pub(super) fn close(&mut self, path: &[u8], direction: &[u8]) -> Res<(i32, Option<Lost>)> {
        let Some(i) = self.open.iter().rposition(|c| c.path == path) else {
            return Ok((-1, None));
        };
        if self.open[i].child.is_some() {
            // What was printed comes before what the command prints at its end.
            self.settle();
        }
        let c = &mut self.open[i];
        let direction = match c.kind {
            Kind::Coprocess => direction,
            _ => b"",
        };
        let closed = c.close(direction);
        let shared = c.shared;
        if c.input.is_none() && c.output.is_none() {
            self.open.remove(i);
        }
        let (status, mut lost) = closed?;
        if shared {
            lost = self.stdout.get_mut().closed(path);
        }
        Ok((if lost.is_some() { -1 } else { status }, lost))
    }
    /// Write out what was printed to standard output. What is lost is told of later.
    pub(super) fn settle(&self) {
        self.stdout.borrow_mut().flush();
    }
    /// Write out what was printed to standard output, and give what was lost.
    pub(super) fn flush_standard(&mut self) -> Option<Lost> {
        let mut lost = self.stdout.get_mut().flushed()?;
        lost.text = format!("fflush: cannot flush standard output: {}", lost.why);
        Some(lost)
    }
    /// Write out what was printed to files and commands, and give what was lost with its name.
    pub(super) fn flush_files(&mut self) -> Vec<(Vec<u8>, Lost)> {
        let flush = |c: &mut Channel| Some((c.path.clone(), c.output.as_mut()?.flushed()?));
        self.open.iter_mut().filter_map(flush).collect()
    }
    /// Write out what was printed to PATH. There is no such output if this gives nothing, and
    /// something was lost if it gives that.
    pub(super) fn flush(&mut self, path: &[u8]) -> Option<Option<Lost>> {
        let mut found = None;
        for c in self.open.iter_mut().filter(|c| c.path == path) {
            let out = match &mut c.output {
                Some(out) => out,
                None if c.shared => self.stdout.get_mut(),
                None => continue,
            };
            let lost = out.flushed().map(|mut lost| {
                let name = path.diagnostic();
                lost.text = format!("fflush: cannot flush file `{name}': {}", lost.why);
                lost
            });
            found = Some(found.flatten().or(lost));
        }
        found
    }
    /// What else PATH is open as, from the last on, until it is found as KIND. That itself is
    /// among them if it was opened to be written in the other way.
    pub(super) fn others(&self, kind: Kind, path: &[u8], append: bool) -> Vec<Kind> {
        let mut found = Vec::new();
        for c in self.open.iter().rev().filter(|c| c.path == path) {
            if c.kind != kind || kind == Kind::Output && c.append != append {
                found.push(c.kind);
            }
            if c.kind == kind {
                break;
            }
        }
        found
    }
    pub(super) fn is_open(&self, kind: Kind, path: &[u8]) -> bool {
        self.open.iter().any(|c| c.kind == kind && c.path == path)
    }
    /// The kind of the last that PATH is open as.
    pub(super) fn kind(&self, path: &[u8]) -> Option<Kind> {
        self.open.iter().rfind(|c| c.path == path).map(|c| c.kind)
    }
    /// Close what was opened last of what is still open.
    #[allow(clippy::type_complexity)]
    pub(super) fn close_last(&mut self) -> Option<(Kind, Vec<u8>, Res<(i32, Option<Lost>)>)> {
        let mut c = self.open.pop()?;
        // A process that this one made can still use it.
        c.lent = true;
        let mut closed = c.close(b"");
        if c.shared {
            closed = Ok((0, self.stdout.get_mut().closed(&c.path)));
        }
        Some((c.kind, c.path, closed))
    }
    /// What PATH is, if it is open only to read from it.
    pub(super) fn reading(&self, path: &[u8]) -> Option<&'static str> {
        let channel = self.open.iter().rfind(|c| c.path == path)?;
        match channel.kind {
            Kind::Input => Some("file"),
            Kind::PipeInput => Some("pipe"),
            _ => None,
        }
    }
    pub(super) fn system(&mut self, cmd: &[u8]) -> Res<i32> {
        if cmd.is_empty() {
            return Ok(0);
        }
        self.with_room(false, |streams| {
            Ok(ended(shell(cmd, &streams.environ).status()?))
        })
    }
    /// Write out the rest of standard output, and tell of all that was lost and not told yet.
    pub(super) fn finish(&mut self) -> Res<()> {
        match self.stdout.get_mut().flushed() {
            Some(lost) => Err(Flow::Fail(Box::new(crate::Failure::Stdout(lost.why)))),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_that_was_lost_is_told_of_after_a_change_of_the_file() {
        let mut streams = Streams::default();
        streams.stdout.replace(Stream::new(Box::new(Away), 8));
        assert!(streams.print(b"text", b"").is_ok());
        streams.divert(None).unwrap();
        assert!(streams.flush_standard().is_some());
        assert!(streams.flush_standard().is_none());
    }
}
