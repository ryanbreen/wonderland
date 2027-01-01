//! Certificates, requests, and lists of revoked certificates as they are, for a program that shows
//! them, makes them, or looks for what is wrong with them. Nothing is judged here but
//! the form, and what is encoded in a way that no client would take is shown too.
use super::{
    form::{algorithm, integer, is_whole, key_info, name, oid, time},
    public_key, Der, Key,
};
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
            oid: oid(&mut one)?,
            critical: match one.peek() {
                Some(1) => match one.read(1)? {
                    [own] => *own != 0,
                    _ => return None,
                },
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
    /// How many bits of its last byte do not count. No signature ends within a byte.
    pub spare: u8,
}
impl<'a> Signed<'a> {
    /// From what is inside the bit string of the signature.
    pub fn new(text: &'a [u8], algorithm: Der<'a>, bits: &'a [u8]) -> Option<Self> {
        let (spare, signature) = bits.split_first()?;
        Some(Self {
            text,
            algorithm,
            signature,
            spare: *spare,
        })
    }
    /// Read one, and give what is inside the text too.
    pub fn read(raw: &'a [u8]) -> Option<(Self, Der<'a>)> {
        let mut whole = Der::sequence(raw)?;
        let (text, inside) = whole.element(48)?;
        let algorithm = algorithm(&mut whole)?;
        let bits = whole.read(3).filter(|own| is_whole(3, own))?;
        let own = Self::new(text, algorithm, bits)?;
        whole.end()?;
        Some((own, Der(inside)))
    }
    /// Whether this SubjectPublicKeyInfo has the key that signed it. None for a key or an
    /// algorithm that is unknown here.
    pub fn made_by(&self, info: &[u8]) -> Option<bool> {
        let algorithm = super::examine::algorithm(self.algorithm)?;
        let key = key(info)?;
        Some(self.spare == 0 && key.made(algorithm, self.text, self.signature))
    }
    /// The same with the identifier of whoever signed, which only a key for SM2 has.
    pub fn made_by_named(&self, info: &[u8], id: &[u8]) -> Option<bool> {
        let algorithm = super::examine::algorithm(self.algorithm)?;
        let key = key(info)?;
        let Key::Sm2(point) = key else {
            return Some(false);
        };
        let digest = sm2::sm3(&[&sm2::front(id, point)?, self.text]);
        Some(self.spare == 0 && key.made_digest(algorithm, &digest, self.signature, Salt::ANY))
    }
}
/// Whether this is a SubjectPublicKeyInfo, with a key of any kind.
pub fn is_key_info(raw: &[u8]) -> bool {
    let mut own = Der(raw);
    key_info(&mut own).is_some() && own.end().is_some()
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
fn version(own: &mut Der) -> Option<u8> {
    match own.read(2)? {
        [version] => Some(*version),
        _ => None,
    }
}
impl<'a> View<'a> {
    pub fn read(raw: &'a [u8]) -> Option<Self> {
        let (signed, mut own) = Signed::read(raw)?;
        let version = match own.peek()? {
            0xa0 => {
                let mut inside = Der(own.read(0xa0)?);
                let version = version(&mut inside)?;
                inside.end()?;
                version
            }
            _ => 0,
        };
        let serial = integer(&mut own)?;
        let algorithm = algorithm(&mut own)?;
        let issuer = name(&mut own)?;
        let mut span = own.seq()?;
        let (start, end) = (time(&mut span)?, time(&mut span)?);
        span.end()?;
        let mut view = Self {
            raw,
            signed,
            version,
            serial,
            algorithm,
            issuer,
            start,
            end,
            subject: name(&mut own)?,
            info: key_info(&mut own)?,
            extensions: Vec::new(),
        };
        // Two numbers that no one uses can be before the extensions.
        for tag in [0x81, 0x82] {
            if own.peek() == Some(tag) {
                is_whole(3, own.read(tag)?).then_some(())?;
            }
        }
        if own.peek().is_some() {
            view.extensions = extensions(Der::sequence(own.read(0xa3)?)?)?;
        }
        own.end()?;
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
        let version = version(&mut own)?;
        let (subject, info) = (name(&mut own)?, key_info(&mut own)?);
        let mut attributes = Vec::new();
        if own.peek().is_some() {
            let mut list = Der(own.read(0xa0)?);
            while list.peek().is_some() {
                let mut one = list.seq()?;
                let (oid, set) = (oid(&mut one)?, one.read(49)?);
                let mut values = Der(set);
                while let Some(tag) = values.peek() {
                    is_whole(tag, values.read(tag)?).then_some(())?;
                }
                attributes.push((oid, set));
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
            2 => version(&mut own)?,
            _ => 0,
        };
        algorithm(&mut own)?;
        let (issuer, from) = (name(&mut own)?, time(&mut own)?);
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
            list.until = Some(time(&mut own)?);
        }
        if own.peek() == Some(48) {
            let mut entries = own.seq()?;
            while entries.peek().is_some() {
                let mut one = entries.seq()?;
                let serial = integer(&mut one)?;
                let date = time(&mut one)?;
                let more = match one.peek() {
                    Some(_) => extensions(one.seq()?)?,
                    None => Vec::new(),
                };
                one.end()?;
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
