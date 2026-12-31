//! URI references (RFC 3986). Never decode delimiters before component splitting.
use std::io::{self, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scheme {
    Http,
    Https,
    Ftp,
    /// FTP over TLS. `Url` reads no name for it, so a caller that speaks it says
    /// so itself.
    Ftps,
}
impl Scheme {
    /// Whether this is FTP, with TLS or without.
    pub fn is_ftp(self) -> bool {
        matches!(self, Self::Ftp | Self::Ftps)
    }
}

#[derive(Clone, Hash)]
pub struct Url {
    pub scheme: Scheme,
    pub host: Vec<u8>,
    pub authority: Vec<u8>,
    pub port: u16,
    pub target: Vec<u8>,
    pub login: Option<Vec<u8>>,
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "invalid URL or file name")
}
pub fn split(input: &[u8], sep: u8) -> (&[u8], &[u8]) {
    input
        .iter()
        .position(|b| *b == sep)
        .map_or((input, &[]), |n| (&input[..n], &input[n + 1..]))
}
pub fn decode(mut b: &[u8]) -> Vec<u8> {
    // It can be a password, so nothing of it stays in a buffer that was too small.
    let mut v = Vec::with_capacity(b.len());
    while let Some((&ch, tail)) = b.split_first() {
        if ch == b'%' && tail.len() >= 2 && tail[..2].iter().all(u8::is_ascii_hexdigit) {
            let n = u8::from_str_radix(std::str::from_utf8(&tail[..2]).unwrap(), 16).unwrap();
            v.push(n);
            b = &tail[2..];
        } else {
            v.push(ch);
            b = tail
        }
    }
    v
}
fn component(b: &[u8]) -> Result<Vec<u8>> {
    let name = decode(b);
    if matches!(&name[..], b"" | b"." | b"..") || name.contains(&0) || name.contains(&b'/') {
        return Err(invalid());
    }
    Ok(name)
}
pub fn encode(bytes: &[u8]) -> Vec<u8> {
    const HEX: &[u8] = b"0123456789ABCDEF";
    let mut out = Vec::new();
    for &ch in bytes {
        if !ch.is_ascii_graphic()
            || matches!(
                ch,
                b'"' | b'<' | b'>' | b'\\' | b'^' | b'{' | b'}' | b'|' | b'\x60'
            )
        {
            out.extend([b'%', HEX[(ch >> 4) as usize], HEX[(ch & 15) as usize]]);
        } else {
            out.push(ch)
        }
    }
    out
}
/// A path and a query with their characters as the user typed them, as far as
/// a request line can have them.
pub fn typed(target: &[u8]) -> Vec<u8> {
    let query = target.iter().position(|b| *b == b'?');
    let mut out = Vec::new();
    for (at, &byte) in target.iter().enumerate() {
        match byte {
            0x80.. if query.is_some_and(|query| at > query) => out.push(byte),
            _ if byte.is_ascii_graphic() => out.push(byte),
            _ => out.extend(format!("%{byte:02x}").bytes()),
        }
    }
    out
}
/// The most bytes of a URL, except for one that the user typed, which can carry
/// a lot of data.
const MOST: usize = 8192;
/// Whether a part of a path is this many dots. A browser takes "%2e" for one
/// (the URL standard of WHATWG, section 4.1), and so does curl.
fn dots(piece: &[u8], count: usize, typed: bool) -> bool {
    let own = &b".."[..count];
    piece == own || typed && piece.len() <= 6 && decode(piece) == own
}
fn path(raw: &[u8], typed: bool) -> Result<Vec<u8>> {
    let raw = split(raw, b'#').0;
    let p = split(raw, b'?').0;
    let mut result = vec![b'/'];
    let mut pieces = p
        .strip_prefix(b"/")
        .unwrap_or(p)
        .split(|b| *b == b'/')
        .peekable();
    while let Some(piece) = pieces.next() {
        match piece {
            _ if dots(piece, 1, typed) => {}
            _ if dots(piece, 2, typed) => {
                if result.len() > 1 {
                    result.pop();
                    result.truncate(result.iter().rposition(|&b| b == b'/').unwrap() + 1)
                }
            }
            _ => {
                result.extend(piece);
                if pieces.peek().is_some() {
                    result.push(b'/')
                }
            }
        }
    }
    result.extend(&raw[p.len()..]);
    let target = if typed {
        self::typed(&result)
    } else {
        encode(&result)
    };
    if !typed && target.len() > MOST {
        return Err(invalid());
    }
    Ok(target)
}
impl Url {
    /// A URL the user typed or listed, which can carry a login.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        Self::read(bytes, true, false)
    }
    /// Like parse, keeping the characters as the user typed them as far
    /// as a request line can.
    pub fn parse_typed(bytes: &[u8]) -> Result<Self> {
        Self::read(bytes, true, true)
    }
    fn read(bytes: &[u8], trusted: bool, typed: bool) -> Result<Self> {
        if !typed && bytes.len() > MOST {
            return Err(invalid());
        }
        let (scheme, raw) = match bytes.windows(3).position(|w| w == b"://") {
            Some(i) => match bytes[..i].to_ascii_lowercase().as_slice() {
                b"http" => (Scheme::Http, &bytes[i + 3..]),
                b"https" => (Scheme::Https, &bytes[i + 3..]),
                b"ftp" => (Scheme::Ftp, &bytes[i + 3..]),
                _ => return Err(invalid()),
            },
            None => (Scheme::Http, bytes),
        };
        Self::absolute(scheme, raw, trusted, typed)
    }
    fn absolute(scheme: Scheme, raw: &[u8], trusted: bool, typed: bool) -> Result<Self> {
        let end = raw
            .iter()
            .position(|b| b"/?#".contains(b))
            .unwrap_or(raw.len());
        let mut authority = &raw[..end];
        let mut login = None;
        if let Some(i) = authority.iter().rposition(|b| *b == b'@') {
            // RFC 9110 section 4.2.4: an HTTP login in a reference from the
            // network is an error, not an instruction.
            if !scheme.is_ftp() && !trusted {
                return Err(invalid());
            }
            login = Some(authority[..i].to_vec());
            authority = &authority[i + 1..];
        }
        let (host, p) = if authority.starts_with(b"[") {
            let i = authority
                .iter()
                .position(|b| *b == b']')
                .ok_or_else(invalid)?;
            let tail = &authority[i + 1..];
            if !tail.is_empty() && !tail.starts_with(b":") {
                return Err(invalid());
            }
            (
                &authority[1..i],
                tail.strip_prefix(b":").unwrap_or_default(),
            )
        } else {
            split(authority, b':')
        };
        // A zone names an interface of this host, so no server hears of it
        // (RFC 6874 sections 2 and 4). A bare "%" is common practice.
        let (host, zone) = if authority.starts_with(b"[") {
            split(host, b'%')
        } else {
            (host, &b""[..])
        };
        let zone = zone
            .strip_prefix(b"25")
            .filter(|z| !z.is_empty())
            .unwrap_or(zone);
        if matches!(host, b"" | b"." | b"..")
            || !zone
                .iter()
                .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(c))
            || host
                .iter()
                .any(|c| !(c.is_ascii_alphanumeric() || b".-_:".contains(c)))
        {
            return Err(invalid());
        }
        let port = if p.is_empty() {
            match scheme {
                Scheme::Http => 80,
                Scheme::Https => 443,
                // Port 990 is for a server that begins with TLS.
                Scheme::Ftp | Scheme::Ftps => 21,
            }
        } else {
            std::str::from_utf8(p)
                .ok()
                .and_then(|s| s.parse::<u16>().ok())
                .filter(|p| *p != 0)
                .ok_or_else(invalid)?
        };
        let mut place = host.to_ascii_lowercase();
        let mut authority = authority.to_ascii_lowercase();
        if !zone.is_empty() {
            let port = split(&authority, b']').1;
            authority = [b"[", &place[..], b"]", port].concat();
            place.push(b'%');
            place.extend(zone);
        }
        Ok(Self {
            scheme,
            host: place,
            authority,
            port,
            login,
            target: path(&raw[end..], typed)?,
        })
    }
    pub fn path(&self) -> &[u8] {
        split(&self.target, b'?').0
    }
    pub fn dir(&self) -> &[u8] {
        let p = self.path();
        // The target "*" is about the server and has no directory.
        &p[..p.iter().rposition(|b| *b == b'/').map_or(0, |at| at + 1)]
    }
    pub fn filename(&self) -> Result<Vec<u8>> {
        let mut name = match &self.path()[self.dir().len()..] {
            b"" => b"index.html".to_vec(),
            raw => component(raw)?,
        };
        for &b in &self.target[self.path().len()..] {
            if b == b'/' {
                name.extend(b"%2F")
            } else {
                name.push(b)
            }
        }
        Ok(name)
    }
    pub fn folders(&self) -> impl Iterator<Item = Result<Vec<u8>>> + '_ {
        std::iter::once(Ok(self.authority.clone())).chain(
            self.dir()
                .split(|b| *b == b'/')
                .filter(|s| !s.is_empty())
                .map(component),
        )
    }
    pub fn resolve(&self, reference: &[u8]) -> Result<Self> {
        self.refer(reference, false)
    }
    /// Like resolve, keeping the characters of the reference, as parse_typed does.
    pub fn resolve_typed(&self, reference: &[u8]) -> Result<Self> {
        self.refer(reference, true)
    }
    fn refer(&self, reference: &[u8], typed: bool) -> Result<Self> {
        let raw = split(reference.trim_ascii(), b'#').0;
        if let Some(rest) = raw.strip_prefix(b"//") {
            return Self::absolute(self.scheme, rest, false, typed);
        }
        if split(split(raw, b'/').0, b'?').0.contains(&b':') {
            if !raw.windows(3).any(|w| w == b"://") {
                return Err(invalid());
            }
            return Self::read(raw, false, typed);
        }
        let mut new = self.clone();
        new.target = match raw.first() {
            None => self.target.clone(),
            Some(b'/') => path(raw, typed)?,
            Some(b'?') => path(&[self.path(), raw].concat(), typed)?,
            _ => path(&[self.dir(), raw].concat(), typed)?,
        };
        Ok(new)
    }
    pub fn allows(&self, url: &Self, no_parent: bool) -> bool {
        self.host == url.host
            && self.port == url.port
            && self.scheme == url.scheme
            && (!no_parent || url.path().starts_with(self.dir()))
    }
}
