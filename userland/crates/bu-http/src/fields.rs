//! What HTTP/2 and HTTP/3 have in common: messages that are lists of fields
//! (RFC 9113 section 8, and RFC 9114 section 4), and how a reply turns into the
//! text of HTTP/1.1.

/// A name and a value.
pub type Field = (Vec<u8>, Vec<u8>);

/// The most bytes of one list of fields, counted as RFC 7541 section 4.1 and
/// RFC 9204 section 3.2.1 do.
pub const LIST: usize = 65536;
/// What a field costs there besides its text.
pub const OVERHEAD: usize = 32;

fn legal((name, value): &Field) -> bool {
    crate::token(name)
        && !name.iter().any(u8::is_ascii_uppercase)
        && !value.iter().any(|b| b.is_ascii_control() && *b != 9)
}
/// The fields after a body in the form of HTTP/1.1, if they are valid.
pub fn trailer(fields: &[Field]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for (name, value) in fields {
        out.extend([name, &b": "[..], value.trim_ascii(), b"\r\n"].concat());
    }
    fields.iter().all(legal).then_some(out)
}

/// What the header of a reply says.
pub struct Head {
    pub status: [u8; 3],
    /// The length that it gives.
    pub length: Option<u64>,
}
impl Head {
    /// Whether another header follows.
    pub fn interim(&self) -> bool {
        self.status[0] == b'1'
    }
    /// Whether no body follows, whatever length the header gives.
    pub fn bare(&self) -> bool {
        matches!(&self.status, b"204" | b"304")
    }
}
/// Append the header of a reply in the form of HTTP/1.1, with this version.
/// None means that it is not valid.
pub fn reply(out: &mut Vec<u8>, version: &str, fields: &[Field]) -> Option<Head> {
    let ((name, status), rest) = fields.split_first()?;
    let status = <[u8; 3]>::try_from(&status[..]).ok()?;
    let digits = status.iter().all(u8::is_ascii_digit);
    let real = matches!(status, [b'1'..=b'5', ..]) && &status != b"101";
    if name != b":status" || !digits || !real || !rest.iter().all(legal) {
        return None;
    }
    out.extend(b"HTTP/");
    out.extend(version.as_bytes());
    out.push(b' ');
    out.extend(status);
    out.extend(b" \r\n");
    let mut length = None;
    for (name, value) in rest {
        let value = value.trim_ascii();
        // These belong to HTTP/1.1.
        if name == b"transfer-encoding" || name == b"connection" {
            return None;
        }
        if name == b"content-length" {
            let number = std::str::from_utf8(value).ok().and_then(|n| n.parse().ok());
            let number: u64 = number.filter(|_| value.iter().all(u8::is_ascii_digit))?;
            if length.is_some_and(|other| other != number) {
                return None;
            }
            length = Some(number);
        }
        for part in [&name[..], b": ", value, b"\r\n"] {
            out.extend(part);
        }
    }
    out.extend(b"\r\n");
    Some(Head { status, length })
}
