//! What HTTP/2 and HTTP/3 have in common: messages that are lists of fields
//! (RFC 9113 section 8, and RFC 9114 section 4), and how they come from and
//! turn into the text of HTTP/1.1.

/// A name and a value.
pub type Field = (Vec<u8>, Vec<u8>);

/// The most bytes of one list of fields, counted as RFC 7541 section 4.1 and
/// RFC 9204 section 3.2.1 do.
pub const LIST: usize = 65536;
/// What a field costs there besides its text.
pub const OVERHEAD: usize = 32;

/// The fields of a request with the header of HTTP/1.1. Those about one
/// connection stay behind (RFC 9113 section 8.2.2).
pub fn request(request: &[u8], secure: bool) -> Option<Vec<Field>> {
    let mut lines = request.split(|b| *b == b'\n').map(<[u8]>::trim_ascii_end);
    let mut words = lines.next()?.split(|b| *b == b' ');
    let (verb, path) = (words.next()?, words.next()?);
    let mut fields = Vec::new();
    let mut authority = None;
    for line in lines.take_while(|line| !line.is_empty()) {
        let (name, value) = crate::url::split(line, b':');
        let (name, value) = (name.to_ascii_lowercase(), value.trim_ascii());
        match &name[..] {
            b"host" => authority = Some(value),
            b"connection" | b"keep-alive" | b"proxy-connection" | b"transfer-encoding"
            | b"upgrade" | b"http2-settings" => {}
            b"te" if value != b"trailers" => {}
            _ => fields.push((name, value.to_vec())),
        }
    }
    let scheme: &[u8] = if secure { b"https" } else { b"http" };
    let own = [
        (&b":method"[..], Some(verb)),
        (b":scheme", Some(scheme)),
        (b":authority", authority),
        (b":path", Some(path)),
    ];
    let own = own.into_iter();
    let own = own.filter_map(|(name, value)| Some((name.to_vec(), value?.to_vec())));
    Some(own.chain(fields).collect())
}

fn legal((name, value): &Field) -> bool {
    crate::token(name)
        && !name.iter().any(u8::is_ascii_uppercase)
        && !value.iter().any(|b| b.is_ascii_control() && *b != 9)
}
/// Whether fields after a body are valid ones.
pub fn trailer(fields: &[Field]) -> bool {
    fields.iter().all(legal)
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
