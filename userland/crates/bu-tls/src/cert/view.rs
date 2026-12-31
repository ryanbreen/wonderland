//! Certificates, requests, and lists of revoked certificates as they are, for a program that shows
//! them, makes them, or looks for what is wrong with them. Nothing is judged here, and what is
//! encoded in a way that no client would take is shown too.
use super::{public_key, Der, Key};
use bu_cipher::{signature::Salt, sm2};

/// One extension (RFC 5280 section 4.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extension<'a> {
    pub oid: &'a [u8],
    pub critical: bool,
    /// What is in its string.
    pub value: &'a [u8],
}
/// Extensions, from what is inside their sequence.
pub fn extensions(mut list: Der) -> Option<Vec<Extension>> {
    let mut own = Vec::new();
    while list.peek().is_some() {
        let mut one = list.seq()?;
        own.push(Extension {
            oid: one.oid()?,
            critical: match one.peek() {
                Some(1) => one.read(1)? != [0],
                _ => false,
            },
            value: one.read(4)?,
        });
        one.end()?;
    }
    Some(own)
}
/// What of each of the three is signed, how, and the signature.
#[derive(Clone, Copy)]
pub struct Signed<'a> {
    /// With its tag and length.
    pub text: &'a [u8],
    /// What is inside the AlgorithmIdentifier.
    pub algorithm: Der<'a>,
    pub signature: &'a [u8],
}
impl<'a> Signed<'a> {
    /// Read one, and give what is inside the text too.
    pub fn read(raw: &'a [u8]) -> Option<(Self, Der<'a>)> {
        let mut whole = Der::sequence(raw)?;
        let (text, inside) = whole.element(48)?;
        let own = Self {
            text,
            algorithm: whole.seq()?,
            signature: whole.read(3)?.split_first()?.1,
        };
        whole.end()?;
        Some((own, Der(inside)))
    }
    /// Whether this SubjectPublicKeyInfo has the key that signed it. None for a key or an
    /// algorithm that is unknown here.
    pub fn made_by(&self, info: &[u8]) -> Option<bool> {
        let algorithm = super::examine::algorithm(self.algorithm)?;
        let key = key(info)?;
        Some(key.made(algorithm, self.text, self.signature))
    }
    /// The same with the identifier of whoever signed, which only a key for SM2 has.
    pub fn made_by_named(&self, info: &[u8], id: &[u8]) -> Option<bool> {
        let algorithm = super::examine::algorithm(self.algorithm)?;
        let key = key(info)?;
        let Key::Sm2(point) = key else {
            return Some(false);
        };
        let digest = sm2::sm3(&[&sm2::front(id, point)?, self.text]);
        Some(key.made_digest(algorithm, &digest, self.signature, Salt::ANY))
    }
}
/// The key of a SubjectPublicKeyInfo, if it can sign.
pub fn key(info: &[u8]) -> Option<Key<'_>> {
    public_key(Der::sequence(info)?)
}

/// A certificate (RFC 5280 section 4.1).
pub struct View<'a> {
    pub raw: &'a [u8],
    pub signed: Signed<'a>,
    /// The number of the version, which is one less than its name.
    pub version: u8,
    /// The bytes of the integer.
    pub serial: &'a [u8],
    /// The algorithm once more, as it is signed.
    pub algorithm: Der<'a>,
    /// Names, times, and the key with their tags and lengths.
    pub issuer: &'a [u8],
    pub start: &'a [u8],
    pub end: &'a [u8],
    pub subject: &'a [u8],
    pub info: &'a [u8],
    pub extensions: Vec<Extension<'a>>,
}
fn version(mut own: Der) -> Option<u8> {
    match own.read(2)? {
        [version] => Some(*version),
        _ => None,
    }
}
fn any<'a>(own: &mut Der<'a>) -> Option<&'a [u8]> {
    let tag = own.peek()?;
    Some(own.element(tag)?.0)
}
impl<'a> View<'a> {
    pub fn read(raw: &'a [u8]) -> Option<Self> {
        let (signed, mut own) = Signed::read(raw)?;
        let version = match own.peek()? {
            0xa0 => version(Der(own.read(0xa0)?))?,
            _ => 0,
        };
        let serial = own.read(2).filter(|own| !own.is_empty())?;
        let algorithm = own.seq()?;
        let issuer = own.element(48)?.0;
        let mut span = own.seq()?;
        let (start, end) = (any(&mut span)?, any(&mut span)?);
        let mut view = Self {
            raw,
            signed,
            version,
            serial,
            algorithm,
            issuer,
            start,
            end,
            subject: own.element(48)?.0,
            info: own.element(48)?.0,
            extensions: Vec::new(),
        };
        // Two numbers that no one uses can be before the extensions.
        while let Some(tag) = own.peek() {
            let inside = own.read(tag)?;
            if tag == 0xa3 {
                view.extensions = extensions(Der::sequence(inside)?)?;
            }
        }
        Some(view)
    }
    /// The value of an extension by the last part of its number, 2.5.29.X.
    pub fn extension(&self, last: u8) -> Option<&'a [u8]> {
        let mut own = self.extensions.iter();
        own.find(|own| own.oid == [85, 29, last]).map(|own| own.value)
    }
    /// What the holder of the key calls it (section 4.2.1.2).
    pub fn key_id(&self) -> Option<&'a [u8]> {
        Der(self.extension(14)?).read(4)
    }
    /// Whether its issuer has the same name.
    pub fn own_issuer(&self) -> bool {
        self.issuer == self.subject
    }
}

/// A request for a certificate (RFC 2986 section 4).
pub struct Request<'a> {
    pub signed: Signed<'a>,
    pub version: u8,
    pub subject: &'a [u8],
    pub info: &'a [u8],
    /// The identifier of each attribute, and what is in its set.
    pub attributes: Vec<(&'a [u8], &'a [u8])>,
}
/// The attributes that ask for extensions: that of RFC 2985 section 5.4.2, and Microsoft's.
pub const ASKED: [&[u8]; 2] = [
    b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x0e",
    b"\x2b\x06\x01\x04\x01\x82\x37\x02\x01\x0e",
];
impl<'a> Request<'a> {
    pub fn read(raw: &'a [u8]) -> Option<Self> {
        let (signed, mut own) = Signed::read(raw)?;
        let version = version(own)?;
        own.read(2)?;
        let (subject, info) = (own.element(48)?.0, own.element(48)?.0);
        let mut attributes = Vec::new();
        if own.peek().is_some() {
            let mut list = Der(own.read(0xa0)?);
            while list.peek().is_some() {
                let mut one = list.seq()?;
                attributes.push((one.oid()?, one.read(49)?));
                one.end()?;
            }
        }
        own.end()?;
        Some(Self {
            signed,
            version,
            subject,
            info,
            attributes,
        })
    }
    /// The extensions that it asks for, and none if it has no such attribute.
    pub fn extensions(&self) -> Option<Vec<Extension<'a>>> {
        let mut own = self.attributes.iter();
        match own.find(|(oid, _)| ASKED.contains(oid)) {
            Some((_, set)) => extensions(Der(set).seq()?),
            None => Some(Vec::new()),
        }
    }
}

/// A list of revoked certificates (RFC 5280 section 5.1).
pub struct Listing<'a> {
    pub signed: Signed<'a>,
    pub version: u8,
    pub issuer: &'a [u8],
    pub from: &'a [u8],
    pub until: Option<&'a [u8]>,
    /// The number of each certificate, when it was revoked, and more about it.
    pub entries: Vec<(&'a [u8], &'a [u8], Vec<Extension<'a>>)>,
    pub extensions: Vec<Extension<'a>>,
}
impl<'a> Listing<'a> {
    pub fn read(raw: &'a [u8]) -> Option<Self> {
        let (signed, mut own) = Signed::read(raw)?;
        let version = match own.peek()? {
            2 => {
                let version = version(own)?;
                own.read(2)?;
                version
            }
            _ => 0,
        };
        own.seq()?;
        let (issuer, from) = (own.element(48)?.0, any(&mut own)?);
        let mut list = Self {
            signed,
            version,
            issuer,
            from,
            until: None,
            entries: Vec::new(),
            extensions: Vec::new(),
        };
        if matches!(own.peek(), Some(23 | 24)) {
            list.until = any(&mut own);
        }
        if own.peek() == Some(48) {
            let mut entries = own.seq()?;
            while entries.peek().is_some() {
                let mut one = entries.seq()?;
                let serial = one.read(2).filter(|own| !own.is_empty())?;
                let date = any(&mut one)?;
                let more = match one.peek() {
                    Some(_) => extensions(one.seq()?)?,
                    None => Vec::new(),
                };
                list.entries.push((serial, date, more));
            }
        }
        if own.peek().is_some() {
            list.extensions = extensions(Der::sequence(own.read(0xa0)?)?)?;
        }
        own.end()?;
        Some(list)
    }
}
