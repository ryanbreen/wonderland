//! The head of a request: RFC 9112, and what the documentation says of buffers, slashes, and
//! names of fields.
use crate::{conf::Settings, log::shown};
use bu_http::fields::Field;

/// A part of the bytes of a request.
type Span = (usize, usize);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Length {
    #[default]
    Nothing,
    Bytes(u64),
    Chunked,
}

/// A request as it came. The names of its fields are in small letters.
#[derive(Clone, Default)]
pub struct Request {
    /// The lines, without what ends them.
    bytes: Vec<u8>,
    line: Span,
    method: Span,
    target: Span,
    fields: Vec<(Span, Span)>,
    /// 9 for HTTP/0.9, 10, 11, and so on.
    pub version: u16,
    is_framed: bool,
    /// The decoded path, and the arguments as they came.
    pub path: Vec<u8>,
    pub args: Option<Vec<u8>>,
    /// The name of the host, from the target or from the field, in small letters.
    pub host: Option<Vec<u8>>,
    /// Whether the target names the host.
    is_absolute: bool,
    pub body: Length,
    /// Whether the connection goes on, as far as the client is concerned.
    pub keeps: bool,
    pub expects: bool,
    /// The bytes of the head and of the body that came.
    pub size: u64,
}
impl Request {
    fn part(&self, span: Span) -> &[u8] {
        &self.bytes[span.0..span.1]
    }
    pub fn line(&self) -> &[u8] {
        self.part(self.line)
    }
    pub fn method(&self) -> &[u8] {
        self.part(self.method)
    }
    pub fn target(&self) -> &[u8] {
        self.part(self.target)
    }
    pub fn fields(&self) -> impl Iterator<Item = (&[u8], &[u8])> {
        let parts = |(name, value): &(Span, Span)| (self.part(*name), self.part(*value));
        self.fields.iter().map(parts)
    }
    /// The names as they came, those in small letters, and the values.
    pub fn raw_fields(&self) -> impl Iterator<Item = (&[u8], &[u8], &[u8])> {
        let parts = |(name, value): &(Span, Span)| {
            let raw = (2 * name.0 - name.1, name.0);
            (self.part(raw), self.part(*name), self.part(*value))
        };
        self.fields.iter().map(parts)
    }
    /// The first field of a name.
    pub fn field(&self, name: &str) -> Option<&[u8]> {
        self.fields()
            .find(|(known, _)| *known == name.as_bytes())
            .map(|(_, value)| value)
    }
    /// Go on without the fields that this picks by their names in small letters.
    pub fn drop_fields(&mut self, is_one: impl Fn(&[u8]) -> bool) {
        let bytes = &self.bytes;
        self.fields
            .retain(|(name, _)| !is_one(&bytes[name.0..name.1]));
    }
    /// The first cookie of a name: its value, and what comes behind it in the field.
    pub fn cookie(&self, name: &[u8]) -> Option<&[u8]> {
        let fields = self.fields().filter(|(known, _)| *known == b"cookie");
        fields
            .into_iter()
            .find_map(|(_, field)| cookie(field, name))
    }
    /// Whether it came over a connection with many requests at once: HTTP/2 or HTTP/3.
    pub fn is_framed(&self) -> bool {
        self.is_framed
    }
    /// HTTP/1.1, or HTTP/1.0 as it was sent. The original has nothing for HTTP/0.9 over QUIC.
    pub fn protocol(&self) -> &[u8] {
        let line = self.line();
        match self.version {
            0 => b"",
            9 if self.is_framed => b"",
            9 => b"HTTP/0.9",
            _ => line
                .rsplit(|byte| *byte == b' ')
                .find(|word| !word.is_empty())
                .unwrap_or_default(),
        }
    }
    /// Make it ready for the next request, with the room that it has.
    fn clear(&mut self) {
        let (mut bytes, mut fields) = (
            std::mem::take(&mut self.bytes),
            std::mem::take(&mut self.fields),
        );
        let mut path = std::mem::take(&mut self.path);
        bytes.clear();
        fields.clear();
        path.clear();
        *self = Self {
            bytes,
            fields,
            path,
            ..Self::default()
        };
    }
}

/// How the head goes on.
pub enum Next {
    More,
    /// All of it, and so many bytes of the input are used.
    Done,
    /// The answer to a head that does not hold, and why, for the error log.
    Bad(u16, String),
}

/// Reads the head of a request while it comes in.
#[derive(Default)]
pub struct Parser {
    pub request: Request,
    /// How far the lines are read, and how far a search for the end of the next one came.
    at: usize,
    seen: usize,
    has_line: bool,
    /// The size of the buffer that the documentation speaks of, what is used of it, and the
    /// number of large ones so far.
    room: usize,
    used: usize,
    buffers: usize,
    /// What the log says of fields that were passed over.
    pub ignored: Vec<String>,
    /// Whether the fields came in a frame, the first line among them.
    has_frames: bool,
}

const BAD_LINE: &str = "client sent invalid request while reading client request line";
fn bad(code: u16, text: &str) -> Next {
    Next::Bad(
        code,
        format!("client sent {text} while reading client request headers"),
    )
}

impl Parser {
    pub fn start(&mut self, settings: &Settings) {
        self.request.clear();
        *self = Self {
            request: std::mem::take(&mut self.request),
            room: settings.client_header_buffer_size,
            ..Self::default()
        };
    }
    /// Whether the request line is complete, which decides what a log says of a client that
    /// went away.
    pub fn has_line(&self) -> bool {
        self.has_line
    }
    /// How many bytes of the input the head took.
    pub fn taken(&self) -> usize {
        self.at
    }
    /// Go on with INPUT, which has all that came so far.
    pub fn read(&mut self, input: &[u8], settings: &Settings) -> Next {
        loop {
            let from = self.at.max(self.seen);
            let Some(end) = input[from..].iter().position(|byte| *byte == b'\n') else {
                self.seen = input.len();
                return self.partial(&input[self.at..], settings);
            };
            let end = from + end + 1;
            let line = &input[self.at..end];
            if let Some(bad) = self.fit(line, settings) {
                return bad;
            }
            self.at = end;
            self.request.size += line.len() as u64;
            let line = line.strip_suffix(b"\n").unwrap_or(line);
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if !self.has_line {
                let line = without_returns(line);
                if line.is_empty() {
                    continue;
                }
                self.has_line = true;
                if let Some(bad) = self.request_line(line, settings) {
                    return bad;
                }
                if self.request.version == 9 {
                    return Next::Done;
                }
            } else if line.is_empty() {
                return self.finish();
            } else if let Some(bad) = self.field(line, settings) {
                return bad;
            }
        }
    }
    /// What is wrong already with a line whose end is not here.
    fn partial(&mut self, line: &[u8], settings: &Settings) -> Next {
        if !self.has_line {
            let line = without_returns(line);
            if method_end(line).is_none() {
                self.keep_line(line);
                return Next::Bad(
                    400,
                    "client sent invalid method while reading client request line".into(),
                );
            }
        }
        let (room, used, buffers) = (self.room, self.used, self.buffers);
        let result = self.fit(line, settings);
        (self.room, self.used, self.buffers) = (room, used, buffers);
        if !self.has_line {
            self.keep_line(without_returns(line));
        }
        result.unwrap_or(Next::More)
    }
    /// Put the first line where the log finds it, a part of one or a bad one too. All of it is
    /// kept, so that a place in the line is the same place in the bytes of the request.
    fn keep_line(&mut self, line: &[u8]) {
        self.request.bytes.clear();
        self.request.bytes.extend(line);
        self.request.line = (0, line.len());
    }
    /// Count a line into the buffers, each of which is as large as the configuration says.
    fn fit(&mut self, line: &[u8], settings: &Settings) -> Option<Next> {
        if self.used + line.len() <= self.room {
            self.used += line.len();
            return None;
        }
        let (count, size) = settings.large_client_header_buffers;
        self.buffers += 1;
        (self.room, self.used) = (size, line.len());
        if line.len() <= size && self.buffers <= count {
            return None;
        }
        if !self.has_line {
            self.keep_line(&line[..line.len().min(size)]);
            let text = "client sent too long URI while reading client request line";
            return Some(Next::Bad(414, text.into()));
        }
        let shown = shown(line[..line.len().min(2000)].trim_ascii_end());
        Some(bad(494, &format!("too long header line: \"{shown}...\"")))
    }

    fn request_line(&mut self, line: &[u8], settings: &Settings) -> Option<Next> {
        self.keep_line(line);
        let request = &mut self.request;
        let wrong = || Some(Next::Bad(400, BAD_LINE.into()));
        let Some(end) = method_end(line) else {
            let text = "client sent invalid method while reading client request line";
            return Some(Next::Bad(400, text.into()));
        };
        if end == line.len() {
            return wrong();
        }
        request.method = (0, end);
        let skip = |from: usize| {
            line[from..]
                .iter()
                .take_while(|byte| **byte == b' ')
                .count()
        };
        let start = end + skip(end);
        let rest = &line[start..];
        let size = rest.iter().take_while(|byte| **byte != b' ').count();
        let target = &rest[..size];
        request.target = (start, start + size);
        let version = rest[size..].trim_ascii();
        if target.is_empty() || target.iter().any(|byte| *byte < b' ' || *byte == 0x7f) {
            return wrong();
        }
        let is_connect = &line[..end] == b"CONNECT";
        let path = match split_scheme(target) {
            Some((host, path)) => {
                let Some(host) = host_name(host) else {
                    return wrong();
                };
                request.host = Some(host);
                request.is_absolute = true;
                // Its path counts as the target. Without one, that is a slash, such as the
                // first one behind the scheme.
                let slash = target.iter().position(|byte| *byte == b'/').unwrap_or(0);
                request.target = match target.ends_with(path) {
                    true => (start + size - path.len(), start + size),
                    false => (start + slash, start + slash + 1),
                };
                path
            }
            None if target.starts_with(b"/") && !(is_connect && target.is_empty()) => target,
            None => return wrong(),
        };
        // A fragment ends the path and the arguments.
        let path = path.split(|byte| *byte == b'#').next().unwrap_or_default();
        let (path, args) = match path.iter().position(|byte| *byte == b'?') {
            Some(place) => (&path[..place], Some(&path[place + 1..])),
            None => (path, None),
        };
        request.args = args.map(<[u8]>::to_vec);
        if !decode_path(path, settings.merge_slashes, &mut request.path) {
            return wrong();
        }
        if version.is_empty() {
            request.version = 9;
            return match request.method() {
                b"GET" => None,
                _ => wrong(),
            };
        }
        let digits = |part: &[u8]| {
            let is_number = (1..=3).contains(&part.len()) && part.iter().all(u8::is_ascii_digit);
            is_number.then(|| {
                part.iter()
                    .fold(0, |sum, digit| sum * 10 + u16::from(digit - b'0'))
            })
        };
        let numbers = version.strip_prefix(b"HTTP/").and_then(|version| {
            let dot = version.iter().position(|byte| *byte == b'.')?;
            Some((digits(&version[..dot])?, digits(&version[dot + 1..])?))
        });
        match numbers {
            Some((version @ (2 | 3), 0)) if self.has_frames => {
                request.version = version * 10;
                None
            }
            Some((1, minor)) => {
                request.version = 10 + minor.min(80);
                request.keeps = minor > 0;
                None
            }
            Some((2.., _)) => {
                let text = "client sent invalid version while reading client request line";
                Some(Next::Bad(505, text.into()))
            }
            _ => wrong(),
        }
    }

    /// Take a whole request of HTTP/2 or HTTP/3, whose fields have so many bytes: RFC 9113
    /// section 8.3.1, and RFC 9114 section 4.3.1. HTTP/0.9 over QUIC has no version.
    pub fn take_fields(
        &mut self,
        fields: &[Field],
        version: &[u8],
        size: usize,
        settings: &Settings,
    ) -> Next {
        self.has_frames = true;
        self.request.is_framed = true;
        self.request.size = size as u64;
        let count = fields.iter().take_while(|(name, _)| name.starts_with(b":"));
        let (own, others) = fields.split_at(count.count());
        let host = own.iter().find(|(name, _)| name == b":authority");
        let host = host.map(|(_, host)| [b"host: ", &host[..]].concat());
        let line = match first_line(own, others, version) {
            Ok(line) => line,
            Err(text) => {
                // The log shows the host of a bad request too.
                host.map(|host| self.field(&host, settings));
                return bad(400, &text);
            }
        };
        self.has_line = true;
        let result = self.request_line(&line, settings);
        let result = result.or_else(|| self.field(&host?, settings));
        if let Some(bad) = result {
            return bad;
        }
        for (name, value) in others {
            if !bu_http::token(name) || name.iter().any(u8::is_ascii_uppercase) {
                return bad(400, &format!("invalid header name: \"{}\"", shown(name)));
            }
            if let Some(bad) = self.field(&[name, &b": "[..], value].concat(), settings) {
                return bad;
            }
        }
        self.request.keeps = false;
        self.finish()
    }

    fn field(&mut self, line: &[u8], settings: &Settings) -> Option<Next> {
        let invalid = |line: &[u8]| format!("invalid header line: \"{}\"", shown(line));
        let size = line.iter().take_while(|byte| **byte != b':').count();
        let (name, value) = (&line[..size], line.get(size + 1..));
        // Whatever could make another server see other fields ends the request.
        let is_bad = |byte: &u8| *byte <= b' ' || *byte == 0x7f;
        if name.is_empty()
            || name.iter().any(is_bad)
            || line.iter().any(|byte| b"\0\r".contains(byte))
        {
            let end = line
                .iter()
                .position(|byte| is_bad(byte) || *byte == b':')
                .unwrap_or(0);
            let end = match name.iter().any(is_bad) || name.is_empty() {
                true => end,
                false => line
                    .iter()
                    .position(|byte| b"\0\r".contains(byte))
                    .unwrap_or(0),
            };
            let shown = format!("{}\\x{:02x}...", shown(&line[..end]), line[end]);
            return Some(bad(400, &format!("invalid header line: \"{shown}\"")));
        }
        let Some(value) = value else {
            // RFC 9112 has no such line, and the original passes over it.
            return None;
        };
        let is_plain = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'-';
        let is_known =
            |byte: &u8| is_plain(byte) || settings.underscores_in_headers && *byte == b'_';
        if settings.ignore_invalid_headers && !name.iter().all(is_known) {
            self.ignored.push(format!(
                "client sent {} while reading client request headers",
                invalid(line)
            ));
            return None;
        }
        let value = value.trim_ascii();
        let request = &mut self.request;
        let mut put = |part: &[u8]| {
            let start = request.bytes.len();
            request.bytes.extend(part);
            (start, request.bytes.len())
        };
        // The name as it came is right ahead of the one in small letters.
        put(name);
        let (name_at, value_at) = (put(name), put(value));
        request.bytes[name_at.0..name_at.1].make_ascii_lowercase();
        let name = name.to_ascii_lowercase();
        let known = || request.field(std::str::from_utf8(&name).unwrap_or_default());
        let again = |before: &[u8]| {
            Some(bad(
                400,
                &format!(
                    "duplicate header line: \"{}\", previous value: \"{}\"",
                    shown(line),
                    format_args!("{}: {}", shown(&line[..size]), shown(before))
                ),
            ))
        };
        match &name[..] {
            b"host" => {
                if let Some(before) = known() {
                    return Some(bad(
                        400,
                        &format!(
                            "duplicate host header: \"{}\", previous value: \"Host: {}\"",
                            shown(line),
                            shown(before)
                        ),
                    ));
                }
                let host = host_name(value);
                if host.is_none() {
                    request.fields.push((name_at, value_at));
                    return Some(bad(400, "invalid host header"));
                }
                if !request.is_absolute {
                    request.host = host;
                }
            }
            b"content-length" => {
                if let Some(before) = known() {
                    return again(before);
                }
                let length =
                    crate::units::number(value).filter(|length| i64::try_from(*length).is_ok());
                match length {
                    Some(length) => request.body = Length::Bytes(length),
                    None => return Some(bad(400, "invalid \"Content-Length\" header")),
                }
            }
            b"transfer-encoding"
            | b"if-modified-since"
            | b"if-unmodified-since"
            | b"if-match"
            | b"if-none-match"
            | b"if-range"
            | b"expect"
            | b"authorization" => {
                if let Some(before) = known() {
                    return again(before);
                }
            }
            b"connection" => {
                for word in value.split(|byte| *byte == b',').map(<[u8]>::trim_ascii) {
                    if word.eq_ignore_ascii_case(b"close") {
                        request.keeps = false;
                    } else if word.eq_ignore_ascii_case(b"keep-alive") && request.version == 10 {
                        request.keeps = true;
                    }
                }
            }
            _ => (),
        }
        if name == b"expect" {
            request.expects = value.eq_ignore_ascii_case(b"100-continue");
        }
        request.fields.push((name_at, value_at));
        None
    }

    /// Look at the fields together, once all of them are here.
    fn finish(&mut self) -> Next {
        let request = &mut self.request;
        let encoding = request.field("transfer-encoding").map(<[u8]>::to_vec);
        if request.version > 10 && request.field("host").is_none() {
            return bad(400, "HTTP/1.1 request without \"Host\" header");
        }
        // Frames say where a body ends, whatever such a field does.
        if let Some(encoding) = encoding.filter(|_| !self.has_frames) {
            if request.version < 11 {
                return bad(400, "HTTP/1.0 request with \"Transfer-Encoding\" header");
            }
            if !encoding.eq_ignore_ascii_case(b"chunked") {
                let shown = shown(&encoding);
                return bad(501, &format!("unknown \"Transfer-Encoding\": \"{shown}\""));
            }
            if request.body != Length::Nothing {
                let text = "\"Content-Length\" and \"Transfer-Encoding\" headers at the same time";
                return bad(400, text);
            }
            request.body = Length::Chunked;
        }
        match request.method() {
            b"TRACE" => bad(405, "TRACE method"),
            b"CONNECT" => bad(405, "CONNECT method"),
            _ => Next::Done,
        }
    }
}

/// Carriage returns ahead of the first line belong to the empty lines that a client may send
/// there: RFC 9112 section 2.2. A blank does not, and makes the request a bad one.
fn without_returns(line: &[u8]) -> &[u8] {
    let count = line.iter().take_while(|byte| **byte == b'\r').count();
    &line[count..]
}
/// Where the method ends, or nothing if the line does not begin with one.
fn method_end(line: &[u8]) -> Option<usize> {
    match line.iter().position(|byte| !is_method_byte(byte)) {
        None => Some(line.len()),
        Some(end) => (end > 0 && line[end] == b' ').then_some(end),
    }
}

/// The line that a request of HTTP/2 would have, from its own fields and the ordinary ones, or
/// what is wrong with them.
fn first_line(own: &[Field], others: &[Field], version: &[u8]) -> Result<Vec<u8>, String> {
    const NAMES: [&str; 4] = [":method", ":scheme", ":path", ":authority"];
    let mut values: [Option<&[u8]>; 4] = [None; 4];
    for (name, value) in own {
        let shown = shown(name);
        let place = NAMES.iter().position(|known| known.as_bytes() == name);
        let place = place.ok_or_else(|| format!("unknown pseudo-header \"{shown}\""))?;
        if values[place].replace(value).is_some() {
            return Err(format!("duplicate {shown} header"));
        }
    }
    for (name, value) in own.iter().chain(others) {
        let name = shown(name);
        if value.iter().any(|byte| b"\0\r\n".contains(byte)) {
            let value = shown(value);
            return Err(format!("header \"{name}\" with invalid value: \"{value}\""));
        }
    }
    if let Some((name, _)) = others.iter().find(|(name, _)| name.starts_with(b":")) {
        return Err(format!("pseudo-header \"{}\" behind others", shown(name)));
    }
    let is_right = |place: usize, value: &[u8]| match place {
        0 => value.iter().all(is_method_byte),
        1 => is_scheme(value),
        _ => value[0] == b'/' && !value.iter().any(|byte| *byte <= b' ' || *byte == 0x7f),
    };
    for (place, name) in NAMES[..3].iter().enumerate() {
        match values[place] {
            None => return Err(format!("no {name} header")),
            Some(b"") => return Err(format!("empty {name} header")),
            Some(value) if !is_right(place, value) => {
                return Err(format!("invalid {name} header: \"{}\"", shown(value)));
            }
            Some(_) => (),
        }
    }
    let [method, _, path, _] = values.map(Option::unwrap_or_default);
    Ok([method, b" ", path, b" ", version].concat())
}
fn is_method_byte(byte: &u8) -> bool {
    byte.is_ascii_uppercase() || b"_-".contains(byte)
}
fn is_scheme(scheme: &[u8]) -> bool {
    let is_plain = |byte: &u8| byte.is_ascii_alphanumeric() || b"+-.".contains(byte);
    scheme.first().is_some_and(u8::is_ascii_alphabetic) && scheme.iter().all(is_plain)
}

/// The authority and the path of `scheme://authority/path`.
fn split_scheme(target: &[u8]) -> Option<(&[u8], &[u8])> {
    let end = target.iter().position(|byte| *byte == b':')?;
    let (scheme, rest) = target.split_at(end);
    let rest = rest.strip_prefix(b"://").filter(|_| is_scheme(scheme))?;
    let end = rest
        .iter()
        .position(|byte| b"/?#".contains(byte))
        .unwrap_or(rest.len());
    let (host, path) = rest.split_at(end);
    // Without a path the root is meant.
    Some((host, if path.is_empty() { b"/" } else { path }))
}

/// The name of a host without its port and the dot at its end, in small letters.
pub fn host_name(host: &[u8]) -> Option<Vec<u8>> {
    let end = match host.first()? {
        b'[' => host.iter().position(|byte| *byte == b']')? + 1,
        _ => host
            .iter()
            .position(|byte| *byte == b':')
            .unwrap_or(host.len()),
    };
    let name = &host[..end];
    let is_bad = |byte: &u8| *byte <= b' ' || *byte == 0x7f || b"/\\".contains(byte);
    if host.iter().any(is_bad) || name.windows(2).any(|pair| pair == b"..") {
        return None;
    }
    if host[end..].first().is_some_and(|byte| *byte != b':') {
        return None;
    }
    let name = name.strip_suffix(b".").unwrap_or(name);
    (!name.is_empty()).then(|| name.to_ascii_lowercase())
}

pub fn hex(pair: &[u8]) -> Option<u8> {
    let digit = |byte: u8| (byte as char).to_digit(16);
    match pair {
        [high, low, ..] => Some((digit(*high)? * 16 + digit(*low)?) as u8),
        _ => None,
    }
}

/// Decode a path, take its dots away, and make one slash of many. False means that it leads
/// above the root, or holds what no path may.
pub fn decode_path(path: &[u8], merges: bool, out: &mut Vec<u8>) -> bool {
    out.clear();
    if !path.starts_with(b"/") {
        out.push(b'/');
    }
    let mut at = 0;
    while at <= path.len() {
        let byte = match path.get(at) {
            Some(b'%') => {
                let Some(byte) = hex(&path[at + 1..]).filter(|byte| *byte != 0) else {
                    return false;
                };
                at += 2;
                Some(byte)
            }
            Some(byte) => Some(*byte),
            None => None,
        };
        at += 1;
        // A slash, or the end, says what the part before it means.
        if byte.is_none_or(|byte| byte == b'/') {
            if out.ends_with(b"/..") {
                out.truncate(out.len() - 3);
                let Some(slash) = out.iter().rposition(|byte| *byte == b'/') else {
                    return false;
                };
                out.truncate(slash + 1);
                continue;
            }
            if out.ends_with(b"/.") {
                out.pop();
                continue;
            }
            if merges && out.ends_with(b"/") {
                continue;
            }
        }
        out.extend(byte);
    }
    true
}

/// Decode what a query or an unescaped word has, and leave what is no pair of digits.
pub fn decode(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while let Some(&byte) = text.get(at) {
        match hex(&text[at + 1..]).filter(|_| byte == b'%') {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(byte);
                at += 1;
            }
        }
    }
    out
}

/// What to encode in a part of an address, by where the part goes.
#[derive(Clone, Copy, PartialEq)]
pub enum Escaped {
    Path,
    Query,
    /// One name within a path.
    Name,
}
pub fn encode(text: &[u8], what: Escaped) -> Vec<u8> {
    let more: &[u8] = match what {
        Escaped::Path => b"",
        Escaped::Query => b"&+;",
        Escaped::Name => b"!$&'()*+,:;=@[]",
    };
    let mut out = Vec::with_capacity(text.len());
    for &byte in text {
        let is_special = byte <= b' ' || byte >= 0x7f || b"\"#%<>?\\^`{|}".contains(&byte);
        if is_special || more.contains(&byte) {
            out.extend(format!("%{byte:02X}").as_bytes());
        } else {
            out.push(byte);
        }
    }
    out
}

/// Where the value of a cookie begins, up to the end of the field. A comma stands between two
/// cookies as well as a semicolon.
fn cookie<'a>(field: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let mut rest = Some(field);
    while let Some(text) = rest {
        let text = text.trim_ascii_start();
        let (known, behind) = text.split_at_checked(name.len())?;
        if known.eq_ignore_ascii_case(name) {
            if let Some(value) = behind.trim_ascii_start().strip_prefix(b"=") {
                return Some(value.trim_ascii_start());
            }
        }
        let next = text.iter().position(|byte| matches!(byte, b';' | b','));
        rest = next.map(|next| &text[next + 1..]);
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_cookie_among_others() {
        let field = b"a=1, uid = 2; UID=3;x";
        assert_eq!(super::cookie(field, b"uid"), Some(&b"2; UID=3;x"[..]));
        assert_eq!(super::cookie(field, b"id"), None);
        assert_eq!(super::cookie(field, b"x"), None);
    }
    use super::*;
    use crate::conf::Said;

    fn read(input: &[u8]) -> (Parser, Next) {
        let settings = Said::default().settle();
        let mut parser = Parser::default();
        parser.start(&settings);
        let next = parser.read(input, &settings);
        (parser, next)
    }
    /// The same head, however it is cut.
    #[test]
    fn heads_in_parts() {
        let input =
            b"\r\n\rGET /a/./b/../%63?x=%20#y HTTP/1.1\r\nHost: A.b.:80\r\nX:  1 \r\n\r\nrest";
        let settings = Said::default().settle();
        for step in [1, 7, 200] {
            let mut parser = Parser::default();
            parser.start(&settings);
            let mut end = 0;
            loop {
                end = (end + step).min(input.len());
                match parser.read(&input[..end], &settings) {
                    Next::More => (),
                    Next::Done => break,
                    Next::Bad(code, text) => panic!("{code} {text}"),
                }
            }
            let request = &parser.request;
            assert_eq!(&input[parser.taken()..], b"rest");
            assert_eq!(request.path, b"/a/c");
            assert_eq!(request.args.as_deref(), Some(&b"x=%20"[..]));
            assert_eq!(request.host.as_deref(), Some(&b"a.b"[..]));
            assert_eq!(request.field("x"), Some(&b"1"[..]));
            assert_eq!(request.line(), b"GET /a/./b/../%63?x=%20#y HTTP/1.1");
            assert!(request.keeps && request.version == 11);
        }
    }
    /// What could split a request in two for another server ends here.
    #[test]
    fn heads_that_do_not_hold() {
        for (head, code) in [
            (&b"GET / HTTP/1.1\r\n\r\n"[..], 400),
            (b"GET /../x HTTP/1.1\r\nHost: a\r\n\r\n", 400),
            (b"GET /%2e%2e/x HTTP/1.1\r\nHost: a\r\n\r\n", 400),
            (b"GET /%00 HTTP/1.1\r\nHost: a\r\n\r\n", 400),
            (b"GET / HTTP/1.1\r\nHost: a\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\n", 400),
            (b"GET / HTTP/1.1\r\nHost: a\r\nContent-Length: 1, 1\r\n\r\n", 400),
            (b"GET / HTTP/1.1\r\nHost: a\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n", 400),
            (b"GET / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: gzip, chunked\r\n\r\n", 501),
            (b"GET / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding : chunked\r\n\r\n", 400),
            (b"GET / HTTP/1.1\r\nHost: a\r\n Transfer-Encoding: chunked\r\n\r\n", 400),
            (b"GET / HTTP/1.1\r\nHost: a\r\nX: a\rY: b\r\n\r\n", 400),
            (b"GET / HTTP/2.0\r\n\r\n", 505),
            (b"get", 400),
            (b"\x16\x03\x01", 400),
            (b"  G\n", 400),
            (b" GET / HTTP/1.0\r\n\r\n", 400),
            (b" ", 400),
            (b"\r GET", 400),
            (b"G  x\n", 400),
        ] {
            let shown = head.escape_ascii();
            let (parser, next) = read(head);
            // Whatever is wrong with it, a log can ask for each part.
            let request = &parser.request;
            let _ = (request.line(), request.method(), request.target());
            match next {
                Next::Bad(found, _) => assert_eq!(found, code, "{shown}"),
                _ => panic!("{shown}"),
            }
        }
    }
    /// $request_uri is what stands behind the name of the server.
    #[test]
    fn whole_addresses() {
        for (asked, target) in [
            ("http://h/p?q", "/p?q"),
            ("http://h?q", "?q"),
            ("http://h", "/"),
            ("http://h/", "/"),
        ] {
            let (parser, next) = read(format!("GET {asked} HTTP/1.0\r\n\r\n").as_bytes());
            assert!(matches!(next, Next::Done), "{asked}");
            assert_eq!(parser.request.target(), target.as_bytes(), "{asked}");
        }
    }
    #[test]
    fn heads_that_are_too_long() {
        let head = |uri: usize, field: usize, count: usize| {
            let mut head = format!("GET /{} HTTP/1.1\r\nHost: a\r\n", "a".repeat(uri));
            for _ in 0..count {
                head += &format!("X: {}\r\n", "b".repeat(field));
            }
            match read((head + "\r\n").as_bytes()).1 {
                Next::Done => 200,
                Next::Bad(code, _) => code,
                Next::More => 0,
            }
        };
        assert_eq!(head(8000, 8000, 1), 200);
        assert_eq!(head(9000, 1, 1), 414);
        assert_eq!(head(1, 9000, 1), 494);
        assert_eq!(head(1, 900, 36), 200);
        assert_eq!(head(1, 900, 60), 494);
    }
}
