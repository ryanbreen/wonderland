//! What a transfer did, and the texts of -w about it.
use super::{
    address::{self, Parts},
    console,
    options::Options,
    split,
    variable::json,
    Error,
};
use bu_http::url::Url;
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    sync::{atomic::AtomicBool, Arc},
    time::{Duration, Instant},
};

pub(crate) struct Report {
    /// When the transfer began, and its last request.
    pub(crate) start: Instant,
    /// When the turn of the transfer came.
    pub(crate) since: Instant,
    pub(crate) hop: Instant,
    /// Points in time after the start, each a sum over the redirects.
    pub(crate) lookup: Duration,
    pub(crate) connect: Duration,
    pub(crate) secure: Duration,
    pub(crate) ready: Duration,
    pub(crate) sent: Duration,
    pub(crate) first: Duration,
    /// The time of the requests before the last one.
    pub(crate) redirect: Duration,
    pub(crate) total: Duration,
    /// The address of the last server, or the name of a Unix socket.
    pub(crate) remote: (Vec<u8>, u16),
    pub(crate) local: (Vec<u8>, u16),
    /// How many connections the transfer made, and the last one's number.
    pub(crate) connects: usize,
    pub(crate) connection: Option<u64>,
    /// The version of HTTP of the last reply.
    pub(crate) version: &'static str,
    pub(crate) content_type: Option<Vec<u8>>,
    pub(crate) failure: Option<Error>,
    /// The trace has all that there is to say about the failure.
    pub(crate) heard: bool,
    /// The server refused the connection, which --retry-connrefused forgives.
    pub(crate) refused: bool,
    /// Set once another connection is faster than the one that begins.
    pub(crate) rival: Option<Arc<AtomicBool>>,
    pub(crate) status: u16,
    /// The status of a proxy's reply to CONNECT.
    pub(crate) tunnel: u16,
    pub(crate) size: u64,
    pub(crate) uploaded: u64,
    /// The bytes of all the headers, in both directions.
    pub(crate) answered: u64,
    pub(crate) asked: u64,
    /// The header of the last reply.
    pub(crate) header: Vec<u8>,
    /// How many bytes of the header the trace has already.
    pub(crate) told: usize,
    /// How much of the body went out, if a reply came before the rest.
    pub(crate) stopped: Option<u64>,
    /// The way of a login that the server refused, until -v shows it.
    pub(crate) wrong: Option<&'static str>,
    /// The size of the body, if the server gave it.
    pub(crate) expected: Option<u64>,
    /// Whether the transfer knows the address of a server.
    pub(crate) reached: bool,
    /// The time ran out while it waited for the connection of another transfer.
    pub(crate) waited: bool,
    pub(crate) hops: u64,
    pub(crate) retries: u64,
    /// The method of a request that changes something and that a server accepted (see `accept`). It must not go out again.
    pub(crate) taken: Option<Vec<u8>>,
    pub(crate) method: Vec<u8>,
    pub(crate) referer: Option<Vec<u8>>,
    pub(crate) scheme: Option<&'static str>,
    /// The URL of the command line, and the last one.
    pub(crate) given: Vec<u8>,
    pub(crate) effective: Vec<u8>,
    /// Where the reply leads when -L does not follow it.
    pub(crate) elsewhere: Option<Vec<u8>>,
    pub(crate) url: Option<Url>,
    pub(crate) proxied: bool,
    /// What is wrong with the certificate of the server, and with that of an
    /// HTTPS proxy: numbers of verify(1ssl), of which 0 is that all is well.
    pub(crate) verdicts: (u8, u8),
    /// The certificates that came with the last one.
    pub(crate) certificates: Vec<Vec<u8>>,
    /// The bytes that the server took ahead of the handshake. Those that it
    /// refused count below 0.
    pub(crate) early: i64,
    pub(crate) file: Option<Vec<u8>>,
    /// The directory of an FTP server after the login.
    pub(crate) entry: Option<Vec<u8>>,
    /// Whether the trace has the end of the transfer already.
    pub(crate) ended: bool,
    pub(crate) number: u64,
    pub(crate) id: u64,
    /// What --etag-save keeps once the transfer is done.
    pub(crate) tag: Option<Vec<u8>>,
    /// Seconds that the server asks for before another try.
    pub(crate) wait: Option<u64>,
    /// When the file last changed, in seconds since 1970.
    pub(crate) modified: Option<i64>,
}
impl Report {
    pub(crate) fn new(given: &[u8]) -> Self {
        let now = Instant::now();
        let none = Duration::ZERO;
        Self {
            start: now,
            since: now,
            hop: now,
            lookup: none,
            connect: none,
            secure: none,
            ready: none,
            sent: none,
            first: none,
            redirect: none,
            total: none,
            remote: (Vec::new(), 0),
            local: (Vec::new(), 0),
            connects: 0,
            connection: None,
            version: "0",
            content_type: None,
            failure: None,
            heard: false,
            refused: false,
            rival: None,
            status: 0,
            tunnel: 0,
            size: 0,
            uploaded: 0,
            answered: 0,
            asked: 0,
            header: Vec::new(),
            told: 0,
            stopped: None,
            wrong: None,
            expected: None,
            reached: false,
            waited: false,
            hops: 0,
            retries: 0,
            taken: None,
            method: b"GET".to_vec(),
            referer: None,
            scheme: None,
            given: given.to_vec(),
            effective: given.to_vec(),
            elsewhere: None,
            url: None,
            proxied: false,
            verdicts: (0, 0),
            certificates: Vec::new(),
            early: 0,
            file: None,
            entry: None,
            ended: false,
            number: 0,
            id: 0,
            tag: None,
            wait: None,
            modified: None,
        }
    }
    /// The milliseconds of the current request, for error messages.
    pub(crate) fn spent(&self) -> u128 {
        self.hop.elapsed().as_millis()
    }
    /// Remember a request that changes something if the status says that the server accepted it. One that
    /// only names another server for the same request (307 and 308) has done nothing with it.
    pub(crate) fn accept(&mut self) {
        let safe = matches!(&self.method[..], b"GET" | b"HEAD" | b"OPTIONS" | b"TRACE");
        if matches!(self.status, 200..=299 | 301..=303) && !safe {
            self.taken = Some(self.method.clone());
        }
    }
}

/// The names of the variables, as %{json} sorts them.
const NAMES: [&str; 65] = [
    "certs",
    "conn_id",
    "content_type",
    "errormsg",
    "exitcode",
    "filename_effective",
    "ftp_entry_path",
    "http_code",
    "http_connect",
    "http_version",
    "local_ip",
    "local_port",
    "method",
    "num_certs",
    "num_connects",
    "num_headers",
    "num_redirects",
    "num_retries",
    "proxy_ssl_verify_result",
    "proxy_used",
    "redirect_url",
    "referer",
    "remote_ip",
    "remote_port",
    "response_code",
    "scheme",
    "size_download",
    "size_header",
    "size_request",
    "size_upload",
    "speed_download",
    "speed_upload",
    "ssl_verify_result",
    "time_appconnect",
    "time_connect",
    "time_namelookup",
    "time_posttransfer",
    "time_pretransfer",
    "time_queue",
    "time_redirect",
    "time_starttransfer",
    "time_total",
    "tls_earlydata",
    "url",
    "url.fragment",
    "url.host",
    "url.options",
    "url.password",
    "url.path",
    "url.port",
    "url.query",
    "url.scheme",
    "url.user",
    "url.zoneid",
    "url_effective",
    "urle.fragment",
    "urle.host",
    "urle.options",
    "urle.password",
    "urle.path",
    "urle.port",
    "urle.query",
    "urle.scheme",
    "urle.user",
    "urle.zoneid",
];

enum Value {
    Text(Option<Vec<u8>>),
    Number(i64),
    /// A status, in three digits outside of JSON.
    Status(u16),
    Time(Duration),
}
use Value::*;

fn piece(url: &[u8], name: &str) -> Option<Vec<u8>> {
    let mut parts = Parts::read(None, url);
    let bad = url.iter().any(|b| *b <= b' ' || *b == 127);
    // A wrong URL has no parts.
    let fine = match &parts.scheme[..] {
        b"file" => address::local(&Options::default(), &mut parts.clone()).is_ok(),
        _ => parts.check().is_ok(),
    };
    if bad || !fine {
        return None;
    }
    let login = |second: bool| {
        let login = parts.login.as_deref()?;
        let (user, secret) = split(login, b':');
        match second {
            true => login.contains(&b':').then(|| secret.to_vec()),
            false => Some(user.to_vec()),
        }
    };
    match name {
        "fragment" => parts.fragment,
        "host" => Some(parts.host).filter(|host| !host.is_empty()),
        "password" => login(true),
        "path" => match Url::parse_typed(&[b"http://h", &parts.path[..]].concat()) {
            Ok(url) => Some(url.path().to_vec()),
            Err(_) => Some(parts.path),
        },
        "port" => parts.number().map(|port| port.to_string().into()),
        "query" => parts.query,
        "scheme" => Some(parts.scheme),
        "user" => login(false),
        "zoneid" => parts.zone,
        _ => None,
    }
}

/// A header without the ends of the lines that go on in one that starts with a blank (RFC 9112
/// section 5.2).
pub(crate) fn unfolded(header: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    for line in header.split_inclusive(|b| *b == b'\n') {
        if matches!(line.first(), Some(b' ' | b'\t')) {
            out.truncate(out.trim_ascii_end().len());
            out.push(b' ');
            let blanks = line.iter().take_while(|b| matches!(b, b' ' | b'\t'));
            out.extend(&line[blanks.count()..]);
        } else {
            out.extend(line);
        }
    }
    out
}

impl Report {
    /// The fields of the last header.
    fn fields(&self) -> impl Iterator<Item = (&[u8], &[u8])> {
        let lines = self.header.split(|b| *b == b'\n').skip(1);
        let fields = lines.filter(|line| line.contains(&b':'));
        fields.map(|line| {
            let (name, value) = split(line, b':');
            (name, value.trim_ascii())
        })
    }
    /// Those that a server sent. A file only has fields to count, and the
    /// reference counts those of RTSP too, but does not show them.
    fn told(&self) -> impl Iterator<Item = (&[u8], &[u8])> {
        self.fields()
            .filter(|_| !matches!(self.scheme, Some("file" | "rtsp")))
    }
    fn value(&self, name: &str) -> Option<Value> {
        if let Some(name) = name.strip_prefix("url.") {
            return Some(Text(piece(&self.given, name)));
        }
        if let Some(name) = name.strip_prefix("urle.") {
            return Some(Text(piece(&self.effective, name)));
        }
        let text = |text: &[u8]| Text(Some(text.to_vec()).filter(|text| !text.is_empty()));
        let size = |n: u64| Number(i64::try_from(n).unwrap_or(i64::MAX));
        let speed = |bytes: u64| {
            let seconds = self.total.as_secs_f64().max(1e-6);
            Number((bytes as f64 / seconds) as i64)
        };
        // As in the reference, a port is -1 while the transfer knows no address.
        let port = |port: u16| match self.remote.0.is_empty() {
            true => Number(-1),
            false => Number(port.into()),
        };
        // There is no connection to a server without an address, or to a file that is not
        // there.
        let failure = self.failure.map(|(code, _)| code);
        let none = matches!(
            (self.scheme, failure),
            (_, Some(5 | 6)) | (Some("file"), Some(37))
        );
        let connection = self.connection.filter(|_| !none);
        Some(match name {
            "certs" => Text(Some(super::shown::certificates(self))),
            "conn_id" => connection.map_or(Number(-1), size),
            "content_type" => Text(self.content_type.clone()),
            "errormsg" => Text(self.failure.map(|(_, text)| text.into())),
            "exitcode" => size(self.failure.map_or(0, |(code, _)| code.into())),
            "filename_effective" => Text(self.file.clone()),
            "ftp_entry_path" => Text(self.entry.clone()),
            "http_code" | "response_code" => Status(self.status),
            "http_connect" => Status(self.tunnel),
            "http_version" => text(self.version.as_bytes()),
            "local_ip" => Text(Some(self.local.0.clone())),
            "local_port" => port(self.local.1),
            "method" => text(&self.method),
            "num_certs" => size(self.certificates.len() as u64),
            "num_connects" => size(self.connects as u64),
            "num_headers" => size(self.fields().count() as u64),
            "num_redirects" => size(self.hops),
            "num_retries" => size(self.retries),
            "proxy_ssl_verify_result" => Number(self.verdicts.1.into()),
            "proxy_used" => size(self.proxied.into()),
            "redirect_url" => Text(self.elsewhere.clone()),
            "referer" => Text(self.referer.clone()),
            "remote_ip" => Text(Some(self.remote.0.clone())),
            "remote_port" => port(self.remote.1),
            "scheme" => Text(self.scheme.map(|scheme| match scheme {
                // As the reference has them.
                "scp" | "sftp" | "ws" | "wss" => scheme.to_ascii_uppercase().into(),
                _ => scheme.into(),
            })),
            "size_download" => size(self.size),
            "size_header" => size(self.answered),
            "size_request" => size(self.asked),
            "size_upload" => size(self.uploaded),
            "speed_download" => speed(self.size),
            "speed_upload" => speed(self.uploaded),
            "ssl_verify_result" => Number(self.verdicts.0.into()),
            "time_appconnect" => Time(self.secure),
            "time_connect" => Time(self.connect),
            "time_namelookup" => Time(self.lookup),
            "time_posttransfer" => Time(self.sent),
            "time_pretransfer" => Time(self.ready),
            "time_queue" => Time(Duration::ZERO),
            "time_redirect" => Time(self.redirect),
            "time_starttransfer" => Time(self.first),
            "time_total" => Time(self.total),
            "url" => text(&self.given),
            "tls_earlydata" => Number(self.early),
            "url_effective" => text(&self.effective),
            "urlnum" => size(self.number),
            "xfer_id" => size(self.id),
            _ => return None,
        })
    }
    /// The header fields as an object, each with the list of its values.
    fn headers(&self) -> Vec<u8> {
        let mut seen: Vec<Vec<u8>> = Vec::new();
        let mut out = b"{".to_vec();
        for (name, _) in self.told() {
            let name = name.to_ascii_lowercase();
            if seen.contains(&name) {
                continue;
            }
            if !seen.is_empty() {
                out.extend(b",\n");
            }
            let same = self.told().filter(|(n, _)| n.eq_ignore_ascii_case(&name));
            let values: Vec<_> = same
                .map(|(_, value)| [b"\"", &json(value)[..], b"\""].concat())
                .collect();
            out.extend([b"\"", &json(&name)[..], b"\":["].concat());
            out.extend(values.join(&b","[..]));
            out.push(b']');
            seen.push(name);
        }
        out.extend(b"\n}");
        out
    }
    fn json(&self) -> Vec<u8> {
        let mut out = b"{".to_vec();
        for name in NAMES.iter().chain(&["urlnum", "xfer_id"]) {
            out.extend(format!("\"{name}\":").bytes());
            match self.value(name) {
                Some(Text(Some(text))) => out.extend([b"\"", &json(&text)[..], b"\""].concat()),
                Some(Text(None)) | None => out.extend(b"null"),
                Some(Number(n)) => out.extend(n.to_string().bytes()),
                Some(Status(n)) => out.extend(n.to_string().bytes()),
                Some(Time(time)) => out.extend(format!("{:.6}", time.as_secs_f64()).bytes()),
            }
            out.push(b',');
        }
        let own = super::request::OWN;
        out.extend(format!("\"curl_version\":\"{own}\"}}").bytes());
        out
    }

    /// Write what the format of -w asks for.
    pub(crate) fn write(&self, mut format: &[u8]) -> io::Result<()> {
        enum To {
            Out,
            Messages,
            File(File),
        }
        let mut to = To::Out;
        let mut out = Vec::new();
        let flush = |to: &mut To, out: &mut Vec<u8>| {
            let text = std::mem::take(out);
            match to {
                To::Out => crate::output::Page::now().write_all(&text),
                To::Messages => {
                    console::say(&text);
                    Ok(())
                }
                To::File(file) => file.write_all(&text),
            }
        };
        while let Some((&byte, tail)) = format.split_first() {
            format = tail;
            let named = |start: &[u8]| {
                let inner = tail.strip_prefix(start)?;
                inner.contains(&b'}').then(|| split(inner, b'}'))
            };
            if byte == b'\\' {
                let Some((&next, rest)) = tail.split_first() else {
                    out.push(b'\\');
                    break;
                };
                format = rest;
                match next {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    _ => out.extend([b'\\', next]),
                }
            } else if byte != b'%' {
                out.push(byte);
            } else if let Some(rest) = tail.strip_prefix(b"%") {
                out.push(b'%');
                format = rest;
            } else if let Some((name, rest)) = named(b"header{") {
                let found = self.told().find(|(n, _)| n.eq_ignore_ascii_case(name));
                out.extend(found.map_or(&b""[..], |(_, value)| value));
                format = rest;
            } else if let Some((name, rest)) = named(b"output{") {
                format = rest;
                let (more, name) = match name.strip_prefix(b">>") {
                    Some(name) => (true, name),
                    None => (false, name),
                };
                let mut how = File::options();
                how.create(true).write(true).append(more).truncate(!more);
                // Without the file, the text goes on where it went before.
                if let Ok(file) = how.open(OsStr::from_bytes(name)) {
                    flush(&mut to, &mut out)?;
                    to = To::File(file);
                }
            } else if let Some((name, rest)) = named(b"{") {
                format = rest;
                match name {
                    b"stdout" | b"stderr" => {
                        flush(&mut to, &mut out)?;
                        to = match name {
                            b"stdout" => To::Out,
                            _ => To::Messages,
                        };
                    }
                    b"onerror" if self.failure.is_none() => break,
                    b"onerror" => {}
                    b"json" => out.extend(self.json()),
                    b"header_json" => out.extend(self.headers()),
                    _ => match std::str::from_utf8(name).ok().and_then(|n| self.value(n)) {
                        Some(Text(text)) => out.extend(text.unwrap_or_default()),
                        Some(Number(n)) => out.extend(n.to_string().bytes()),
                        Some(Status(n)) => out.extend(format!("{n:03}").bytes()),
                        Some(Time(time)) => {
                            out.extend(format!("{:.6}", time.as_secs_f64()).bytes());
                        }
                        None => {
                            let name = String::from_utf8_lossy(name);
                            let text = format!("curl: unknown --write-out variable: '{name}'\n");
                            console::say(text.as_bytes());
                        }
                    },
                }
            } else {
                out.push(b'%');
            }
        }
        flush(&mut to, &mut out)
    }
}

#[test]
fn every_name_has_a_value() {
    let report = Report::new(b"http://u:p@h:1/a?b#c");
    for name in NAMES {
        assert!(report.value(name).is_some(), "{name}");
    }
    let shown = String::from_utf8(report.json()).unwrap();
    assert!(shown.starts_with("{\"certs\":\"\",\"conn_id\":-1,\"content_type\":null,"));
    assert!(shown.contains("\"url.password\":\"p\",\"url.path\":\"/a\",\"url.port\":\"1\""));
    assert!(NAMES.is_sorted());
}
#[test]
fn header_fields_as_an_object() {
    let mut report = Report::new(b"h");
    assert_eq!(report.headers(), b"{\n}");
    report.header = b"HTTP/1.1 200 OK\r\nA: 1\r\nB: \"2\"\r\na:3\r\n\r\n".to_vec();
    assert_eq!(unfolded(&report.header), report.header);
    // The second line of a field can have nothing but blanks.
    assert_eq!(
        unfolded(b"A: 1\r\n \t\r\n 2\r\nB: 3\r\n"),
        b"A: 1 2\r\nB: 3\r\n"
    );
    assert_eq!(unfolded(b"A: 1\r\n \t\r\nB: 3\r\n"), b"A: 1 \r\nB: 3\r\n");
    let want = "{\"a\":[\"1\",\"3\"],\n\"b\":[\"\\\"2\\\"\"]\n}";
    assert_eq!(String::from_utf8(report.headers()).unwrap(), want);
}
