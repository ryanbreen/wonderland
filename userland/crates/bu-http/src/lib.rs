//! HTTP/1.1 over an arbitrary stream (RFC 9110 and RFC 9112), and HTTP/2 in
//! `h2`. No pipelining. Headers (including interim responses) and trailers each
//! have a 64 KiB budget. Entity bytes go directly to the caller's writer.
#![forbid(unsafe_code)]
pub mod auth;
mod coding;
pub mod cookies;
#[cfg(test)]
mod damaged;
pub mod date;
pub mod fields;
pub mod h2;
pub use bu_idn as idn;
mod pace;
pub mod priority;
mod suffixes;
#[cfg(test)]
mod tests;
pub mod url;
pub use coding::Undecoded;
pub use pace::{Pace, Paced};
use std::{
    cell::RefCell,
    io::{self, BufRead, BufReader, Read, Write},
    rc::Rc,
};

fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "malformed HTTP message")
}

/// A request under construction, with the fields wget always sends.
pub struct Request {
    line: Vec<u8>,
    fields: Vec<(Vec<u8>, Vec<u8>)>,
}
impl Request {
    pub fn new(method: &[u8], authority: &[u8], target: &[u8]) -> io::Result<Self> {
        if !token(method)
            || authority.is_empty()
            || target.is_empty()
            || authority
                .iter()
                .chain(target)
                .any(|b| !b.is_ascii_graphic())
        {
            return Err(bad());
        }
        let mut request = Self {
            line: [method, b" ", target, b" HTTP/1.1\r\n"].concat(),
            fields: Vec::new(),
        };
        request.set(b"Host", authority)?;
        request.set(b"User-Agent", b"Wget")?;
        request.set(b"Accept", b"*/*")?;
        request.set(b"Accept-Encoding", b"identity")?;
        request.set(b"Connection", b"Keep-Alive")?;
        Ok(request)
    }
    /// Set a field. A later value replaces an earlier one.
    pub fn set(&mut self, name: &[u8], value: &[u8]) -> io::Result<()> {
        if !token(name) || value.iter().any(|b| b.is_ascii_control() && *b != 9) {
            return Err(bad());
        }
        let new = (name.to_vec(), value.to_vec());
        match self.position(name) {
            Some(at) => self.fields[at] = new,
            None => self.fields.push(new),
        }
        Ok(())
    }
    pub fn remove(&mut self, name: &[u8]) {
        if let Some(at) = self.position(name) {
            self.fields.remove(at);
        }
    }
    fn position(&self, name: &[u8]) -> Option<usize> {
        self.fields
            .iter()
            .position(|(key, _)| key.eq_ignore_ascii_case(name))
    }
    /// Send the request. A body is form data unless a field says otherwise.
    pub fn send(&self, mut stream: impl Write, body: Option<&[u8]>) -> io::Result<()> {
        let mut whole = Self {
            line: self.line.clone(),
            fields: self.fields.clone(),
        };
        if let Some(body) = body {
            if self.position(b"Content-Type").is_none() {
                whole.set(b"Content-Type", b"application/x-www-form-urlencoded")?;
            }
            whole.set(b"Content-Length", body.len().to_string().as_bytes())?;
        }
        let mut wire = whole.line;
        for (name, value) in &whole.fields {
            wire.extend([name, &b": "[..], value, b"\r\n"].concat());
        }
        wire.extend(b"\r\n");
        wire.extend(body.unwrap_or_default());
        stream.write_all(&wire)?;
        stream.flush()
    }
}

enum Framing {
    /// No body, whatever the fields say.
    Empty,
    Close,
    Length(u64),
    Chunked,
}
pub struct Response {
    /// The version of the protocol, such as "1.1" or "2".
    pub version: &'static str,
    pub status: u16,
    pub reason: Vec<u8>,
    /// The fields after a chunked body, once the body is read.
    pub trailer: Rc<RefCell<Vec<u8>>>,
    fields: Vec<(Vec<u8>, Vec<u8>)>,
    framing: Framing,
    lasts: bool,
    /// How many fields can follow a chunked body.
    rows: usize,
}
/// What a reply can start with.
#[derive(Clone, Copy, PartialEq)]
enum Form {
    One,
    /// The change to HTTP/2 that an Upgrade asked for is a reply too.
    Switch,
    Two,
    Three,
}
/// The error of a header that ends before its empty line.
#[derive(Debug)]
pub struct Cut;
impl std::error::Error for Cut {}
impl std::fmt::Display for Cut {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        bad().fmt(f)
    }
}
impl Cut {
    /// Whether an error is this one.
    pub fn is(error: &io::Error) -> bool {
        error.get_ref().is_some_and(|own| own.is::<Self>())
    }
}
/// What a reply has that breaks the protocol, where a caller can want to tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Malformed {
    /// The first line is not one of HTTP/1.
    Start,
    /// It names a version that no HTTP has.
    Version,
    /// It names this later version, which nobody asked for.
    Later(char),
    /// Its status is below 100.
    Status,
    /// The status of an interim reply goes on where it has to end.
    Tail,
    /// A line of the header is too long.
    Long,
    /// The header, of at least this many bytes, is too large.
    Large(usize),
    /// A line of the header has no colon.
    Colon,
    /// A line holds a null character.
    Null,
    /// The length of the body is not a number, or there are two of them.
    Length,
    /// The header has more fields than `ROWS`.
    Rows,
    /// This byte stands where the length of a chunk has to.
    Size(u8),
    /// The length of a chunk has more than 16 digits.
    Digits,
    /// These 16 digits are more than any chunk has.
    Beyond([u8; 16]),
    /// A line after the last chunk has no colon.
    Trailer,
    /// A chunk does not end where its length says.
    Chunk,
}
impl std::error::Error for Malformed {}
impl std::fmt::Display for Malformed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        bad().fmt(f)
    }
}
impl Malformed {
    /// What an error tells of a reply.
    pub fn of(error: &io::Error) -> Option<Self> {
        error.get_ref()?.downcast_ref().copied()
    }
}
impl From<Malformed> for io::Error {
    fn from(own: Malformed) -> Self {
        Self::new(io::ErrorKind::InvalidData, own)
    }
}
/// How long a line of a header can be with its end, and how large the header, where the user
/// asked for the reply.
const LINE: u64 = 102_399;
pub const HEADER: usize = 307_200;
/// How many fields it can have, with those of interim replies.
pub const ROWS: usize = 5000;
/// The version, the status, and the reason of a first line as careless servers write it: a
/// version of HTTP/2 or 3 or in small letters for one of HTTP/1.0, with no status at all, a tab
/// for a blank, and no blank behind the status.
fn careless(first: &[u8]) -> Result<(&'static str, u16, &[u8]), Malformed> {
    let end = first.iter().position(|b| matches!(b, b' ' | b'\t'));
    let (name, rest) = first.split_at(end.unwrap_or(first.len()));
    let rest = rest.get(1..).unwrap_or_default();
    let digits = rest
        .get(..3)
        .filter(|own| own.iter().all(u8::is_ascii_digit));
    let digits = digits.and_then(|own| std::str::from_utf8(own).ok()?.parse().ok());
    let blank = rest.get(3).is_none_or(|b| matches!(b, b' ' | b'\t'));
    let (version, strict) = match name {
        b"HTTP/1.1" => ("1.1", true),
        b"HTTP/1.0" => ("1", true),
        // The whole first line of another protocol.
        b"HTTP/2" | b"HTTP/3" if digits.is_some() && blank && rest.len() > 3 => {
            return Err(Malformed::Later(name[5] as char));
        }
        _ if name.starts_with(b"HTTP/2") || name.starts_with(b"HTTP/3") => ("1", false),
        _ if name.starts_with(b"HTTP/1") => return Err(Malformed::Start),
        _ if name.starts_with(b"HTTP/") => return Err(Malformed::Version),
        _ if name.to_ascii_uppercase().starts_with(b"HTTP/") => ("1", false),
        _ => return Err(Malformed::Start),
    };
    let status = match digits.filter(|status| strict || blank && *status >= 100) {
        Some(status) => status,
        None if strict => return Err(Malformed::Start),
        None => return Ok((version, 200, rest)),
    };
    match status {
        0..100 => Err(Malformed::Status),
        100..200 if !blank => Err(Malformed::Tail),
        _ => Ok((
            version,
            status,
            &rest[3 + usize::from(blank && rest.len() > 3)..],
        )),
    }
}
/// Whether a line of a header is the first one of a reply, however its server writes it.
pub fn starts(line: &[u8]) -> bool {
    line.get(..5)
        .is_some_and(|own| own.eq_ignore_ascii_case(b"HTTP/"))
}
/// The version and the status of a reply that arrives in parts, by the rules of `read_switch`,
/// or None while they are not all there.
pub fn arrived(text: &[u8]) -> Option<Result<(&'static str, u16), Malformed>> {
    let known = text.len().min(5);
    if !text[..known].eq_ignore_ascii_case(&b"HTTP/"[..known]) {
        return Some(Err(Malformed::Start));
    }
    let end = text.iter().position(|b| *b == b'\n');
    let row = &text[..end.unwrap_or(text.len())];
    let row = row.strip_suffix(b"\r").unwrap_or(row);
    // What is behind the three digits counts too.
    let blank = row.iter().position(|b| matches!(b, b' ' | b'\t'));
    let whole = end.is_some() || blank.is_some_and(|at| row.len() > at + 4);
    whole.then(|| careless(row).map(|(version, status, _)| (version, status)))
}
/// The same by the rules of wget, which needs no version and takes any number for one, and any
/// count of blanks behind it.
fn loose(first: &[u8]) -> Result<(&'static str, u16, &[u8]), Malformed> {
    let number = |text: &[u8]| text.iter().take_while(|b| b.is_ascii_digit()).count();
    let mut rest = first.strip_prefix(b"HTTP").ok_or(Malformed::Start)?;
    let version = match rest.starts_with(b"/1.1 ") {
        true => "1.1",
        false => "1",
    };
    if let Some(name) = rest.strip_prefix(b"/") {
        rest = &name[number(name)..];
        if let Some(name) = rest.strip_prefix(b".") {
            rest = &name[number(name)..];
        }
    }
    rest = rest.trim_ascii_start();
    let digits = rest.get(..3).filter(|own| number(own) == 3);
    let status = digits.and_then(|own| std::str::from_utf8(own).ok()?.parse().ok());
    // Nobody asked for another protocol.
    let status = status.filter(|status| *status != 101);
    let status = status.ok_or(Malformed::Start)?;
    Ok((version, status, rest[3..].trim_ascii()))
}
/// The same of a first line as an exchange of HTTP/2 or 3 writes it.
fn exact(first: &[u8], form: Form) -> Result<(&'static str, u16, &[u8]), Malformed> {
    let (name, rest) = url::split(first, b' ');
    let version = match name {
        b"HTTP/3" if form == Form::Three => "3",
        b"HTTP/2" if form == Form::Two => "2",
        _ => return Err(Malformed::Start),
    };
    if rest.len() < 3 || rest.get(3).is_some_and(|b| *b != 32) {
        return Err(Malformed::Start);
    }
    let status = number(&rest[..3], 10).map_err(|_| Malformed::Start)? as u16;
    // Some servers refuse with a status of their own, such as 999.
    if status < 100 || status == 101 {
        return Err(Malformed::Start);
    }
    Ok((version, status, rest.get(4..).unwrap_or_default()))
}
fn line(input: &mut impl BufRead, budget: &mut u64) -> io::Result<Vec<u8>> {
    Ok(ended(input, budget)?.0)
}
/// A line, which can hold any character but a null, and its end, which can be a line feed
/// alone (RFC 9112 section 2.2).
fn ended(input: &mut impl BufRead, budget: &mut u64) -> io::Result<(Vec<u8>, &'static [u8])> {
    let mut row = Vec::new();
    *budget -= input.take(*budget).read_until(10, &mut row)? as u64;
    if !row.ends_with(b"\n") {
        return Err(match *budget == 0 {
            true => bad(),
            false => io::Error::new(io::ErrorKind::InvalidData, Cut),
        });
    }
    let end: &[u8] = match row.ends_with(b"\r\n") {
        true => b"\r\n",
        false => b"\n",
    };
    row.truncate(row.len() - end.len());
    if row.contains(&0) {
        return Err(Malformed::Null.into());
    }
    Ok((row, end))
}
/// A token of RFC 9110 section 5.6.2, such as a method or a field name.
pub fn token(word: &[u8]) -> bool {
    !word.is_empty()
        && word
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_|~\x60".contains(b))
}
/// A field of a reply. A server can give one a name that is no token, such as one with a blank.
/// It is then not the field that the name without the blank would be.
fn field(row: &[u8]) -> io::Result<(&[u8], &[u8])> {
    let colon = row.iter().position(|&b| b == b':');
    let i = colon.ok_or(Malformed::Colon)?;
    Ok((&row[..i], row[i + 1..].trim_ascii()))
}
fn number(digits: &[u8], radix: u32) -> io::Result<u64> {
    if !digits.iter().all(u8::is_ascii_hexdigit) {
        return Err(bad());
    }
    u64::from_str_radix(std::str::from_utf8(digits).map_err(|_| bad())?, radix).map_err(|_| bad())
}
fn show(out: &mut impl Write, line: &[u8]) -> io::Result<()> {
    out.write_all(b"  ")?;
    out.write_all(line)?;
    out.write_all(b"\n")
}
impl Response {
    pub fn header(&self, name: &[u8]) -> Option<&[u8]> {
        self.fields
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_slice())
    }
    /// The lines of a field that can be repeated, in order.
    pub fn headers(&self, name: &'static [u8]) -> impl Iterator<Item = &[u8]> {
        self.fields
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_slice())
    }
    /// Read the body to the end of the connection, whatever its length field
    /// says. A reply that cannot have a body stays as it is.
    pub fn ignore_length(&mut self) {
        let sized = matches!(self.framing, Framing::Length(_));
        if sized && !matches!(self.status, 100..=199 | 204 | 304) {
            self.framing = Framing::Close;
            self.lasts = false;
        }
    }
    pub fn length(&self) -> Option<u64> {
        match self.framing {
            Framing::Empty => Some(0),
            Framing::Length(len) => Some(len),
            Framing::Close | Framing::Chunked => None,
        }
    }
    pub fn read(input: &mut impl BufRead, head: bool, mut display: impl Write) -> io::Result<Self> {
        Self::parse(input, head, Form::One, |row, _| {
            if row.is_empty() {
                Ok(())
            } else {
                show(&mut display, row)
            }
        })
    }
    /// Preserve status lines, original field spelling, and CRLF for header dumps.
    pub fn read_raw(
        input: &mut impl BufRead,
        head: bool,
        headers: &mut Vec<u8>,
    ) -> io::Result<Self> {
        Self::parse(input, head, Form::One, |row, _| {
            headers.extend_from_slice(row);
            headers.extend_from_slice(b"\r\n");
            Ok(())
        })
    }
    /// Like read_raw, but status 101 is a reply, after which the server speaks
    /// another protocol until the connection ends, and a reply can have other transfer
    /// codings than chunks, which `copy_decoded` undoes. The headers keep the ends of
    /// their lines.
    pub fn read_switch(
        input: &mut impl BufRead,
        head: bool,
        headers: &mut Vec<u8>,
    ) -> io::Result<Self> {
        Self::parse(input, head, Form::Switch, |row, end| {
            headers.extend_from_slice(row);
            headers.extend_from_slice(end);
            Ok(())
        })
    }
    /// Like read_raw, for the reply that an `h2::Exchange` writes.
    pub fn read_two(
        input: &mut impl BufRead,
        head: bool,
        headers: &mut Vec<u8>,
    ) -> io::Result<Self> {
        Self::parse(input, head, Form::Two, |row, _| {
            headers.extend_from_slice(row);
            headers.extend_from_slice(b"\r\n");
            Ok(())
        })
    }
    /// Like read_two, for a reply over HTTP/3.
    pub fn read_three(
        input: &mut impl BufRead,
        head: bool,
        headers: &mut Vec<u8>,
    ) -> io::Result<Self> {
        Self::parse(input, head, Form::Three, |row, _| {
            headers.extend_from_slice(row);
            headers.extend_from_slice(b"\r\n");
            Ok(())
        })
    }
    fn parse(
        input: &mut impl BufRead,
        head: bool,
        form: Form,
        mut display: impl FnMut(&[u8], &[u8]) -> io::Result<()>,
    ) -> io::Result<Self> {
        let old = matches!(form, Form::One | Form::Switch);
        let (mut budget, mut size, mut rows) = (65536, 0, 0);
        let mut next = |input: &mut _| {
            if form != Form::Switch {
                return ended(input, &mut budget);
            }
            let mut left = LINE;
            let row = ended(input, &mut left);
            size += (LINE - left) as usize;
            match row {
                Err(_) if left == 0 => Err(Malformed::Long.into()),
                Ok(_) if size > HEADER => Err(Malformed::Large(size).into()),
                row => row,
            }
        };
        loop {
            let (first, end) = next(input)?;
            let (version, status, reason) = match form {
                Form::Switch => careless(&first)?,
                Form::One => loose(&first)?,
                _ => exact(&first, form)?,
            };
            let switched = status == 101;
            display(&first, end)?;
            let mut fields: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
            loop {
                let (row, end) = next(input)?;
                if row.is_empty() {
                    display(&row, end)?;
                    break;
                }
                match fields.last_mut() {
                    // The rest of a folded value (RFC 9112 section 5.2).
                    Some((key, value)) if old && matches!(row[0], b' ' | b'\t') => {
                        // curl does not take one that says where the body ends.
                        let frames = [&b"content-length"[..], b"transfer-encoding"];
                        let frame = frames.iter().any(|name| key.eq_ignore_ascii_case(name));
                        if frame && form == Form::Switch {
                            return Err(bad());
                        }
                        if !value.is_empty() {
                            value.push(b' ');
                        }
                        value.extend(row.trim_ascii());
                    }
                    _ => match field(&row) {
                        Ok(_) if form == Form::Switch && rows == ROWS => {
                            return Err(Malformed::Rows.into());
                        }
                        Ok((key, value)) => {
                            fields.push((key.to_vec(), value.to_vec()));
                            rows += 1;
                        }
                        // wget reads on after a line that is no field.
                        Err(_) if form == Form::One => {}
                        Err(e) => return Err(e),
                    },
                }
                display(&row, end)?;
            }
            let mut length = None;
            let mut chunked = false;
            for (key, value) in &fields {
                if key.eq_ignore_ascii_case(b"content-length") {
                    for n in value.split(|&b| b == b',') {
                        let len = match number(n.trim_ascii(), 10) {
                            // Some servers tell an unknown length as -1.
                            Err(_) if form == Form::One => continue,
                            len => len.map_err(|_| Malformed::Length)?,
                        };
                        if length.replace(len).is_some_and(|x| x != len) {
                            return Err(Malformed::Length.into());
                        }
                    }
                }
                if key.eq_ignore_ascii_case(b"transfer-encoding") {
                    let plain = value.eq_ignore_ascii_case(b"chunked");
                    if form == Form::One && value.eq_ignore_ascii_case(b"identity") {
                        continue;
                    }
                    if form != Form::Switch && (chunked || !plain) {
                        return Err(bad());
                    }
                    chunked = true
                }
            }
            let named = |(name, _): &&(Vec<u8>, Vec<u8>)| {
                chunked && name.eq_ignore_ascii_case(b"transfer-encoding")
            };
            let transfer = fields.iter().filter(named).map(|(_, value)| &value[..]);
            let transfer = coding::chunked(transfer);
            // The chunks count and not the length, but no other reply comes over a connection
            // whose server has both (RFC 9112 section 6.3).
            let both = length.is_some() && transfer.is_some();
            if matches!(status, 100..200) && !switched {
                continue;
            }
            let framing = if head || matches!(status, 204 | 304) {
                Framing::Empty
            } else if switched {
                // What the other protocol sends has none of the framing of HTTP.
                Framing::Close
            } else if let Some(chunked) = transfer {
                match chunked {
                    true => Framing::Chunked,
                    false => Framing::Close,
                }
            } else if let Some(n) = length {
                Framing::Length(n)
            } else {
                Framing::Close
            };
            let says = |word: &[u8]| {
                let named =
                    |(name, _): &&(Vec<u8>, Vec<u8>)| name.eq_ignore_ascii_case(b"connection");
                let values = fields.iter().filter(named).map(|(_, value)| value);
                let mut words = values.flat_map(|value| value.split(|b| *b == b','));
                words.any(|own| own.trim_ascii().eq_ignore_ascii_case(word))
            };
            let lasts = !says(b"close") && (version != "1" || says(b"keep-alive"));
            // Status 101 has no body in HTTP, so its end is not that of the connection.
            let ends = matches!(framing, Framing::Close) && status != 101;
            return Ok(Self {
                lasts: lasts && !both && !ends,
                version,
                status,
                reason: reason.to_vec(),
                trailer: Rc::default(),
                rows: match form {
                    Form::Switch => ROWS - rows,
                    _ => usize::MAX,
                },
                fields,
                framing,
            });
        }
    }
    /// Read the body up to the end of the connection, whatever length the
    /// server gave. A reply that never has a body still has none.
    pub fn to_end(&mut self) {
        if matches!(self.framing, Framing::Length(_)) {
            self.framing = Framing::Close;
            self.lasts = false;
        }
    }
    /// Whether the server takes another request after this reply's body (RFC
    /// 9112 section 9.3).
    pub fn lasts(&self) -> bool {
        self.lasts
    }
    pub fn copy_body(self, input: &mut impl BufRead, mut out: impl Write) -> io::Result<u64> {
        let mut body = self.body(input);
        let mut small = Vec::new();
        // Each part goes out as it lies in the input, and small chunks that are there together.
        loop {
            match body.gather(usize::MAX, |part| small.extend(part)) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                gathered => gathered?,
            }
            if !small.is_empty() {
                out.write_all(&small)?;
                small.clear();
            }
            let part = match body.fill_buf() {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                part => part?,
            };
            let size = part.len();
            if size == 0 {
                return Ok(body.count);
            }
            let sent = out.write_all(part);
            // It arrived, wherever it went.
            body.consume(size);
            sent?;
        }
    }
    /// Like copy_body, undoing the codings of the reply: gzip, deflate, br, and
    /// zstd, or a chain of them. `content` is for those of the content, and
    /// `transfer` tells whether the request asked for those of the transfer. The
    /// result is the length of the content before its codings are undone.
    pub fn copy_decoded(
        self,
        input: &mut impl BufRead,
        out: impl Write,
        content: bool,
        transfer: bool,
    ) -> io::Result<u64> {
        let codings = coding::Codings::new(
            self.headers(b"Transfer-Encoding"),
            self.headers(b"Content-Encoding").filter(|_| content),
            transfer,
        )?;
        if codings.is_empty() {
            return self.copy_body(input, out);
        }
        let mut body = BufReader::with_capacity(1 << 16, self.body(input));
        let size = codings.undo(&mut body, out)?;
        Ok(size.unwrap_or(body.get_ref().count))
    }
    /// The bytes of the body, without its framing.
    pub fn body<R: BufRead>(self, input: R) -> Body<R> {
        Body {
            input,
            state: match self.framing {
                Framing::Empty => State::Done,
                Framing::Close => State::Close,
                Framing::Length(n) => State::Counted(n),
                Framing::Chunked => State::Size,
            },
            chunked: matches!(self.framing, Framing::Chunked),
            count: 0,
            rows: self.rows,
            trailer: self.trailer,
        }
    }
    /// The file name of a Content-Disposition field (RFC 6266), without any
    /// directory. Names that no file can have give None.
    pub fn disposition(&self) -> Option<Vec<u8>> {
        let field = self.header(b"Content-Disposition")?;
        // Some servers leave out what the reply is.
        let (first, more) = url::split(field, b';');
        let mut rest = if first.contains(&b'=') { field } else { more };
        while !rest.is_empty() {
            let (key, tail) = url::split(rest, b'=');
            let tail = tail.trim_ascii_start();
            let mut value = Vec::new();
            if let Some(mut quoted) = tail.strip_prefix(b"\"") {
                loop {
                    let (&byte, after) = quoted.split_first()?;
                    quoted = after;
                    match byte {
                        b'"' => break,
                        // Some servers send a path with plain backslashes.
                        b'\\' if matches!(after, [b'"' | b'\\', ..]) => {
                            value.push(after[0]);
                            quoted = &after[1..];
                        }
                        _ => value.push(byte),
                    }
                }
                rest = url::split(quoted, b';').1;
            } else {
                let (word, after) = url::split(tail, b';');
                value.extend(word.trim_ascii());
                rest = after;
            }
            if key.trim_ascii().eq_ignore_ascii_case(b"filename") {
                let name = value.rsplit(|b| matches!(b, b'/' | b'\\')).next()?;
                let usable = !matches!(name, b"" | b"." | b"..")
                    && !name.iter().any(|b| b.is_ascii_control());
                return usable.then(|| name.to_vec());
            }
        }
        None
    }
}

/// A chunk of at most 4095 bytes that is not the last one, and what comes after it.
fn small(text: &[u8]) -> Option<(&[u8], &[u8])> {
    let digits = text.iter().take(3).take_while(|b| b.is_ascii_hexdigit());
    let (digits, rest) = text.split_at(digits.count());
    let size = usize::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()?;
    let (part, rest) = rest.strip_prefix(b"\r\n")?.split_at_checked(size)?;
    Some((part, rest.strip_prefix(b"\r\n")?)).filter(|_| size > 0)
}

enum State {
    /// The end of the connection ends the body.
    Close,
    /// This many bytes are left, of the body or of a chunk.
    Counted(u64),
    /// A chunk's size line comes next.
    Size,
    Done,
}
/// The bytes of a body, without its framing.
pub struct Body<R> {
    input: R,
    state: State,
    chunked: bool,
    count: u64,
    /// How many more fields can follow the last chunk.
    rows: usize,
    trailer: Rc<RefCell<Vec<u8>>>,
}
impl<R: BufRead> Read for Body<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut at = 0;
        self.gather(buf.len(), |part| {
            buf[at..][..part.len()].copy_from_slice(part);
            at += part.len();
        })?;
        if at > 0 {
            return Ok(at);
        }
        let n = match self.left()? {
            Some(0) => return Ok(0),
            Some(left) => self.input.by_ref().take(left).read(buf)?,
            None => self.input.read(buf)?,
        };
        self.took(n)
    }
}
impl<R: BufRead> BufRead for Body<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        let left = match self.left()? {
            Some(0) => return Ok(&[]),
            left => left,
        };
        let part = self.input.fill_buf()?;
        let most = left.map_or(usize::MAX, |left| left.try_into().unwrap_or(usize::MAX));
        if part.is_empty() && left.is_some() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(&part[..part.len().min(most)])
    }
    fn consume(&mut self, n: usize) {
        self.input.consume(n);
        // There is an error for no bytes alone.
        let _ = self.took(n);
    }
}
impl<R: BufRead> Body<R> {
    /// Take the small chunks that come next and lie in the input as a whole, without a wait for
    /// more. Anything out of the ordinary is left to the reader of one chunk.
    fn gather(&mut self, room: usize, mut put: impl FnMut(&[u8])) -> io::Result<()> {
        let ended = matches!(self.state, State::Counted(0));
        if !self.chunked || !ended && !matches!(self.state, State::Size) {
            return Ok(());
        }
        let text = self.input.fill_buf()?;
        let (mut rest, mut size) = (text, 0);
        if ended {
            let Some(after) = rest.strip_prefix(b"\r\n") else {
                return Ok(());
            };
            rest = after;
        }
        while let Some((part, after)) = small(rest).filter(|(part, _)| part.len() <= room - size) {
            put(part);
            size += part.len();
            rest = after;
        }
        if size > 0 {
            let used = text.len() - rest.len();
            self.input.consume(used);
            self.count += size as u64;
            self.state = State::Size;
        }
        Ok(())
    }
    fn took(&mut self, n: usize) -> io::Result<usize> {
        self.count += n as u64;
        if let State::Counted(left) = &mut self.state {
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            *left -= n as u64;
        }
        Ok(n)
    }
    /// How many bytes the body or its next chunk has left, or None up to the end of the
    /// connection. This reads what comes between two chunks.
    fn left(&mut self) -> io::Result<Option<u64>> {
        loop {
            match self.state {
                State::Close => return Ok(None),
                State::Done => return Ok(Some(0)),
                State::Counted(0) if !self.chunked => self.state = State::Done,
                State::Counted(0) => {
                    let mut left = 2;
                    match line(&mut self.input, &mut left) {
                        Ok(row) if row.is_empty() => {}
                        Err(e) if left > 0 => return Err(e),
                        _ => return Err(Malformed::Chunk.into()),
                    }
                    self.state = State::Size;
                }
                State::Counted(left) => return Ok(Some(left)),
                State::Size => {
                    let row = line(&mut self.input, &mut 8192)?;
                    let size = url::split(&row, b';').0.trim_ascii();
                    if let Some(byte) = row.first().filter(|b| !b.is_ascii_hexdigit()) {
                        return Err(Malformed::Size(*byte).into());
                    }
                    if size.len() > 16 {
                        return Err(Malformed::Digits.into());
                    }
                    if let Some(size) = size
                        .try_into()
                        .ok()
                        .filter(|_| size[0] > b'7' && size.iter().all(u8::is_ascii_hexdigit))
                    {
                        return Err(Malformed::Beyond(size).into());
                    }
                    self.state = match number(size, 16)? {
                        0 => {
                            let mut budget = 65536;
                            loop {
                                let row = line(&mut self.input, &mut budget)?;
                                if row.is_empty() {
                                    break;
                                }
                                field(&row).map_err(|_| Malformed::Trailer)?;
                                self.rows = self.rows.checked_sub(1).ok_or(Malformed::Rows)?;
                                let mut trailer = self.trailer.borrow_mut();
                                trailer.extend(row);
                                trailer.extend(b"\r\n");
                            }
                            State::Done
                        }
                        n => State::Counted(n),
                    }
                }
            }
        }
    }
}
