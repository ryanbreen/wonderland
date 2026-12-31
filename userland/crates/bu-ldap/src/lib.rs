//! The messages of LDAP (RFC 4511): their values, the requests, and the answers, and a client for a
//! connection that somebody else made.
use bu_secret::Secret;
use std::io::{self, Read, Write};

mod client;
pub mod filter;
pub use client::{Attributes, Client};

/// Types of values: the universal ones, and those of the messages.
pub const FLAG: u8 = 0x01;
pub const NUMBER: u8 = 0x02;
pub const BYTES: u8 = 0x04;
pub const CHOICE: u8 = 0x0a;
pub const LIST: u8 = 0x30;
pub const SET: u8 = 0x31;
pub const BIND: u8 = 0x60;
pub const BOUND: u8 = 0x61;
pub const SEARCH: u8 = 0x63;
pub const ENTRY: u8 = 0x64;
pub const DONE: u8 = 0x65;
pub const MODIFY: u8 = 0x66;
pub const MODIFIED: u8 = 0x67;
pub const ADD: u8 = 0x68;
pub const ADDED: u8 = 0x69;
pub const REFERENCE: u8 = 0x73;
pub const EXTENDED: u8 = 0x77;
pub const EXTENDED_REPLY: u8 = 0x78;
pub const INTERIM: u8 = 0x79;
/// The end of a session: UnbindRequest, which has no value.
pub const UNBIND: [u8; 2] = [0x42, 0];
/// The name of StartTLS (section 4.14.1).
pub const START_TLS: &[u8] = b"1.3.6.1.4.1.1466.20037";
/// The size of the largest message that counts.
pub const LARGEST: usize = 256 << 20;

/// What came is no LDAP, or too large.
#[derive(Debug, PartialEq)]
pub enum Damaged {
    Broken,
    Large,
}
impl From<Damaged> for io::Error {
    fn from(own: Damaged) -> Self {
        let text = match own {
            Damaged::Broken => "the answer is not valid LDAP",
            Damaged::Large => "the answer is too large",
        };
        Self::new(io::ErrorKind::InvalidData, text)
    }
}
pub type Result<T> = std::result::Result<T, Damaged>;

/// A value with its type and its length (section 5.1).
pub fn value(kind: u8, parts: &[&[u8]]) -> Vec<u8> {
    let mut out = head(kind, parts.iter().map(|part| part.len()).sum());
    out.extend(parts.concat());
    out
}
/// The type and the length alone.
fn head(kind: u8, size: usize) -> Vec<u8> {
    let mut out = vec![kind];
    if size < 0x80 {
        out.push(size as u8);
    } else {
        let bytes = (size as u64).to_be_bytes();
        let zeros = bytes.iter().take_while(|b| **b == 0).count();
        out.push(0x80 | (bytes.len() - zeros) as u8);
        out.extend(&bytes[zeros..]);
    }
    out
}
/// The same with a value that nothing of may stay in memory.
fn hidden(kind: u8, parts: &[&[u8]]) -> Secret {
    let size = parts.iter().map(|part| part.len()).sum();
    let head = head(kind, size);
    let mut out = Secret::with_room(head.len() + size);
    out.add(&head);
    parts.iter().for_each(|part| out.add(part));
    out
}
/// A message with its number (section 4.1.1). The request in it can have a password.
pub fn message(count: u32, request: &[u8]) -> Secret {
    hidden(LIST, &[&number(count), request])
}
pub fn number(number: u32) -> Vec<u8> {
    let bytes = [&[0][..], &number.to_be_bytes()].concat();
    // The first bit is the sign.
    let zeros = bytes.windows(2).take_while(|w| w[0] == 0 && w[1] < 0x80);
    value(NUMBER, &[&bytes[zeros.count()..]])
}
/// Some values of one kind in a row.
fn each<T: AsRef<[u8]>>(all: &[T]) -> Vec<u8> {
    let all = all.iter().map(|own| value(BYTES, &[own.as_ref()]));
    all.collect::<Vec<_>>().concat()
}
/// The type of the first value, where its content starts, and where it ends.
/// The result is None while the bytes do not tell.
pub fn frame(bytes: &[u8]) -> Result<Option<(u8, usize, usize)>> {
    let [kind, first, rest @ ..] = bytes else {
        return Ok(None);
    };
    let count = usize::from(first & 0x7f);
    let (start, size) = match first {
        0..=0x7f => (2, count),
        // No length can be open here (section 5.1).
        0x81..=0x88 => {
            let Some(size) = rest.get(..count) else {
                return Ok(None);
            };
            let size = size.iter().fold(0, |all: u64, b| all << 8 | u64::from(*b));
            let size = usize::try_from(size).unwrap_or(usize::MAX);
            (2 + count, size)
        }
        _ => return Err(Damaged::Broken),
    };
    if size > LARGEST {
        return Err(Damaged::Large);
    }
    Ok(Some((*kind, start, start + size)))
}
/// The values in a value that came as a whole.
pub struct Values<'a>(pub &'a [u8]);
impl<'a> Values<'a> {
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<(u8, &'a [u8])>> {
        if self.0.is_empty() {
            return Ok(None);
        }
        let (kind, start, end) = frame(self.0)?.ok_or(Damaged::Broken)?;
        let own = self.0.get(start..end).ok_or(Damaged::Broken)?;
        self.0 = &self.0[end..];
        Ok(Some((kind, own)))
    }
    pub fn take(&mut self, kind: u8) -> Result<&'a [u8]> {
        match self.next()? {
            Some((own, bytes)) if own == kind => Ok(bytes),
            _ => Err(Damaged::Broken),
        }
    }
    pub fn number(&mut self, kind: u8) -> Result<u32> {
        let bytes = self.take(kind)?;
        if bytes.is_empty() || bytes.len() > 5 || bytes[0] >= 0x80 {
            return Err(Damaged::Broken);
        }
        let number = bytes.iter().fold(0, |all: u64, b| all << 8 | u64::from(*b));
        u32::try_from(number).map_err(|_| Damaged::Broken)
    }
}

/// What the end of an operation says (section 4.1.9).
#[derive(Debug)]
pub struct End {
    pub code: u32,
    pub text: Vec<u8>,
    /// What the server says to a step of a login.
    pub proof: Option<Vec<u8>>,
}
impl End {
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let mut values = Values(bytes);
        let code = values.number(CHOICE)?;
        values.take(BYTES)?;
        let text = values.take(BYTES)?.to_vec();
        let mut proof = None;
        while let Some((kind, bytes)) = values.next()? {
            if kind == 0x87 {
                proof = Some(bytes.to_vec());
            }
        }
        Ok(Self { code, text, proof })
    }
}

/// Where a search looks (section 4.5.1.2).
pub const THIS: u8 = 0;
pub const BELOW: u8 = 2;
/// The request of a search (section 4.5.1). An alias is an entry like any other. A limit of 0 is
/// none.
pub fn search<T: AsRef<[u8]>>(
    base: &[u8],
    scope: u8,
    seconds: u32,
    filter: &[u8],
    names: &[T],
) -> Vec<u8> {
    let parts = [
        value(BYTES, &[base]),
        value(CHOICE, &[&[scope]]),
        value(CHOICE, &[&[0]]),
        number(0),
        number(seconds),
        value(FLAG, &[&[0]]),
        filter.to_vec(),
        value(LIST, &[&each(names)]),
    ];
    value(SEARCH, &[&parts.concat()])
}
/// The request of a login (section 4.2): 0x80 is the kind of a password.
pub fn bind(user: &[u8], kind: u8, proof: &[u8]) -> Secret {
    let proof = hidden(kind, &[proof]);
    hidden(BIND, &[&number(3), &value(BYTES, &[user]), &proof])
}
/// The request to turn to TLS (section 4.14).
pub fn start_tls() -> Vec<u8> {
    value(EXTENDED, &[&value(0x80, &[START_TLS])])
}
/// An attribute with its values, for an entry.
pub type Attribute<'a> = (&'a str, Vec<Vec<u8>>);
fn attribute((name, values): &Attribute<'_>) -> Vec<u8> {
    let parts = [
        value(BYTES, &[name.as_bytes()]),
        value(SET, &[&each(values)]),
    ];
    value(LIST, &[&parts.concat()])
}
/// The request for a new entry (section 4.7).
pub fn add(name: &[u8], all: &[Attribute<'_>]) -> Vec<u8> {
    let all = all.iter().map(attribute).collect::<Vec<_>>().concat();
    value(ADD, &[&value(BYTES, &[name]), &value(LIST, &[&all])])
}
/// The request to give attributes of an entry these values in place of what they have (section
/// 4.6). One without values goes away.
pub fn replace(name: &[u8], all: &[Attribute<'_>]) -> Vec<u8> {
    let all = all.iter().map(|own| {
        let kind = value(CHOICE, &[&[2]]);
        value(LIST, &[&kind, &attribute(own)])
    });
    let all = all.collect::<Vec<_>>().concat();
    value(MODIFY, &[&value(BYTES, &[name]), &value(LIST, &[&all])])
}

#[test]
fn values() {
    // The lengths around each change of their form (section 5.1).
    for (size, want) in [
        (0, &[4, 0][..]),
        (127, &[4, 127]),
        (128, &[4, 0x81, 128]),
        (256, &[4, 0x82, 1, 0]),
        (65_536, &[4, 0x83, 1, 0, 0]),
    ] {
        let out = value(BYTES, &[&vec![0; size]]);
        assert_eq!(&out[..want.len()], want);
        assert_eq!(frame(&out), Ok(Some((BYTES, want.len(), out.len()))));
        assert_eq!(frame(&out[..want.len() - 1]), Ok(None));
    }
    for (count, want) in [
        (0, &[2, 1, 0][..]),
        (127, &[2, 1, 127]),
        (128, &[2, 2, 0, 128]),
        (65_536, &[2, 3, 1, 0, 0]),
    ] {
        assert_eq!(number(count), want);
        assert_eq!(Values(want).number(NUMBER), Ok(count));
    }
    // A length that is open, too large, or longer than the value around it.
    assert_eq!(frame(&[LIST, 0x80, 0, 0]), Err(Damaged::Broken));
    assert!(frame(&[LIST, 0x88, 255, 255, 255, 255, 255, 255, 255, 255]).is_err());
    assert_eq!(Values(&[4, 3, 0]).take(BYTES), Err(Damaged::Broken));
}
