//! RFC 5322 sections 2.2, 3.4, and 3.6.3. Keep the original field bytes
//! for transport and unfold a separate copy only for envelope extraction.
use crate::{relay::Reply, tables::Tables};
use std::io::{self, BufRead, Read, Write};

pub fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "invalid message or address")
}

pub struct Message {
    pub recipients: Vec<Vec<u8>>,
    pub headers: Vec<Vec<u8>>,
    pub done: bool,
    pub continued: bool,
    pub first: Option<Vec<u8>>,
}

/// The fields that hold addresses (RFC 5322, sections 3.6.2, 3.6.3, and 3.6.6).
const ADDRESSES: &[&[u8]] = &[
    b"from",
    b"sender",
    b"reply-to",
    b"to",
    b"cc",
    b"resent-from",
    b"resent-sender",
    b"resent-to",
    b"resent-cc",
];

/// Those whose addresses are the sender's.
const SENDERS: &[&[u8]] = &[
    b"from",
    b"sender",
    b"reply-to",
    b"errors-to",
    b"disposition-notification-to",
    b"resent-from",
    b"resent-sender",
    b"resent-reply-to",
];

impl Message {
    pub fn count(&self, name: &[u8]) -> usize {
        self.headers.iter().filter(|h| key_of(h) == name).count()
    }
    /// Add the host to the addresses of the header that have none.
    pub fn complete(&mut self, host: &[u8]) {
        self.complete_in(ADDRESSES, host);
    }
    pub fn complete_in(&mut self, fields: &[&[u8]], host: &[u8]) {
        self.rewrite(fields, &mut |address, whole| (!whole).then(|| [address, b"@", host].concat()));
    }
    /// Give the senders the addresses that they have elsewhere.
    /// Without an answer about one of them all stay as they are.
    pub fn rename(&mut self, tables: &Tables, host: &[u8]) -> Result<(), Reply> {
        let mut done = Ok(());
        let old = self.headers.clone();
        self.rewrite(SENDERS, &mut |address, _| {
            tables.sender(address, host).unwrap_or_else(|reply| {
                done = Err(reply);
                None
            })
        });
        if done.is_err() {
            self.headers = old;
        }
        done
    }
    /// The header of a message that this command wrote.
    pub fn header(input: &mut impl BufRead) -> io::Result<Self> {
        let mut headers: Vec<Vec<u8>> = Vec::new();
        let mut left = input.take(1 << 20);
        loop {
            let mut line = Vec::new();
            left.read_until(b'\n', &mut line)?;
            if line.pop() != Some(b'\n') {
                return Err(invalid());
            }
            match (line.first(), headers.last_mut()) {
                (None, _) => break,
                (Some(b' ' | b'\t'), Some(last)) => {
                    last.extend(b"\r\n");
                    last.extend(line);
                }
                _ => headers.push(line),
            }
        }
        Ok(Self { recipients: Vec::new(), headers, done: false, continued: false, first: None })
    }
    /// Write the header as it is in the queue, without the empty line after it.
    pub fn write(&self, out: &mut dyn Write) -> io::Result<()> {
        for part in self.headers.iter().flat_map(|field| field.split(|&b| b == b'\n')) {
            out.write_all(part.strip_suffix(b"\r").unwrap_or(part))?;
            out.write_all(b"\n")?;
        }
        Ok(())
    }
    fn rewrite(&mut self, fields: &[&[u8]], what: &mut dyn FnMut(&[u8], bool) -> Option<Vec<u8>>) {
        for header in &mut self.headers {
            let key = key_of(header);
            if fields.contains(&&key[..]) {
                let value = crate::address::rewrite(&header[key.len() + 1..], what);
                header.truncate(key.len() + 1);
                header.extend(value);
            }
        }
    }
    pub fn has(&self, name: &[u8]) -> bool {
        self.count(name) > 0
    }
}

/// The name of a field, in small letters. A colon follows it at once: `parse` drops
/// what stands between them.
fn key_of(header: &[u8]) -> Vec<u8> {
    let colon = header.iter().position(|&b| b == b':');
    header[..colon.unwrap_or(0)].to_ascii_lowercase()
}

// Split body data without interpreting a trailing fragment as a dot line.
// During header recognition retain a whole field line up to the header budget.
pub fn line(
    input: &mut impl BufRead,
    ignore_dot: bool,
    continued: &mut bool,
    limit: usize,
) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    let fragment = *continued;
    *continued = false;
    loop {
        let buf = input.fill_buf()?;
        if buf.is_empty() {
            if bytes.is_empty() {
                return Ok(None);
            }
            break;
        }
        let end = buf
            .iter()
            .take(limit - bytes.len())
            .position(|b| matches!(b, 10 | 13))
            .unwrap_or(buf.len().min(limit - bytes.len()));
        bytes.extend_from_slice(&buf[..end]);
        let next = buf.get(end).copied();
        input.consume(end);
        match next {
            Some(b @ (10 | 13)) => {
                input.consume(1);
                if b == 13 && input.fill_buf()?.first() == Some(&10) {
                    input.consume(1);
                }
                break;
            }
            Some(_) => {
                *continued = true;
                break;
            }
            None => {}
        }
    }
    Ok((ignore_dot || fragment || bytes != b".").then_some(bytes))
}

// Split outside a quoted local part, domain literal, angle address, or
// nested comment. Discard display names and group labels from the envelope.
pub fn addresses(value: &[u8], out: &mut Vec<Vec<u8>>) -> io::Result<()> {
    let mut part = Vec::new();
    let mut quote = None;
    let mut comment = 0;
    let mut angle = false;
    let mut closed = false;
    let mut escape = false;
    for &b in value.iter().chain([b','].iter()) {
        if matches!(b, 0 | 10 | 13) {
            return Err(invalid());
        }
        if escape {
            escape = false;
            if comment == 0 {
                part.push(b)
            }
        } else if b == b'\\' && (comment > 0 || quote.is_some()) {
            escape = true;
            if comment == 0 {
                part.push(b)
            }
        } else if comment > 0 {
            match b {
                b'(' => comment += 1,
                b')' => comment -= 1,
                _ => {}
            }
        } else if quote.is_some() {
            if quote == Some(b) {
                quote = None
            }
            part.push(b);
        } else {
            match b {
                b'(' => comment = 1,
                b',' | b';' if !angle => {
                    let address = part.trim_ascii();
                    if !address.is_empty() {
                        if address.len() > 254 || out.len() >= 1024 {
                            return Err(invalid());
                        }
                        if !out.iter().any(|a| a == address) {
                            out.push(address.to_vec())
                        }
                    }
                    part.clear();
                    closed = false;
                }
                b' ' | b'\t' if closed => {}
                _ if closed => return Err(invalid()),
                b'"' | b'[' => {
                    quote = Some(if b == b'[' { b']' } else { b });
                    part.push(b)
                }
                b':' if !angle => part.clear(),
                b'<' if !angle => {
                    angle = true;
                    part.clear();
                }
                b'>' if angle => {
                    angle = false;
                    closed = true;
                }
                b'<' | b'>' | b')' | b',' | b';' => return Err(invalid()),
                _ => part.push(b),
            }
        }
    }
    if comment != 0 || angle || quote.is_some() || escape {
        return Err(invalid());
    }
    Ok(())
}

/// Whether a line starts a field of a header.
pub fn is_field(line: &[u8]) -> bool {
    let colon = line.iter().position(|&b| b == b':');
    let name = line[..colon.unwrap_or(0)].trim_ascii_end();
    !name.is_empty() && name.iter().all(u8::is_ascii_graphic)
}

pub fn parse(
    input: &mut impl BufRead,
    mut recipients: Vec<Vec<u8>>,
    extract: bool,
    ignore_dot: bool,
) -> io::Result<Message> {
    let mut headers: Vec<Vec<u8>> = Vec::new();
    let mut first = None;
    let mut size = 0;
    let mut continued = false;
    let mut first_line = true;
    let mut done = false;
    loop {
        let Some(mut bytes) = line(input, ignore_dot, &mut continued, 65537)? else {
            done = true;
            break;
        };
        if std::mem::take(&mut first_line) && bytes.starts_with(b"From ") {
            if continued {
                return Err(invalid());
            }
            continue;
        }
        if bytes.is_empty() {
            break;
        }
        let continuation = matches!(bytes.first(), Some(b' ' | b'\t')) && !headers.is_empty();
        let colon = bytes.iter().position(|&b| b == b':');
        let name = colon.map_or(&bytes[..0], |i| bytes[..i].trim_ascii_end());
        let field = is_field(&bytes);
        if !field && !continuation {
            first = Some(bytes);
            break;
        }
        size += bytes.len() + 2;
        if bytes.len() > 998 || size > 65536 {
            return Err(invalid());
        }
        if continuation {
            let last = headers.last_mut().unwrap();
            last.extend(b"\r\n");
            last.extend(bytes);
        } else {
            let name = name.len();
            bytes.drain(name..colon.unwrap_or(name));
            headers.push(bytes);
        }
    }
    // RFC 5322 section 3.6.6 puts the newest resent block first.
    let start = headers
        .iter()
        .position(|h| key_of(h).starts_with(b"resent-"));
    let mut seen_date = false;
    let mut ended = false;
    let mut visible = Vec::new();
    for (index, header) in headers.into_iter().enumerate() {
        let colon = header.iter().position(|&b| b == b':').unwrap();
        let key = key_of(&header);
        let field = if let Some(first) = start {
            if index >= first {
                ended |= !key.starts_with(b"resent-") || (seen_date && key == b"resent-date");
                seen_date |= key == b"resent-date";
            }
            key.strip_prefix(b"resent-").filter(|_| !ended)
        } else {
            Some(key.as_slice())
        };
        if extract && matches!(field, Some(b"to" | b"cc" | b"bcc")) {
            let value: Vec<_> = header[colon + 1..]
                .iter()
                .copied()
                .filter(|b| !matches!(b, 10 | 13))
                .collect();
            addresses(&value, &mut recipients)?;
        }
        // Whoever delivers the message at last says where a report goes.
        if !matches!(key.as_slice(), b"bcc" | b"resent-bcc" | b"return-path") {
            visible.push(header);
        }
    }
    Ok(Message {
        headers: visible,
        recipients,
        first,
        done,
        continued,
    })
}
