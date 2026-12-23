//! A request: its first line, its header fields, and the path it names.
use std::io::{self, BufRead, Read};

/// How much a request may hold before its body.
const MOST: u64 = 64 * 1024;

#[derive(Debug, Default)]
pub struct Request {
    pub method: Vec<u8>,
    /// As the client sent it, with the query.
    pub target: Vec<u8>,
    pub path: Path,
    pub query: Option<Vec<u8>>,
    pub fields: Vec<(Vec<u8>, Vec<u8>)>,
    /// Whether the client knows HTTP/1.1.
    pub modern: bool,
    pub length: u64,
}

/// The parts of a path below the root, decoded, with no `.` or `..`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Path {
    pub parts: Vec<Vec<u8>>,
    /// Whether it ended in a slash, and so means a directory.
    pub directory: bool,
}

/// The status of the refusal, and its explanation.
pub type Refused = (u16, &'static str);

/// Decode %XX, or refuse what isn't one.
fn decode(text: &[u8]) -> Option<Vec<u8>> {
    let whole = |at: usize| {
        let digits = text.get(at + 1..at + 3);
        digits.is_some_and(|d| d.iter().all(u8::is_ascii_hexdigit))
    };
    let good = (0..text.len()).all(|at| text[at] != b'%' || whole(at));
    good.then(|| bu_http::url::decode(text))
}

impl Path {
    /// Split first and decode then, so an encoded slash is never a separator.
    pub fn parse(text: &[u8]) -> Result<Self, Refused> {
        let rest = text.strip_prefix(b"/").ok_or((400, ""))?;
        let mut path = Self::default();
        for part in rest.split(|&b| b == b'/') {
            let part = decode(part).ok_or((400, ""))?;
            path.directory = matches!(&part[..], b"" | b"." | b"..");
            if part == b".." {
                path.parts.pop().ok_or((400, ""))?;
            } else if part.contains(&b'/') || part.contains(&0) {
                return Err((404, crate::reply::NOT_FOUND));
            } else if !path.directory {
                path.parts.push(part);
            }
        }
        Ok(path)
    }

    /// The path as a URL, which names the same thing again.
    pub fn encode(&self) -> Vec<u8> {
        let mut url = Vec::new();
        for part in &self.parts {
            url.push(b'/');
            for &b in part {
                if b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@".contains(&b) {
                    url.push(b);
                } else {
                    url.extend(format!("%{b:02X}").bytes());
                }
            }
        }
        if self.directory || url.is_empty() {
            url.push(b'/');
        }
        url
    }

    pub fn under(&self, start: &[Vec<u8>]) -> bool {
        self.parts.starts_with(start)
    }
}

impl Request {
    pub fn field(&self, name: &str) -> Option<&[u8]> {
        let mut fields = self.fields.iter();
        let found = fields.find(|(key, _)| key.eq_ignore_ascii_case(name.as_bytes()));
        found.map(|(_, value)| &value[..])
    }

    /// Read up to the body. None is a client that sent nothing.
    pub fn read(input: &mut impl BufRead) -> io::Result<Result<Option<Self>, Refused>> {
        let mut input = input.take(MOST);
        let mut line = Vec::new();
        let mut next = |line: &mut Vec<u8>| -> io::Result<bool> {
            line.clear();
            let n = input.read_until(b'\n', line)?;
            // A line the limit cut short.
            if n != 0 && !line.ends_with(b"\n") && input.limit() == 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            while matches!(line.last(), Some(b'\r' | b'\n')) {
                line.pop();
            }
            Ok(n != 0)
        };
        let refused = |e: io::Error| match e.kind() {
            io::ErrorKind::InvalidData => Ok(Err((400, ""))),
            _ => Err(e),
        };
        // RFC 9112 section 2.2: pass over an empty line before the request.
        for _ in 0..2 {
            match next(&mut line) {
                Ok(true) if line.is_empty() => (),
                Ok(true) => break,
                Ok(false) => return Ok(Ok(None)),
                Err(e) => return refused(e),
            }
        }
        if line.is_empty() {
            return Ok(Ok(None));
        }
        let mut request = match Self::first_line(&line) {
            Ok(request) => request,
            Err(refused) => return Ok(Err(refused)),
        };
        loop {
            match next(&mut line) {
                Ok(true) if !line.is_empty() => (),
                Ok(_) => break,
                Err(e) => return refused(e),
            }
            if line.contains(&0) {
                return Ok(Err((400, "")));
            }
            let Some(at) = line.iter().position(|&b| b == b':') else {
                continue;
            };
            let (name, value) = (&line[..at], line[at + 1..].trim_ascii());
            let token = |&b: &u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_|~\x60".contains(&b);
            if !name.is_empty() && name.iter().all(token) {
                request.fields.push((name.to_vec(), value.to_vec()));
            }
        }
        Ok(request.measure().map(|()| Some(request)))
    }

    fn first_line(line: &[u8]) -> Result<Self, Refused> {
        let mut words = line.split(|&b| b == b' ');
        let (Some(method), Some(target)) = (words.next(), words.next()) else {
            return Err((400, "Unsupported method"));
        };
        let version = words.next().filter(|version| version.starts_with(b"HTTP/"));
        let version = version.ok_or((400, ""))?;
        if method.is_empty() || !method.iter().all(u8::is_ascii_alphabetic) {
            return Err((400, "Unsupported method"));
        }
        if !target.iter().all(|&b| b > b' ' && b != 0x7f) {
            return Err((400, ""));
        }
        let mut halves = target.splitn(2, |&b| b == b'?');
        Ok(Self {
            method: method.to_ascii_uppercase(),
            target: target.to_vec(),
            path: Path::parse(halves.next().unwrap_or_default())?,
            query: halves.next().map(<[u8]>::to_vec),
            fields: Vec::new(),
            modern: version == b"HTTP/1.1",
            length: 0,
        })
    }

    /// Find the body's length. Two that differ, or a transfer coding, which
    /// this server doesn't read, would leave its end in doubt.
    fn measure(&mut self) -> Result<(), Refused> {
        if self.field("transfer-encoding").is_some() {
            return Err((400, ""));
        }
        let mut length = None;
        for (_, value) in self
            .fields
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(b"content-length"))
        {
            let digits = !value.is_empty() && value.iter().all(u8::is_ascii_digit);
            let text = std::str::from_utf8(value).ok().filter(|_| digits);
            let n: u64 = text.and_then(|text| text.parse().ok()).ok_or((400, ""))?;
            if length.is_some_and(|old| old != n) {
                return Err((400, ""));
            }
            length = Some(n);
        }
        self.length = length.unwrap_or(0);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_below_the_root() {
        let path = |text: &str| Path::parse(text.as_bytes()).map(|path| path.encode());
        for (text, expected) in [
            ("/", "/"),
            ("//a//./b", "/a/b"),
            ("/a/b/..", "/a/"),
            ("/a/%2e%2E/b", "/b"),
            ("/%2525", "/%2525"),
            ("/a%20b%3f/", "/a%20b%3F/"),
            ("/.../x", "/.../x"),
        ] {
            assert_eq!(path(text), Ok(expected.into()), "{text}");
        }
        for text in [
            "/..",
            "/../x",
            "/a/../../x",
            "/%2e%2e/x",
            "/./../x",
            "a",
            "",
            "/%",
            "/%2",
            "/%zz",
        ] {
            assert_eq!(path(text), Err((400, "")), "{text}");
        }
        for text in ["/a%2f..%2f..%2fx", "/%2f", "/..%2fx", "/a%00"] {
            assert_eq!(path(text).unwrap_err().0, 404, "{text}");
        }
    }

    fn read(text: &str) -> Result<Option<Request>, u16> {
        let read = Request::read(&mut text.as_bytes()).unwrap();
        read.map_err(|(status, _)| status)
    }

    #[test]
    fn requests() {
        let found =
            read("\r\nget /a?b?c HTTP/1.1\r\nHost: h\nbad line\r\nX-Y:  z \r\n\r\nrest").unwrap();
        let found = found.unwrap();
        assert_eq!((&found.method[..], found.modern), (&b"GET"[..], true));
        assert_eq!(found.query.as_deref(), Some(&b"b?c"[..]));
        assert_eq!(
            (found.field("host"), found.field("x-y")),
            (Some(&b"h"[..]), Some(&b"z"[..]))
        );
        assert!(read("").unwrap().is_none());
        let post = |fields: &str| {
            read(&format!("POST /x HTTP/1.0\r\n{fields}\r\n")).map(|r| r.unwrap().length)
        };
        assert_eq!(post("Content-Length: 12\r\nContent-Length: 12\r\n"), Ok(12));
        for bad in [
            "Content-Length: -1\r\n",
            "Content-Length: +1\r\n",
            "Content-Length: 1\r\nContent-Length: 2\r\n",
            "Transfer-Encoding: chunked\r\n",
            "X: \0\r\n",
        ] {
            assert_eq!(post(bad), Err(400), "{bad}");
        }
        assert_eq!(post(&format!("X: {}\r\n", "x".repeat(70_000))), Err(400));
        for bad in [
            "junk\r\n",
            "GET /x\r\n",
            "GET  /x HTTP/1.0\r\n",
            "GET /x FTP\r\n",
            "G@T /x HTTP/1.0\r\n",
        ] {
            assert_eq!(read(bad).err(), Some(400), "{bad}");
        }
    }
}
