//! Each open input owns its read-ahead so a change to RS between records
//! also affects data already read from a file or coprocess.
use super::{
    code::{Dest, Source},
    pattern::Pattern,
    table::{Look, Table},
    value::{Text, Value},
    ByteSlice, Flow, OsStr, OsStrExt, Res,
};
use bu_regex::find_byte;
use std::{
    cell::{Cell, RefCell},
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, IsTerminal, Read, Write},
    os::{
        fd::{AsFd, OwnedFd},
        unix::{ffi::OsStringExt, process::CommandExt},
    },
    process::{Child, Command, Stdio},
    rc::Rc,
    sync::OnceLock,
};

/// What ends a record, by RS.
pub(super) enum Separator {
    Byte(u8),
    Char(Vec<u8>),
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
    let digits = path.strip_prefix(b"/dev/fd/")?;
    let digits = digits.iter().all(u8::is_ascii_digit).then_some(digits)?;
    let n = std::str::from_utf8(digits).ok()?.parse().ok()?;
    bu_sys::shell::duplicate_number(n).ok().map(File::from)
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

pub(super) struct Reader {
    source: Box<dyn BufRead>,
    buf: Vec<u8>,
    start: usize,
    eof: bool,
    pending: Vec<u8>,
    /// Take all of the file as one record.
    pub(super) whole: bool,
}

impl Reader {
    pub(super) fn open(path: &[u8]) -> Res<Self> {
        if network(path) {
            return Err(NO_NETWORK.into());
        }
        let file = if matches!(path, b"-" | b"/dev/stdin") {
            bu_sys::stdin_file().map(Some)
        } else {
            Ok(descriptor(path))
        };
        let source = file.and_then(|file| match file {
            Some(file) => Ok(Box::new(Shared::new(file)) as Box<dyn BufRead>),
            None => bu_io::input(OsStr::from_bytes(path)),
        });
        Ok(Self::new(source.map_err(|e| bu_diag::file_error(&e))?))
    }
    /// Read text that is at hand.
    pub(super) fn memory(data: Vec<u8>) -> Self {
        Self::new(Box::new(io::Cursor::new(data)))
    }
    fn new(source: Box<dyn BufRead>) -> Self {
        Self {
            source,
            buf: Vec::new(),
            start: 0,
            eof: false,
            pending: Vec::new(),
            whole: false,
        }
    }
    fn refill(&mut self, bytes: bool) -> Res<()> {
        if self.start > 0 {
            // Keep the preceding scalar for ^ and word assertions.
            let keep = if bytes {
                1
            } else {
                self.buf[..self.start].units().next_back().unwrap().width()
            };
            self.buf.drain(..self.start - keep);
            self.start = keep;
        }
        // A prompt may have no newline when getline blocks on a tty.
        if terminal() {
            io::stdout().flush()?;
        }
        let chunk = self.source.fill_buf()?;
        self.eof = chunk.is_empty();
        self.buf.append(&mut self.pending);
        self.buf.extend_from_slice(chunk);
        // Only a trailing, incomplete UTF-8 sequence can change on refill.
        // Earlier malformed bytes must not hide that suffix.
        if !self.eof && !bytes {
            let start = self.buf.len().saturating_sub(3);
            if let Some(i) = self.buf[start..].iter().rposition(|b| b & 0xc0 != 0x80) {
                let tail = start + i;
                if std::str::from_utf8(&self.buf[tail..]).is_err_and(|e| e.error_len().is_none()) {
                    self.pending.extend(self.buf.drain(tail..));
                }
            }
        }
        let n = chunk.len();
        self.source.consume(n);
        Ok(())
    }
    /// Read a record into OUT and return the text that ended it.
    pub(super) fn next(
        &mut self,
        separator: &Separator,
        bytes: bool,
        out: &mut Vec<u8>,
    ) -> Res<Option<Value>> {
        out.clear();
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
                Separator::Char(rs) => {
                    let width = rs.len();
                    let pos = text[scanned..]
                        .windows(width)
                        .enumerate()
                        .find(|(i, w)| {
                            *w == rs.as_slice()
                                && (bytes
                                    || text.is_boundary(scanned + *i)
                                        && text.is_boundary(scanned + *i + width))
                        })
                        .map(|(i, _)| scanned + i);
                    scanned = text.len();
                    pos.map(|i| i..i + width)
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
            let key = key.text();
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
    stdout: Cell<Option<Box<dyn Write>>>,
    pub(super) environ: Environment,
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
/// Output that was lost: what it was for, or nothing for standard output, and the error.
pub(super) type Lost = (Vec<u8>, Flow);
/// Whether PATH stands for standard output.
pub(super) fn standard(path: &[u8]) -> bool {
    matches!(path, b"" | b"-" | b"/dev/stdout" | b"/dev/fd/1")
}
struct Channel {
    kind: Kind,
    /// It was opened with >>.
    append: bool,
    path: Vec<u8>,
    input: Option<Reader>,
    output: Option<Box<dyn Write>>,
    child: Option<Child>,
}
/// The error of a redirection with no name behind OPERATOR.
pub(super) fn nameless(operator: &str) -> Flow {
    format!("expression for `{operator}' redirection has null string value").into()
}
/// Whether the name stands for a connection (GNU Awk User's Guide, "Using gawk
/// for Network Programming"). It must never reach a shell as a command.
fn network(path: &[u8]) -> bool {
    [&b"/inet/"[..], b"/inet4/", b"/inet6/"]
        .iter()
        .any(|start| path.starts_with(start))
}
const NO_NETWORK: &str = "network files are not supported";
fn shell(cmd: &[u8], environ: &Environment) -> Command {
    let mut sh = Command::new("/bin/sh");
    sh.arg0("sh").arg("-c").arg(OsStr::from_bytes(cmd));
    environ.apply(&mut sh);
    sh
}
/// Output that did not reach PATH, or standard output if that is empty.
fn unwritten<'a>(action: &'a str, path: &'a [u8]) -> impl Fn(io::Error) -> Flow + 'a {
    move |e| {
        let name = match path {
            b"" => "standard output".into(),
            path => path.diagnostic().to_string(),
        };
        let why = bu_diag::file_error(&outlived(e, path.is_empty()));
        let text = format!("{action} \"{name}\" failed: {why}");
        Flow::Fail(Box::new(crate::Failure::Write(text)))
    }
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
    fn open(kind: Kind, path: &[u8], append: bool, environ: &Environment) -> Res<Self> {
        let mut channel = Self {
            kind,
            append,
            path: path.to_owned(),
            input: None,
            output: None,
            child: None,
        };
        match kind {
            Kind::Output | Kind::Coprocess if network(path) => return Err(NO_NETWORK.into()),
            Kind::Input => channel.input = Some(Reader::open(path)?),
            Kind::Output => {
                channel.output = Some(match path {
                    // Track close() by path, but share the ordinary stdout writer.
                    path if standard(path) => return Ok(channel),
                    b"/dev/stderr" | b"/dev/fd/2" => Box::new(io::stderr()),
                    _ => Box::new(io::BufWriter::new(match descriptor(path) {
                        Some(file) => file,
                        None => OpenOptions::new()
                            .create(true)
                            .write(true)
                            .append(append)
                            .truncate(!append)
                            .open(OsStr::from_bytes(path))?,
                    })),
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
                    channel.output = Some(Box::new(output))
                }
                channel.child = Some(child);
            }
        }
        Ok(channel)
    }
    /// Whether what is printed here goes to standard output.
    fn shared(&self) -> bool {
        self.kind == Kind::Output && standard(&self.path)
    }
    fn close(&mut self, direction: &[u8]) -> Res<i32> {
        if direction != b"to" {
            self.input.take();
        }
        let result = if direction != b"from" {
            self.output.take().map(|mut writer| writer.flush())
        } else {
            None
        };
        let status = if self.input.is_none() && self.output.is_none() {
            self.child
                .take()
                .map(|mut child| child.wait())
                .transpose()?
                .map_or(0, ended)
        } else {
            0
        };
        match result.transpose() {
            Err(e) if self.kind != Kind::Input => Err(unwritten("flush to", &self.path)(e)),
            result => {
                result?;
                Ok(status)
            }
        }
    }
}

impl Streams {
    fn channel(&mut self, kind: Kind, path: &[u8], append: bool) -> Res<&mut Channel> {
        if let Some(i) = self
            .open
            .iter()
            .position(|c| c.kind == kind && c.path == path)
        {
            return Ok(&mut self.open[i]);
        }
        if !matches!(kind, Kind::Input | Kind::Output) {
            self.settle();
        }
        let channel = Channel::open(kind, path, append, &self.environ).map_err(|e| match e {
            Flow::Fail(e) if kind == Kind::Output => {
                format!("cannot redirect to `{}': {}", path.diagnostic(), e.text()).into()
            }

            e => e,
        })?;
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
    /// Write DATA to PATH. If standard output has to be written first and cannot be, nothing is
    /// done yet, and the error is that of standard output.
    pub(super) fn output(&mut self, dest: Dest, path: &[u8], data: &[u8]) -> Result<(), Lost> {
        let kind = match dest {
            Dest::Pipe => Kind::PipeOutput,
            Dest::Coprocess => Kind::Coprocess,
            _ => Kind::Output,
        };
        if kind != Kind::Output && !self.is_open(kind, path) {
            self.flush_standard()?;
        }
        self.write(kind, path, dest == Dest::Append, data)
            .map_err(|e| (path.to_vec(), e))
    }
    fn write(&mut self, kind: Kind, path: &[u8], append: bool, data: &[u8]) -> Res<()> {
        let c = match self.channel(kind, path, append) {
            Err(Flow::Fail(e)) if kind == Kind::Coprocess => {
                let (path, why) = (path.diagnostic(), e.text());
                let text = "cannot open two way pipe";
                return Err(format!("{text} `{path}' for input/output: {why}").into());
            }
            channel => channel?,
        };

        if let Some(out) = &mut c.output {
            out.write_all(data).map_err(unwritten("print to", path))?;
            return Ok(());
        }
        if kind != Kind::Output {
            return Err("output end already closed".into());
        }
        self.print(data, path)
    }
    /// Write to standard output, which the program called PATH if it did. It is the last to be
    /// closed at the end, so that the output of pipes comes first.
    #[inline]
    pub(super) fn print(&mut self, data: &[u8], path: &[u8]) -> Res<()> {
        self.stdout
            .get_mut()
            .get_or_insert_with(|| {
                if terminal() && std::env::var_os("_STDBUF_O").is_none() {
                    Box::new(io::stdout())
                } else {
                    Box::new(bu_io::Output::stdout(bu_sys::Stdout))
                }
            })
            .write_all(data)
            .map_err(|e| unwritten("print to", path)(outlived(e, true)))
    }
    /// Send standard output to FILE, and return where it went before.
    pub(super) fn redirect(&mut self, file: &File) -> Res<OwnedFd> {
        self.flush_standard().map_err(|(_, e)| e)?;
        let before = io::stdout().as_fd().try_clone_to_owned()?;
        bu_sys::launch::redirect(file, 1)?;
        // Write to the file itself, because standard output may have been closed.
        self.stdout
            .set(Some(Box::new(io::BufWriter::new(file.try_clone()?))));
        Ok(before)
    }
    /// Send standard output to where it went BEFORE.
    pub(super) fn restore(&mut self, before: &OwnedFd) -> Res<()> {
        let flushed = self.flush_standard();
        // Bytes that could not be written must not go there instead.
        self.stdout.set(None);
        bu_sys::launch::redirect(before, 1)?;
        flushed.map_err(|(_, e)| e)
    }
    /// Close PATH. The status is -1 if it is not open, and if output for it was lost.
    pub(super) fn close(&mut self, path: &[u8], direction: &[u8]) -> Res<(i32, Vec<Lost>)> {
        if !matches!(direction, b"" | b"to" | b"from") {
            return Err("close: expected to or from".into());
        }
        // Explicit close publishes a heading before a child emits its results.
        let mut lost = Vec::new();
        let child = |c: &Channel| c.path == path && c.child.is_some();
        if self.open.iter().any(child) {
            lost.extend(self.flush_standard().err());
        }
        let mut status = -1;
        let mut i = 0;
        while i < self.open.len() {
            let c = &mut self.open[i];
            if c.path == path {
                let shared = c.shared();
                let mut closed = c.close(match c.kind {
                    Kind::Coprocess => direction,
                    _ => b"",
                });
                // It is not open any more, also if that failed.
                let over = c.input.is_none() && c.output.is_none();
                if shared {
                    closed = self.close_shared(path).map(|()| 0);
                }
                status = closed.unwrap_or_else(|e| {
                    lost.push((path.to_vec(), e));
                    -1
                });
                if over {
                    self.open.remove(i);
                    continue;
                }
            }
            i += 1;
        }
        Ok((status, lost))
    }
    /// Write out what was printed to PATH, a name for standard output that was closed.
    fn close_shared(&mut self, path: &[u8]) -> Res<()> {
        self.flush_stdout().map_err(unwritten("flush to", path))
    }
    /// Write out what was printed. What fails is held on, and the next flush tells of it.
    pub(super) fn settle(&self) {
        let mut stdout = self.stdout.take();
        if let Some(out) = &mut stdout {
            let _ = out.flush();
        }
        self.stdout.set(stdout);
    }
    /// Write out what was printed. What cannot be written is given up, so that it is told of once.
    fn flush_stdout(&mut self) -> io::Result<()> {
        let flushed = self.stdout.get_mut().as_mut().map_or(Ok(()), |o| o.flush());
        if flushed.is_err() {
            self.stdout.set(None);
        }
        flushed.map_err(|e| outlived(e, true))
    }
    pub(super) fn flush_standard(&mut self) -> Result<(), Lost> {
        self.flush_stdout().map_err(|e| {
            let why = bu_diag::file_error(&e);
            let text = format!("fflush: cannot flush standard output: {why}");
            (
                Vec::new(),
                Flow::Fail(Box::new(crate::Failure::Write(text))),
            )
        })
    }
    /// Write out what was printed to PATH, or to all if it is empty. The status is -1 if there is
    /// no such output, and if some was lost.
    pub(super) fn flush(&mut self, path: &[u8]) -> (i32, Vec<Lost>) {
        let mut lost = Vec::new();
        let shared = self.open.iter().any(|c| c.path == path && c.shared());
        let mut found = shared
            || path.is_empty()
            || matches!(path, b"/dev/stdout" | b"/dev/fd/1" | b"/dev/stderr");
        if found {
            let own = if shared { path.to_vec() } else { Vec::new() };
            lost.extend(self.flush_standard().err().map(|(_, e)| (own, e)));
            let _ = io::stderr().flush();
        }
        for c in &mut self.open {
            if path.is_empty() || c.path == path {
                if let Some(out) = &mut c.output {
                    if let Err(e) = out.flush() {
                        let (path, why) = (c.path.diagnostic(), bu_diag::file_error(&e));
                        let text = format!("fflush: cannot flush file `{path}': {why}");
                        let e = Flow::Fail(Box::new(crate::Failure::Write(text)));
                        lost.push((c.path.clone(), e));
                    }
                    found = true
                }
            }
        }
        (if found && lost.is_empty() { 0 } else { -1 }, lost)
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
    /// The kind of the first that PATH is open as.
    pub(super) fn kind(&self, path: &[u8]) -> Option<Kind> {
        self.open.iter().find(|c| c.path == path).map(|c| c.kind)
    }
    /// Close what was opened last of what is still open.
    pub(super) fn close_last(&mut self) -> Option<(Kind, Vec<u8>, Res<i32>)> {
        let mut c = self.open.pop()?;
        let status = if c.shared() {
            self.close_shared(&c.path).map(|()| 0)
        } else {
            c.close(b"")
        };
        Some((c.kind, c.path, status))
    }
    /// What PATH is, if it is open only to read from it.
    pub(super) fn reading(&self, path: &[u8]) -> Option<&'static str> {
        let channel = self.open.iter().find(|c| c.path == path)?;
        match channel.kind {
            Kind::Input => Some("file"),
            Kind::PipeInput => Some("pipe"),
            _ => None,
        }
    }
    /// Write out what was printed to files.
    pub(super) fn flush_files(&mut self) -> Res<()> {
        for c in self.open.iter_mut().filter(|c| c.kind == Kind::Output) {
            if let Some(out) = &mut c.output {
                out.flush().map_err(unwritten("flush to", &c.path))?;
            }
        }
        Ok(())
    }
    pub(super) fn system(&mut self, cmd: &[u8]) -> Res<i32> {
        if cmd.is_empty() {
            return Ok(0);
        }
        Ok(ended(shell(cmd, &self.environ).status()?))
    }
    pub(super) fn finish(&mut self) -> Res<()> {
        self.flush_stdout()
            .map_err(|e| Flow::Fail(Box::new(crate::Failure::Stdout(bu_diag::file_error(&e)))))
    }
}
