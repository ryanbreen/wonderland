//! What goes to a FastCGI application and what comes back: the records of the FastCGI
//! Specification, version 1.0 (<https://fastcgi-archives.github.io/FastCGI_Specification.html>),
//! whose sections are named here. Each connection has one request at a time, with the number 1.
use crate::{
    caching::{is_ours, Caching},
    conf::Settings,
    log::shown,
    proxy::{Head, Wrong},
    serve::Exchange,
    units,
    value::{Pattern, Value},
};
use std::collections::HashMap;

/// The types of records: section 8.
const BEGIN_REQUEST: u8 = 1;
const END_REQUEST: u8 = 3;
const PARAMS: u8 = 4;
pub const STDIN: u8 = 5;
const STDOUT: u8 = 6;
const STDERR: u8 = 7;
const VERSION: u8 = 1;
const RESPONDER: u8 = 1;
const KEEP_CONN: u8 = 1;
const HEADER: usize = 8;
/// The largest content of a record that is written here. It is a multiple of 8 bytes, as section
/// 3.3 recommends, so that only the last one of a stream needs padding.
const LARGEST: usize = 0x8000;

/// A line of fastcgi_param.
pub struct Param {
    pub name: Vec<u8>,
    pub value: Value,
    /// Whether an empty value goes without the whole parameter.
    pub needs_value: bool,
}
/// What a name in fastcgi_split_path_info and fastcgi_index makes of a path.
pub struct Script<'a> {
    pub index: Option<&'a [u8]>,
    pub split: Option<&'a Pattern>,
}
impl Script<'_> {
    /// The values of $fastcgi_script_name and $fastcgi_path_info.
    pub fn of(&self, path: &[u8]) -> (Vec<u8>, Vec<u8>) {
        if let Some(groups) = self.split.and_then(|split| split.captures(path)) {
            let group = |number: usize| {
                let place = groups.get(number).cloned().flatten();
                place.map(|place| path[place].to_vec()).unwrap_or_default()
            };
            return (group(1), group(2));
        }
        let index = self.index.filter(|_| path.ends_with(b"/"));
        ([path, index.unwrap_or_default()].concat(), Vec::new())
    }
}

fn record(out: &mut Vec<u8>, kind: u8, content: &[u8]) {
    let padding = content.len().wrapping_neg() % 8;
    let [high, low] = (content.len() as u16).to_be_bytes();
    out.extend([VERSION, kind, 0, 1, high, low, padding as u8, 0]);
    out.extend(content);
    out.resize(out.len() + padding, 0);
}
/// A part of a stream, in as many records as it needs. Nothing in it ends the stream.
pub fn stream(out: &mut Vec<u8>, kind: u8, content: &[u8]) {
    for part in content.chunks(LARGEST) {
        record(out, kind, part);
    }
}
pub fn end_stream(out: &mut Vec<u8>, kind: u8) {
    record(out, kind, b"");
}
/// A name and its value: section 3.4.
fn pair(out: &mut Vec<u8>, name: &[u8], value: &[u8]) {
    for size in [name.len(), value.len()] {
        match size {
            0..=127 => out.push(size as u8),
            _ => out.extend((size as u32 | 1 << 31).to_be_bytes()),
        }
    }
    out.extend(name);
    out.extend(value);
}

/// Follows the records of an answer.
#[derive(Default)]
pub struct Records {
    /// The bytes that came, up to the beginning of a record or of a part of its content.
    input: Vec<u8>,
    /// The type of the present record, and how much of its content and of its padding follows.
    kind: u8,
    left: usize,
    padding: usize,
    /// What the present record of STDERR has so far.
    error: Vec<u8>,
    /// Whether STDOUT is over, and whether the request is.
    has_all: bool,
    is_over: bool,
    /// What is wrong with a record. Nothing behind it counts.
    fault: Option<String>,
}
impl Records {
    /// Where more bytes of the connection go.
    pub fn end(&mut self) -> &mut Vec<u8> {
        &mut self.input
    }
    /// Take what came apart. The content of STDOUT goes to `out`, and the texts of STDERR come
    /// back, each with the size that `out` had by then.
    pub fn take(&mut self, out: &mut Vec<u8>) -> Vec<(usize, Vec<u8>)> {
        let mut errors = Vec::new();
        let mut at = 0;
        while self.fault.is_none() && !self.is_over {
            let rest = &self.input[at..];
            if self.left > 0 {
                let count = self.left.min(rest.len());
                match self.kind {
                    STDOUT => out.extend(&rest[..count]),
                    STDERR => self.error.extend(&rest[..count]),
                    _ => (),
                }
                self.left -= count;
                at += count;
                if self.left > 0 {
                    break;
                }
                if self.kind == STDERR {
                    errors.push((out.len(), std::mem::take(&mut self.error)));
                }
                continue;
            }
            if self.padding > 0 {
                let count = self.padding.min(rest.len());
                self.padding -= count;
                at += count;
                if self.padding > 0 {
                    break;
                }
                continue;
            }
            // An end of the request counts once all of its record is here.
            if self.kind == END_REQUEST {
                self.is_over = true;
                break;
            }
            let Some((header, _)) = rest.split_first_chunk::<HEADER>() else {
                break;
            };
            at += HEADER;
            self.begin(*header);
        }
        self.input.drain(..at);
        errors
    }
    /// Look at the header of a record: section 3.3.
    fn begin(&mut self, header: [u8; HEADER]) {
        let [version, kind, id_high, id_low, high, low, padding, _] = header;
        let size = usize::from(u16::from_be_bytes([high, low]));
        let fault = match () {
            () if version != VERSION => {
                format!("upstream sent unsupported FastCGI protocol version: {version}")
            }
            () if !matches!(kind, STDOUT | STDERR | END_REQUEST) => {
                format!("upstream sent invalid FastCGI record type: {kind}")
            }
            () if id_high != 0 => {
                format!("upstream sent unexpected FastCGI request id high byte: {id_high}")
            }
            () if id_low != 1 => {
                format!("upstream sent unexpected FastCGI request id low byte: {id_low}")
            }
            () => {
                (self.kind, self.left, self.padding) = (kind, size, usize::from(padding));
                self.has_all |= kind == STDOUT && size == 0;
                return;
            }
        };
        self.fault = Some(fault);
    }
    /// Whether the application has said all: at the end of its output or of the request.
    pub fn has_all(&self) -> bool {
        self.has_all || self.is_over
    }
    /// Whether it has said that the request is over, too.
    pub fn is_over(&self) -> bool {
        self.is_over
    }
    /// Whether another request can have the connection.
    pub fn is_free(&self) -> bool {
        self.is_over && self.input.is_empty()
    }
    /// Why no head comes, if what is here has no whole one.
    pub fn no_head(&self) -> Option<String> {
        match self.fault.clone() {
            None if self.has_all => Some("upstream prematurely closed FastCGI stdout".into()),
            None if self.is_over => {
                let kind = END_REQUEST;
                Some(format!("upstream sent unexpected FastCGI record: {kind}"))
            }
            fault => fault,
        }
    }
    pub fn fault(&self) -> Option<&str> {
        self.fault.as_deref()
    }
}

impl Head {
    /// Read the head of an answer as a program of CGI writes it (RFC 3875 section 6), if all of
    /// it is there, and say how many bytes it has.
    pub fn of_cgi(input: &[u8]) -> Result<Option<(Self, usize)>, Wrong> {
        let mut head = Self {
            is_of_program: true,
            ..Self::default()
        };
        let mut at = 0;
        loop {
            let Some(size) = input[at..].iter().position(|byte| *byte == b'\n') else {
                return Ok(None);
            };
            let line = &input[at..at + size];
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            // Some programs begin as if they were servers.
            let is_status_line = at == 0 && line.starts_with(b"HTTP/");
            at += size + 1;
            if line.is_empty() {
                break;
            }
            if !is_status_line {
                head.line(line)?;
            }
        }
        // The body has a frame of its own.
        head.is_chunked = false;
        let status = head.field("status").map(<[u8]>::to_vec);
        (head.status, head.reason) = match status {
            None if head.field("location").is_some() => (302, Vec::new()),
            None => (200, Vec::new()),
            Some(text) => {
                let code = text.split_at_checked(3).and_then(|(code, reason)| {
                    let code = units::number(code)?;
                    let is_right = matches!(reason.first(), None | Some(b' '));
                    // An interim answer cannot come this way, since only one head does.
                    (is_right && code >= 200).then(|| (code as u16, reason.trim_ascii()))
                });
                let (code, reason) = code
                    .ok_or_else(|| format!("upstream sent invalid status \"{}\"", shown(&text)))?;
                (code, reason.into())
            }
        };
        if head.reason.is_empty() {
            head.reason = crate::pages::reason(head.status).into();
        }
        Ok(Some((head, at)))
    }
}

/// The name of the parameter for a field of a request: RFC 3875 section 4.1.18.
fn param_of(lower: &[u8]) -> Vec<u8> {
    let plain = |byte: &u8| match byte {
        b'-' => b'_',
        byte => byte.to_ascii_uppercase(),
    };
    b"HTTP_"
        .iter()
        .copied()
        .chain(lower.iter().map(plain))
        .collect()
}

impl Exchange {
    /// All that goes to an application before the body of the request: the beginning, and the
    /// parameters.
    pub fn fastcgi_head(&mut self, settings: &Settings, cache: Option<&Caching>) -> Vec<u8> {
        let mut params: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        for param in settings.fastcgi.param.iter() {
            let value = self.expand(&param.value);
            if !(param.needs_value && value.is_empty()) {
                params.push((param.name.clone(), value));
            }
        }
        let own: Vec<&[u8]> = settings
            .fastcgi
            .param
            .iter()
            .map(|own| &own.name[..])
            .collect();
        // Fields of one name make one parameter. A request can have thousands of them.
        let mut places: HashMap<Vec<u8>, usize> = HashMap::new();
        for (name, value) in cache.map(|own| own.questions(self)).unwrap_or_default() {
            let name = param_of(name);
            if !own.contains(&&name[..]) {
                params.push((name, value.into()));
            }
        }
        if settings.fastcgi.pass_request_headers {
            for (name, value) in self.request.fields() {
                // HTTP_PROXY is how many programs learn of a proxy for their own requests, and no
                // client has a say in that.
                if name == b"proxy" || cache.is_some() && is_ours(name) {
                    continue;
                }
                let by: &[u8] = if name == b"cookie" { b"; " } else { b", " };
                let name = param_of(name);
                if own.contains(&&name[..]) {
                    continue;
                }
                match places.get(&name) {
                    Some(place) => params[*place].1.extend([by, value].concat()),
                    None => {
                        places.insert(name.clone(), params.len());
                        params.push((name, value.into()));
                    }
                }
            }
        }
        let mut content = Vec::with_capacity(1024);
        for (name, value) in &params {
            pair(&mut content, name, value);
        }
        let mut out = Vec::with_capacity(content.len() + 64);
        let flags = if settings.fastcgi_keep_conn {
            KEEP_CONN
        } else {
            0
        };
        record(
            &mut out,
            BEGIN_REQUEST,
            &[0, RESPONDER, flags, 0, 0, 0, 0, 0],
        );
        stream(&mut out, PARAMS, &content);
        end_stream(&mut out, PARAMS);
        out
    }
}

#[test]
fn records_of_an_answer() {
    let mut whole = Vec::new();
    record(&mut whole, STDERR, b"a warning");
    record(&mut whole, STDOUT, b"Status: 404\n\nab");
    record(&mut whole, STDOUT, b"c");
    record(&mut whole, STDERR, b"another");
    end_stream(&mut whole, STDOUT);
    record(&mut whole, END_REQUEST, &[0; 8]);
    // Whole, and one byte after the other.
    for step in [whole.len(), 1] {
        let (mut records, mut out, mut errors) = (Records::default(), Vec::new(), Vec::new());
        for part in whole.chunks(step) {
            assert!(!records.is_over && records.no_head().is_none() || records.has_all);
            records.end().extend(part);
            errors.extend(records.take(&mut out));
        }
        assert_eq!(
            (&out[..], &errors[..]),
            (
                &b"Status: 404\n\nabc"[..],
                &[(0, b"a warning".to_vec()), (16, b"another".to_vec())][..]
            )
        );
        assert!(records.is_free() && records.fault().is_none());
        let (head, size) = Head::of_cgi(&out).unwrap().unwrap();
        assert_eq!((head.status, size), (404, 13));
        assert_eq!(head.reason, b"Not Found");
    }
    // What comes behind the end is for nobody, and neither is an answer to another request.
    let mut records = Records::default();
    records.end().extend([&whole[..], b"x"].concat());
    records.take(&mut Vec::new());
    assert!(records.has_all() && !records.is_free());
    for (place, value) in [(0, 2), (1, 10), (2, 1), (3, 2)] {
        let mut other = whole.clone();
        other[place] = value;
        let (mut records, mut out) = (Records::default(), Vec::new());
        records.end().extend(other);
        records.take(&mut out);
        assert!(records.fault().is_some() && out.is_empty() && !records.has_all());
    }
}
#[test]
fn heads_of_programs() {
    let read = |text: &str| Head::of_cgi(text.as_bytes());
    let status = |text: &str| {
        let (head, _) = read(text).unwrap().unwrap();
        (head.status, String::from_utf8(head.reason).unwrap())
    };
    assert_eq!(status("\r\n"), (200, "OK".into()));
    assert_eq!(
        status("Location: /a\n\n"),
        (302, "Moved Temporarily".into())
    );
    assert_eq!(
        status("Location: /a\nStatus: 201 New one\n\n"),
        (201, "New one".into())
    );
    assert_eq!(
        status("HTTP/1.1 500 X\nTransfer-Encoding: chunked\n\n"),
        (200, "OK".into())
    );
    assert_eq!(read("Status: 200\n"), Ok(None));
    for bad in [
        "Status: 99\n\n",
        "Status: 101 a\n\n",
        "Status: 2000\n\n",
        "Status:\n\n",
        "text\n\n",
    ] {
        assert!(read(bad).is_err(), "{bad:?}");
    }
}
#[test]
fn sizes_of_parameters() {
    let mut out = Vec::new();
    pair(&mut out, b"a", &[b'v'; 128]);
    assert_eq!(out[..7], [1, 128, 0, 0, 128, b'a', b'v']);
    out.clear();
    stream(&mut out, STDIN, &vec![1; LARGEST + 1]);
    assert_eq!(out.len(), LARGEST + 3 * HEADER);
    assert_eq!(out[HEADER + LARGEST..][..HEADER], [1, 5, 0, 1, 0, 1, 7, 0]);
}
