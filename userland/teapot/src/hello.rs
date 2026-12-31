//! What a client says in the first message of TLS, for whoever only passes it on: RFC 8446
//! sections 4.1.2, 4.2.1, and 5.1, RFC 6066 section 3, and RFC 7301 section 3.1.

/// The facts of a ClientHello. A client that does not speak TLS has none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hello {
    /// The newest version that it can speak.
    pub version: Option<&'static str>,
    pub name: Option<Vec<u8>>,
    /// The protocols inside of TLS, with commas between them.
    pub protocols: Option<Vec<u8>>,
}
#[derive(Debug, PartialEq)]
pub enum Read {
    /// The rest of the message is not here yet.
    Part,
    /// It is no TLS, or none that holds.
    Other,
    Whole(Hello),
}

const HANDSHAKE: u8 = 22;
const CLIENT_HELLO: u8 = 1;
/// The most that a record can have.
const RECORD: usize = 1 << 14;
/// The numbers of the extensions.
const SERVER_NAME: u16 = 0;
const PROTOCOLS: u16 = 16;
const VERSIONS: u16 = 43;

/// What is left of a message.
struct Bytes<'a>(&'a [u8]);
impl<'a> Bytes<'a> {
    fn take(&mut self, size: usize) -> Option<&'a [u8]> {
        let (own, rest) = self.0.split_at_checked(size)?;
        self.0 = rest;
        Some(own)
    }
    fn number(&mut self, size: usize) -> Option<usize> {
        let own = self.take(size)?;
        Some(
            own.iter()
                .fold(0, |sum, byte| sum << 8 | usize::from(*byte)),
        )
    }
    /// Bytes behind their number, which has so many bytes itself.
    fn list(&mut self, size: usize) -> Option<Self> {
        let count = self.number(size)?;
        self.take(count).map(Bytes)
    }
}

pub fn read(bytes: &[u8]) -> Read {
    let mut message = Vec::new();
    let mut left = Bytes(bytes);
    loop {
        // What is here of a record has to fit, even where the rest is missing.
        if left.0.first().is_some_and(|kind| *kind != HANDSHAKE)
            || left.0.get(1).is_some_and(|major| *major != 3)
        {
            return Read::Other;
        }
        let Some(size) = left.0.get(3..5) else {
            return Read::Part;
        };
        let size = usize::from(u16::from_be_bytes([size[0], size[1]]));
        if size == 0 || size > RECORD {
            return Read::Other;
        }
        let here = &left.0[5..];
        message.extend(&here[..size.min(here.len())]);
        if message.first().is_some_and(|kind| *kind != CLIENT_HELLO) {
            return Read::Other;
        }
        if let Some(&[high, middle, low]) = message.get(1..4) {
            let whole = usize::from(high) << 16 | usize::from(middle) << 8 | usize::from(low);
            if let Some(body) = message.get(4..4 + whole) {
                return hello(body).map_or(Read::Other, Read::Whole);
            }
        }
        if here.len() <= size {
            return Read::Part;
        }
        left.0 = &here[size..];
    }
}
fn hello(body: &[u8]) -> Option<Hello> {
    let mut body = Bytes(body);
    let mut version = body.number(2)?;
    let mut found = Hello::default();
    body.take(32)?;
    let (_session, _suites, _methods) = (body.list(1)?, body.list(2)?, body.list(1)?);
    if !body.0.is_empty() {
        let mut extensions = body.list(2)?;
        while !extensions.0.is_empty() {
            let kind = extensions.number(2)?;
            let mut own = extensions.list(2)?;
            match kind as u16 {
                SERVER_NAME => {
                    let mut names = own.list(2)?;
                    while !names.0.is_empty() {
                        let (kind, name) = (names.number(1)?, names.list(2)?);
                        if kind == 0 && found.name.is_none() {
                            found.name = Some(name.0.into());
                        }
                    }
                }
                PROTOCOLS => {
                    let mut list = own.list(2)?;
                    let mut all: Vec<&[u8]> = Vec::new();
                    while !list.0.is_empty() {
                        all.push(list.list(1)?.0);
                    }
                    found.protocols = Some(all.join(&b','));
                }
                VERSIONS => {
                    let mut list = own.list(1)?;
                    while !list.0.is_empty() {
                        let own = list.number(2)?;
                        // Others are there to see whether a server takes what it does not know.
                        if (0x301..=0x304).contains(&own) {
                            version = version.max(own);
                        }
                    }
                }
                _ => (),
            }
        }
    }
    found.version = match version {
        0x300 => Some("SSLv3"),
        0x301 => Some("TLSv1"),
        0x302 => Some("TLSv1.1"),
        0x303 => Some("TLSv1.2"),
        0x304 => Some("TLSv1.3"),
        _ => None,
    };
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn behind(size: usize, bytes: &[u8]) -> Vec<u8> {
        let count = bytes.len().to_be_bytes();
        [&count[8 - size..], bytes].concat()
    }
    fn message() -> Vec<u8> {
        let name = behind(2, &[&[0][..], &behind(2, b"a.test")].concat());
        let protocols = behind(2, &[behind(1, b"h2"), behind(1, b"http/1.1")].concat());
        let versions = behind(1, &[0x7a, 0x7a, 3, 4, 3, 3]);
        let extensions = [
            &[0, 0][..],
            &behind(2, &name),
            &[0, 16],
            &behind(2, &protocols),
            &[0, 43],
            &behind(2, &versions),
        ];
        let body = [
            &[3, 3][..],
            &[7; 32],
            &behind(1, &[]),
            &behind(2, &[19, 1]),
            &behind(1, &[0]),
            &behind(2, &extensions.concat()),
        ];
        [&[1][..], &behind(3, &body.concat())].concat()
    }
    fn records(message: &[u8], size: usize) -> Vec<u8> {
        let record = |part: &[u8]| [&[22, 3, 1][..], &behind(2, part)].concat();
        message.chunks(size).flat_map(record).collect()
    }

    #[test]
    fn facts_of_a_client() {
        let found = Read::Whole(Hello {
            version: Some("TLSv1.3"),
            name: Some(b"a.test".into()),
            protocols: Some(b"h2,http/1.1".into()),
        });
        let message = message();
        for size in [1, 3, 50, 1000] {
            let bytes = records(&message, size);
            assert_eq!(read(&bytes), found, "{size}");
            for end in 0..bytes.len() {
                assert_eq!(read(&bytes[..end]), Read::Part, "{size} {end}");
            }
        }
        assert_eq!(read(b"GET / HTTP/1.1\r\n"), Read::Other);
        assert_eq!(read(b"\x16\x03\x01\x00\x00"), Read::Other);
        assert_eq!(read(b"\x16\x03\x01\x00\x01\x02"), Read::Other);
    }
    #[test]
    fn damaged_messages() {
        let whole = records(&message(), 40);
        let mut seed = 7u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) as usize
        };
        for _ in 0..20_000 {
            let mut bytes = whole.clone();
            for _ in 0..=next() % 4 {
                let at = next() % bytes.len();
                bytes[at] = next() as u8;
            }
            bytes.truncate(next() % (bytes.len() + 1));
            read(&bytes);
        }
    }
}
