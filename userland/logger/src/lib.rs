//! logger, as logger(1) of util-linux describes it: messages for the system log, a log
//! server (RFC 3164 and RFC 5424), or the journal.
#![forbid(unsafe_code)]
mod journal;
mod target;
use bu_opt::{Arg, Parsed, Spec};
use bu_sys::klog::{adjtimex, Timex};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::ExitCode,
};
use target::{Kind, Place, Target};

const OPTIONS: &[Spec] = &[
    Spec::new("pid", Some('i'), Arg::Flag),
    Spec::new("id", None, Arg::Optional),
    Spec::new("file", Some('f'), Arg::Required),
    Spec::new("skip-empty", Some('e'), Arg::Flag),
    Spec::new("no-act", None, Arg::Flag),
    Spec::new("priority", Some('p'), Arg::Required),
    Spec::new("octet-count", None, Arg::Flag),
    Spec::new("prio-prefix", None, Arg::Flag),
    Spec::new("stderr", Some('s'), Arg::Flag),
    Spec::new("size", Some('S'), Arg::Required),
    Spec::new("tag", Some('t'), Arg::Required),
    Spec::new("server", Some('n'), Arg::Required),
    Spec::new("port", Some('P'), Arg::Required),
    Spec::new("tcp", Some('T'), Arg::Flag),
    Spec::new("udp", Some('d'), Arg::Flag),
    Spec::new("rfc3164", None, Arg::Flag),
    Spec::new("rfc5424", None, Arg::Optional),
    Spec::new("sd-id", None, Arg::Required),
    Spec::new("sd-param", None, Arg::Required),
    Spec::new("msgid", None, Arg::Required),
    Spec::new("socket", Some('u'), Arg::Required),
    Spec::new("socket-errors", None, Arg::Required),
    Spec::new("journald", None, Arg::Optional),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const HELP: &str = "Usage: logger [OPTION]... [MESSAGE]...
Write MESSAGE, or each line of standard input, to the system log.
  -t, --tag TAG          name the program; the default is the user's name
  -p, --priority PRIO    [FACILITY.]LEVEL; the default is user.notice
      --prio-prefix      take a priority such as <14> from the start of a line
  -i                     add the process ID; --id[=ID] adds this one
  -f, --file FILE        read the lines of FILE
  -e, --skip-empty       leave empty lines out
  -S, --size SIZE        cut messages at this size; the default is 1KiB
  -s, --stderr           write the messages to standard error too
      --no-act           send nothing
  -u, --socket SOCKET    write to this socket
      --socket-errors on|off|auto  whether a missing socket is an error
  -n, --server HOST      send to this log server
  -P, --port PORT        use this port, not syslog (UDP) or syslog-conn (TCP)
  -d, --udp              use only UDP, or datagrams for a socket
  -T, --tcp              use only TCP, or a stream for a socket
      --octet-count      put its length before each message (RFC 6587)
      --rfc3164          use the older form with the host's name
      --rfc5424[=LIST]   use the newer form, as for a server; LIST can have
                         notime, nohost, and notq
      --msgid ID         set the message ID of the newer form
      --sd-id ID         add structured data to the newer form, and
      --sd-param DATA    a parameter for them, as in name=\"value\"
      --journald[=FILE]  write the fields in FILE or standard input to the journal
  -h, --help             show this text; -V, --version: the version";

/// The longest message without -S.
const LIMIT: u64 = 1024;

fn failed(text: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, text.into())
}

/// An error that names an operand's exact bytes.
#[derive(Debug)]
struct Exact(Vec<u8>);
impl std::fmt::Display for Exact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0.escape_ascii())
    }
}
impl std::error::Error for Exact {}
fn exact(text: Vec<u8>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, Exact(text))
}
fn quoted(what: &str, value: &[u8]) -> io::Error {
    exact([what.as_bytes(), b": '", value, b"'"].concat())
}

/// Name the part of FACILITY.LEVEL that does not parse, facility first.
fn priority_error(value: &[u8]) -> io::Error {
    let (facility, level) = match value.iter().position(|&b| b == b'.') {
        Some(i) => (Some(&value[..i]), &value[i + 1..]),
        None => (None, value),
    };
    let unknown = |f: &&[u8]| bu_syslog::priority(&[f, &b".info"[..]].concat()).is_none();
    exact(match facility.filter(unknown) {
        Some(name) => [&b"unknown facility name: "[..], name].concat(),
        None => [&b"unknown priority name: "[..], level].concat(),
    })
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => {
            let mut out = io::stderr().lock();
            let _ = out.write_all(&[b"logger: ", e.as_bytes(), b"\n"].concat());
            return ExitCode::from(1);
        }
    };
    for o in &parsed.options {
        match o.name {
            "help" => return bu_sys::finish("logger", writeln!(bu_sys::stdout(), "{HELP}")),
            "version" => {
                let line = bu_diag::version_line("logger", env!("CARGO_PKG_VERSION"));
                return bu_sys::finish("logger", writeln!(bu_sys::stdout(), "{line}"));
            }
            _ => (),
        }
    }
    match run(&parsed) {
        Ok(n) => ExitCode::from(n),
        Err(e) => {
            let text = match e.get_ref().and_then(|e| e.downcast_ref::<Exact>()) {
                Some(Exact(text)) => text.clone(),
                None => bu_diag::file_error(&e).into_bytes(),
            };
            let mut err = io::stderr().lock();
            let _ = err.write_all(&[b"logger: ", &text[..], b"\n"].concat());
            ExitCode::from(1)
        }
    }
}

/// The form of a message.
#[derive(Clone, Copy, PartialEq)]
enum Form {
    /// That of the local socket: RFC 3164 without the host.
    Local,
    Old,
    New {
        time: bool,
        host: bool,
        quality: bool,
    },
}
impl Form {
    fn new(list: &[u8]) -> Self {
        let (mut time, mut host, mut quality) = (true, true, true);
        for item in list.split(|&c| c == b',') {
            match item {
                b"notime" => time = false,
                b"nohost" => host = false,
                b"notq" => quality = false,
                b"" => {}
                other => {
                    let text = b"logger: ignoring unknown option argument: ";
                    let _ = io::stderr().write_all(&[text, other, b"\n"].concat());
                }
            }
        }
        Self::New {
            time,
            host,
            quality,
        }
    }
}

/// Structured data (RFC 5424, section 6.3): the ID, and the parameters after it.
type Element<'a> = (&'a [u8], Vec<&'a [u8]>);

/// SD-NAME of RFC 5424, of any length.
fn is_name(name: &[u8]) -> bool {
    !name.is_empty()
        && name
            .iter()
            .all(|b| b.is_ascii_graphic() && !b"=]\"".contains(b))
}

/// A name that is registered, or one with the number of the enterprise that made it.
fn is_id(id: &[u8]) -> bool {
    let Some(at) = id.iter().position(|&b| b == b'@') else {
        return [&b"timeQuality"[..], b"origin", b"meta"].contains(&id);
    };
    let number = |part: &[u8]| !part.is_empty() && part.iter().all(u8::is_ascii_digit);
    is_name(&id[..at]) && id[at + 1..].split(|&b| b == b'.').all(number)
}

/// NAME="VALUE", where a quotation mark, a backslash, and a bracket follow a backslash.
fn is_parameter(data: &[u8]) -> bool {
    let Some(at) = data.iter().position(|&b| b == b'=') else {
        return false;
    };
    let value = data[at + 1..]
        .strip_prefix(b"\"")
        .and_then(|v| v.strip_suffix(b"\""));
    let Some(value) = value.filter(|_| is_name(&data[..at])) else {
        return false;
    };
    let mut bytes = value.iter();
    while let Some(b) = bytes.next() {
        let special = |b: Option<&u8>| b.is_some_and(|b| b"\"]\\".contains(b));
        match b {
            b'\\' if special(bytes.next()) => {}
            b'"' | b']' | b'\\' => return false,
            _ => {}
        }
    }
    true
}

struct Logger<'a> {
    priority: u8,
    tag: OsString,
    pid: String,
    form: Form,
    message_id: &'a [u8],
    data: Vec<Element<'a>>,
    host: Vec<u8>,
    counted: bool,
    stderr: bool,
    target: Option<Target>,
}
impl Logger<'_> {
    /// What stands before the text of a message.
    fn header(&self, priority: u8) -> io::Result<Vec<u8>> {
        let start = format!("<{priority}>").into_bytes();
        let tag = self.tag.as_bytes();
        let Form::New {
            time,
            host,
            quality,
        } = self.form
        else {
            let stamp = bu_syslog::stamp(false)? + " ";
            let mut header = [&start[..], stamp.as_bytes()].concat();
            if self.form == Form::Old {
                // RFC 3164 wants the name without the domain.
                let name = self.host.split(|&b| b == b'.').next().unwrap_or_default();
                header.extend_from_slice(&[name, b" "].concat());
            }
            header.extend_from_slice(tag);
            if !self.pid.is_empty() {
                header.extend_from_slice(format!("[{}]", self.pid).as_bytes());
            }
            header.extend_from_slice(b": ");
            return Ok(header);
        };
        let stamp = if time {
            bu_syslog::stamp(true)?
        } else {
            String::new()
        };
        let host = if host { &self.host[..] } else { b"" };
        let mut header = [&start[..], b"1 "].concat();
        for field in [
            stamp.as_bytes(),
            host,
            tag,
            self.pid.as_bytes(),
            self.message_id,
        ] {
            header.extend_from_slice(if field.is_empty() { b"-" } else { field });
            header.push(b' ');
        }
        let own = self.data.iter().any(|(id, _)| *id == b"timeQuality");
        let mut data = Vec::new();
        if time && quality && !own {
            let mut clock = Timex::default();
            let known = adjtimex(&mut clock).is_ok();
            data = clock_quality(known.then_some(clock)).into_bytes();
        }
        for (id, parameters) in self.data.iter().filter(|(_, p)| !p.is_empty()) {
            data.push(b'[');
            data.extend_from_slice(id);
            for parameter in parameters {
                data.extend_from_slice(&[b" ", *parameter].concat());
            }
            data.push(b']');
        }
        header.extend_from_slice(if data.is_empty() { b"-" } else { &data });
        header.push(b' ');
        Ok(header)
    }

    fn log(&mut self, priority: u8, body: &[u8]) -> io::Result<()> {
        let mut message = [&self.header(priority)?[..], body].concat();
        if self.counted {
            message = [format!("{} ", message.len()).as_bytes(), &message].concat();
        }
        if self.stderr {
            bu_sys::messages().write_all(&[&message[..], b"\n"].concat())?;
        }
        let Some(target) = &mut self.target else {
            return Ok(());
        };
        if !target.native() {
            return target.send(&message);
        }
        let mut name = self.tag.as_bytes().to_vec();
        if !self.pid.is_empty() {
            name.extend_from_slice(format!("[{}]", self.pid).as_bytes());
        }
        bu_syslog::local(priority, &name, body)
    }

    /// The priority at the start of a line, and the rest of the line.
    fn prefix<'b>(&self, line: &'b [u8]) -> (u8, &'b [u8]) {
        let found = line.strip_prefix(b"<").and_then(|rest| {
            let end = rest.iter().take(4).position(|&b| b == b'>')?;
            let digits = &rest[..end];
            if !digits.iter().all(u8::is_ascii_digit) {
                return None;
            }
            let number = digits.iter().fold(0, |n, b| n * 10 + u32::from(b - b'0'));
            let number = u8::try_from(number).ok().filter(|n| *n < 192)?;
            Some((number, &rest[end + 1..]))
        });
        match found {
            // Without a facility there, it is that of -p.
            Some((level, rest)) if level < 8 => (self.priority & !7 | level, rest),
            Some(found) => found,
            None => (self.priority, line),
        }
    }

    /// Log each line, or the parts of one that is too long.
    fn lines(
        &mut self,
        mut input: impl BufRead,
        limit: usize,
        prefixed: bool,
        skip: bool,
    ) -> io::Result<()> {
        let mut row = Vec::new();
        let mut start = true;
        let mut priority = self.priority;
        loop {
            // <191> is the longest prefix.
            let want = limit + if start && prefixed { 5 } else { 0 };
            let more = want.saturating_sub(row.len()) as u64;
            input.by_ref().take(more).read_until(b'\n', &mut row)?;
            let mut ended = row.last() == Some(&b'\n');
            if ended {
                row.pop();
            }
            let next = if ended {
                None
            } else {
                input.fill_buf()?.first().copied()
            };
            let last = !ended && next.is_none();
            if next == Some(b'\n') {
                input.consume(1);
                ended = true;
            }
            if last && start && row.is_empty() {
                return Ok(());
            }
            if start && prefixed {
                let (found, rest) = self.prefix(&row);
                (priority, row) = (found, rest.to_vec());
            }
            if start && skip && (ended || last) && row.is_empty() {
                if last {
                    return Ok(());
                }
                continue;
            }
            while row.len() > limit {
                self.log(priority, &row[..limit])?;
                row.drain(..limit);
            }
            // A part that is not full waits for the rest of its line.
            if ended || last || row.len() == limit {
                self.log(priority, &row)?;
                row.clear();
            }
            if last {
                return Ok(());
            }
            start = ended;
        }
    }

    /// Log the words, as many in one message as there is room for.
    fn words(&mut self, words: &[&OsStr], limit: usize) -> io::Result<()> {
        let mut body = Vec::new();
        for word in words {
            let bytes = word.as_bytes();
            if !body.is_empty() {
                if body.len() + 1 + bytes.len() > limit {
                    self.log(self.priority, &body)?;
                    body.clear();
                } else {
                    body.push(b' ');
                }
            }
            body.extend_from_slice(&bytes[..bytes.len().min(limit)]);
        }
        if body.is_empty() {
            return Ok(());
        }
        self.log(self.priority, &body)
    }
}

fn open(path: &OsStr) -> io::Result<Box<dyn BufRead>> {
    let file = File::open(path).map_err(|e| {
        let why = bu_diag::file_error(&e).into_bytes();
        exact([b"file ", path.as_bytes(), b": ", &why].concat())
    })?;
    Ok(Box::new(BufReader::new(file)))
}

fn run(p: &Parsed<'_>) -> io::Result<u8> {
    let mut tag = std::env::var_os("LOGNAME")
        .or_else(|| bu_sys::owner_name(bu_sys::user_ids().0))
        .unwrap_or_else(|| "logger".into());
    let mut priority = 13;
    let mut pid = String::new();
    let mut form = None;
    let (mut stderr, mut act, mut skip) = (false, true, false);
    let (mut counted, mut prefixed) = (false, false);
    let mut limit = LIMIT;
    let mut kind = None;
    let (mut path, mut host, mut port) = (None, None, None);
    let mut errors = None;
    let mut file = None;
    let mut journal = None;
    let mut message_id: &[u8] = b"";
    let mut data: Vec<Element<'_>> = Vec::new();
    for o in &p.options {
        let v = o.value.unwrap_or_default();
        let bytes = v.as_bytes();
        match o.name {
            "tag" => v.clone_into(&mut tag),
            "priority" => {
                priority = bu_syslog::priority(bytes).ok_or_else(|| priority_error(bytes))?;
            }
            "pid" => pid = std::process::id().to_string(),
            "id" => {
                pid = match o.value {
                    None => std::process::id().to_string(),
                    Some(id) => {
                        let id = id.to_str().and_then(|s| s.parse::<u32>().ok());
                        id.ok_or_else(|| quoted("failed to parse id", bytes))?
                            .to_string()
                    }
                }
            }
            "stderr" => stderr = true,
            "no-act" => act = false,
            "octet-count" => counted = true,
            "prio-prefix" => prefixed = true,
            "size" => {
                limit = bu_intarg::size(v).map_err(|bad| {
                    let why = match bad {
                        bu_intarg::Bad::Range => "Numerical result out of range",
                        _ => "Invalid argument",
                    };
                    let text = [b"failed to parse message size: '", bytes, b"': "].concat();
                    exact([&text, why.as_bytes()].concat())
                })?;
                if limit == 0 {
                    return Err(failed("a message size of zero leaves nothing to log"));
                }
            }
            "socket" => path = Some(PathBuf::from(v)),
            "server" => host = Some(bytes.to_vec()),
            "port" => port = Some(bytes.to_vec()),
            "udp" => kind = Some(Kind::Datagrams),
            "tcp" => kind = Some(Kind::Stream),
            "file" => file = Some(v),
            "skip-empty" => skip = true,
            "journald" => journal = Some(o.value),
            "socket-errors" => {
                errors = match bytes {
                    b"on" => Some(true),
                    b"off" => Some(false),
                    b"auto" => None,
                    _ => {
                        let text = b"logger: invalid argument: ";
                        let end = b": using automatic errors\n";
                        let _ = io::stderr().write_all(&[text, bytes, end].concat());
                        None
                    }
                }
            }
            "rfc3164" => form = Some(Form::Old),
            "rfc5424" => form = Some(Form::new(bytes)),
            "msgid" if bytes.contains(&b' ') => {
                return Err(failed("--msgid cannot contain space"));
            }
            "msgid" => message_id = bytes,
            "sd-id" => {
                if !is_id(bytes) {
                    return Err(quoted("invalid structured data ID", bytes));
                }
                if data.iter().any(|(id, _)| *id == bytes) {
                    let text = [b"structured data ID '", bytes, b"' is not unique"].concat();
                    return Err(exact(text));
                }
                data.push((bytes, Vec::new()));
            }
            "sd-param" => {
                let Some((_, parameters)) = data.last_mut() else {
                    let text = b"--sd-id was not specified for --sd-param ";
                    return Err(exact([text, bytes].concat()));
                };
                if !is_parameter(bytes) {
                    return Err(quoted("invalid structured data parameter", bytes));
                }
                parameters.push(bytes);
            }
            _ => (),
        }
    }
    if let Some(file) = journal {
        let input = match file {
            Some(file) => {
                let input = File::open(file).map_err(|e| {
                    let why = bu_diag::file_error(&e).into_bytes();
                    exact([b"cannot open ", file.as_bytes(), b": ", &why].concat())
                })?;
                Box::new(BufReader::new(input)) as Box<dyn BufRead>
            }
            None => Box::new(io::stdin().lock()),
        };
        return journal::write(input, act, stderr).map(|()| 0);
    }
    if priority < 8 {
        priority += 8;
    }
    let form = form.unwrap_or(if host.is_some() {
        Form::new(b"")
    } else {
        Form::Local
    });
    if matches!(form, Form::New { .. }) && tag.len() > 48 {
        let text = [b"tag '", tag.as_bytes(), b"' is too long"].concat();
        return Err(exact(text));
    }
    let file = file.map(open).transpose()?;
    let place = match (host, path) {
        (Some(host), _) => Place::Server(host, port),
        (None, Some(path)) => Place::Socket(path),
        (None, None) => target::usual(),
    };
    // Whoever watches the messages, or only tries them, is told that there is no log.
    let watched = stderr || !act;
    let strict = errors.unwrap_or_else(|| watched || Path::new("/run/systemd/system").is_dir());
    let mut target = Target::new(place, kind, strict, counted)?;
    // Once the log was there, only --socket-errors=on ends the program at a lost message.
    target.strict = errors == Some(true);
    let limit = usize::try_from(limit).unwrap_or(usize::MAX - 8);
    let mut logger = Logger {
        priority,
        tag,
        pid,
        form,
        message_id,
        data,
        host: bu_sys::system_fields()?[1].as_bytes().to_vec(),
        counted,
        stderr,
        target: act.then_some(target),
    };
    if !p.operands.is_empty() {
        if file.is_some() {
            let text = "--file <file> and <message> are mutually exclusive; file is ignored";
            let _ = writeln!(io::stderr(), "logger: {text}");
        }
        logger.words(&p.operands, limit)?;
    } else if let Some(file) = file {
        logger.lines(file, limit, prefixed, skip)?;
    } else {
        logger.lines(io::stdin().lock(), limit, prefixed, skip)?;
    }
    Ok(u8::from(logger.target.is_some_and(|target| target.lost)))
}

/// What RFC 5424, section 7.1, tells of the clock: how many microseconds it can be wrong,
/// if a time server disciplines it. Breenix does not say by how much, and has 0 there.
fn clock_quality(clock: Option<Timex>) -> String {
    let synced = clock.filter(|clock| clock.status & Timex::UNSYNCHRONIZED == 0);
    let accuracy = match synced.map(|clock| clock.max_error) {
        Some(error @ 1..) => format!(" syncAccuracy=\"{error}\""),
        _ => String::new(),
    };
    let synced = u8::from(synced.is_some());
    format!("[timeQuality tzKnown=\"1\" isSynced=\"{synced}\"{accuracy}]")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As logger 2.41 writes it for the same answers of the kernel.
    #[test]
    fn the_clock_says_how_wrong_it_can_be() {
        let clock = |status, max_error| {
            clock_quality(Some(Timex {
                status,
                max_error,
                ..Default::default()
            }))
        };
        let start = "[timeQuality tzKnown=\"1\" isSynced=";
        assert_eq!(clock(1, 777), format!("{start}\"1\" syncAccuracy=\"777\"]"));
        assert_eq!(clock(0x41, 777), format!("{start}\"0\"]"));
        assert_eq!(clock_quality(None), format!("{start}\"0\"]"));
    }

    #[test]
    fn structured_data() {
        for id in ["meta", "origin", "timeQuality", "zoo@123", "a@1.2.3"] {
            assert!(is_id(id.as_bytes()), "{id}");
        }
        for id in ["", "zoo", "zoo@", "@1", "z o@1", "zoo@x", "zoo@1.", "a]@1"] {
            assert!(!is_id(id.as_bytes()), "{id}");
        }
        for data in ["a=\"\"", "a=\"x y\"", r#"a="\"\]\\""#] {
            assert!(is_parameter(data.as_bytes()), "{data}");
        }
        for data in [
            "a",
            "a=",
            "a=\"",
            "=\"x\"",
            "a=x",
            r#"a="x\""#,
            r#"a="x\y""#,
            "a=\"]\"",
        ] {
            assert!(!is_parameter(data.as_bytes()), "{data}");
        }
    }
}
