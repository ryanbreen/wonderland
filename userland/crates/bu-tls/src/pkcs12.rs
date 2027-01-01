//! A private key and its certificates in one file (PKCS #12, RFC 7292).
use super::cert::{form::oid, Der};
use super::locked::{self, Cipher, Hash, Opened, Opener, Shut};
use bu_cipher::der::{self, sequence};
use std::borrow::Cow;

/// The most that a file can have, which is far over what a chain needs.
const LIMIT: usize = 1 << 20;
/// Bags in bags, and values in values.
const DEPTH: usize = 16;

const DATA: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x07\x01";
const ENCRYPTED: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x07\x06";
/// The kinds of bags (section 4.2), but for the last byte.
const BAGS: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x0c\x0a\x01";
const X509: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x16\x01";
/// The attributes that name a bag and tell which ones go together.
pub const NAME: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x14";
pub const ID: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x15";

/// What a bag has in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    /// A private key as PrivateKeyInfo.
    Key,
    /// One with a password of its own.
    SealedKey,
    Certificate,
    /// Something that is of no use here, and so left out.
    Other,
}
/// One thing in a package.
pub struct Bag {
    pub content: Content,
    pub raw: Vec<u8>,
    /// The AlgorithmIdentifier of what its password was for.
    pub how: Vec<u8>,
    /// The identifier of each attribute, and its values in DER.
    pub attributes: Vec<(Vec<u8>, Vec<u8>)>,
}
impl Drop for Bag {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.raw);
    }
}
/// Bags that were encrypted together, or not at all.
pub struct Safe {
    /// The AlgorithmIdentifier, if they were.
    pub how: Option<Vec<u8>>,
    pub bags: Vec<Bag>,
}
/// The code that protects a package: its AlgorithmIdentifier, and its size, that of the salt, and
/// the rounds of hashing.
pub struct Mac {
    pub how: Vec<u8>,
    pub size: usize,
    pub salt: usize,
    pub rounds: u32,
}
/// What a package has, in its order.
#[derive(Default)]
pub struct Package {
    pub mac: Option<Mac>,
    pub safes: Vec<Safe>,
}

/// One value of BER, and what follows it. Some programs write packages with
/// lengths that only an end mark tells, and with strings in pieces.
fn value<'a>(out: &mut Vec<u8>, input: &'a [u8], depth: usize) -> Option<&'a [u8]> {
    let (&tag, rest) = input.split_first()?;
    let (&len, mut rest) = rest.split_first()?;
    if tag & 31 == 31 || depth == 0 {
        return None;
    }
    let mut body = None;
    if len != 128 {
        let mut size = usize::from(len);
        if len > 128 {
            let (count, after) = rest.split_at_checked(size - 128)?;
            size = count.iter().try_fold(0usize, |size, &b| {
                Some(size.checked_mul(256)? + usize::from(b))
            })?;
            rest = after;
        }
        let (own, after) = rest.split_at_checked(size)?;
        (body, rest) = (Some(own), after);
    } else if tag & 32 == 0 {
        return None;
    }
    let string = tag & 0xdf == 4;
    let mut contents = Vec::new();
    if tag & 32 == 0 {
        contents.extend(body?);
    } else {
        let mut inside = body.unwrap_or(rest);
        loop {
            match (body, inside) {
                (Some(_), []) => break,
                (None, [0, 0, after @ ..]) => {
                    rest = after;
                    break;
                }
                _ => {}
            }
            let start = contents.len();
            inside = value(&mut contents, inside, depth - 1)?;
            if string {
                // The pieces of a string make one.
                let mut piece = Der(&contents[start..]);
                let piece = piece.read(4)?.to_vec();
                contents.truncate(start);
                contents.extend(piece);
            }
        }
    }
    out.push(if string { 4 } else { tag });
    let size = contents.len().to_be_bytes();
    let zeros = size.iter().take_while(|b| **b == 0).count();
    if contents.len() > 127 {
        out.push(128 + (size.len() - zeros) as u8);
        out.extend(&size[zeros..]);
    } else {
        out.push(contents.len() as u8);
    }
    out.extend(contents);
    Some(rest)
}
/// The bytes of a string whose tag is that of a field and no longer tells that
/// it is a string, so that `value` leaves its pieces apart.
fn implicit<'a>(own: &mut Der<'a>) -> Option<Cow<'a, [u8]>> {
    if own.peek() != Some(0xa0) {
        return own.read(0x80).map(Cow::Borrowed);
    }
    let mut pieces = Der(own.read(0xa0)?);
    let mut whole = Vec::new();
    while !pieces.0.is_empty() {
        whole.extend(pieces.read(4)?);
    }
    Some(Cow::Owned(whole))
}
/// The same value in DER, if it is not in it already.
fn plain(raw: &[u8]) -> Option<Cow<'_, [u8]>> {
    if raw.len() > LIMIT {
        return None;
    }
    let mut out = Vec::new();
    let rest = value(&mut out, raw, DEPTH)?;
    if !rest.is_empty() {
        return None;
    }
    Some(if out == raw {
        Cow::Borrowed(raw)
    } else {
        Cow::Owned(out)
    })
}

/// The type of a ContentInfo, and what is inside it.
fn content<'a>(info: &mut Der<'a>) -> Option<(&'a [u8], Der<'a>)> {
    let mut info = info.seq()?;
    Some((info.oid()?, Der(info.read(0xa0)?)))
}

/// What a package protects, and what comes behind it.
fn shape(raw: &[u8]) -> Option<(&[u8], Der<'_>)> {
    let mut seq = Der::sequence(raw)?;
    seq.number().filter(|version| *version == 3)?;
    let (kind, mut inside) = content(&mut seq)?;
    let safe = inside.read(4).filter(|_| kind == DATA)?;
    Some((safe, seq))
}
/// Whether a file is a package, for which no password is needed.
pub fn is(raw: &[u8]) -> bool {
    plain(raw).is_some_and(|raw| shape(&raw).is_some())
}

/// Read a package. A file that is none gives `Shut::Broken`.
pub fn read(raw: &[u8], password: &[u8]) -> Opened<Package> {
    read_with(raw, password, true)
}
/// The same, and without `checks` also a package whose code does not fit.
pub fn read_with(raw: &[u8], password: &[u8], checks: bool) -> Opened<Package> {
    let raw = plain(raw).ok_or(Shut::Broken)?;
    let (safe, mut rest) = shape(&raw).ok_or(Shut::Broken)?;
    let mut opener = Opener::new(password);
    let mut found = Package::default();
    if rest.peek().is_some() {
        let mac = rest.seq().filter(|_| rest.peek().is_none());
        let mac = mac.ok_or(Shut::Broken)?;
        let shape = || {
            let mut own = mac;
            let mut info = own.seq()?;
            Some(Mac {
                how: sequence(&[info.seq()?.0]),
                size: info.read(4)?.len(),
                salt: own.read(4)?.len(),
                rounds: own.peek().map_or(Some(1), |_| own.number())?,
            })
        };
        found.mac = Some(shape().ok_or(Shut::Broken)?);
        // Without a check it still tells of which kind an empty password is.
        if checks && !opener.sealed(mac, safe)? {
            return Err(Shut::Seal);
        }
        if !checks && password.is_empty() && opener.sealed(mac, safe) != Ok(true) {
            opener = Opener::new(password);
        }
    }
    let safe = plain(safe).ok_or(Shut::Broken)?;
    let mut list = Der::sequence(&safe).ok_or(Shut::Broken)?;
    while !list.0.is_empty() {
        let (kind, mut inside) = content(&mut list).ok_or(Shut::Broken)?;
        let mut sealed = None;
        let mut text = match kind {
            DATA => inside.read(4).ok_or(Shut::Broken)?.to_vec(),
            ENCRYPTED => {
                let mut parts = || {
                    let mut data = inside.seq()?;
                    data.number()?;
                    let mut own = data.seq()?;
                    own.oid().filter(|kind| *kind == DATA)?;
                    Some((own.seq()?, implicit(&mut own)?))
                };
                let (how, data) = parts().ok_or(Shut::Broken)?;
                sealed = Some(sequence(&[how.0]));
                opener.open(how, &data)?
            }
            _ => continue,
        };
        let mut bags = Vec::new();
        let own = plain(&text).ok_or(Shut::Broken)?;
        open(&own, &mut opener, DEPTH, &mut bags)?;
        drop(own);
        bu_sys::wipe(&mut text);
        found.safes.push(Safe { how: sealed, bags });
    }
    Ok(found)
}
/// SafeContents (section 4.2), with the bags of bags among the others.
fn open(raw: &[u8], opener: &mut Opener, depth: usize, bags: &mut Vec<Bag>) -> Opened<()> {
    let mut list = Der::sequence(raw).ok_or(Shut::Broken)?;
    while !list.0.is_empty() {
        let mut bag = list.seq().ok_or(Shut::Broken)?;
        let kind = oid(&mut bag).ok_or(Shut::Broken)?;
        let mut inside = Der(bag.read(0xa0).ok_or(Shut::Broken)?);
        let mut attributes = Vec::new();
        let mut set = Der(bag.read(49).unwrap_or_default());
        while let Some(mut one) = set.seq() {
            let own = oid(&mut one).zip(one.read(49)).ok_or(Shut::Broken)?;
            attributes.push((own.0.to_vec(), own.1.to_vec()));
        }
        if !set.0.is_empty() {
            return Err(Shut::Broken);
        }
        let mut how = Vec::new();
        let (content, raw) = match kind.strip_prefix(BAGS) {
            Some([1]) => (Content::Key, inside.0.to_vec()),
            Some([2]) => {
                let own = Der::sequence(inside.0).and_then(|mut own| own.seq());
                how = sequence(&[own.ok_or(Shut::Broken)?.0]);
                let raw = opener.key(inside.0)?;
                (Content::SealedKey, raw)
            }
            Some([3]) => {
                let mut own = inside.seq().ok_or(Shut::Broken)?;
                // Only X.509, and not SDSI.
                match own.oid() == Some(X509) {
                    true => {
                        let inside = own.read(0xa0).and_then(|raw| Der(raw).read(4));
                        let raw = inside.ok_or(Shut::Broken)?.to_vec();
                        (Content::Certificate, raw)
                    }
                    false => (Content::Other, Vec::new()),
                }
            }
            Some([6]) if depth > 0 => {
                open(inside.0, opener, depth - 1, bags)?;
                continue;
            }
            _ => (Content::Other, Vec::new()),
        };
        bags.push(Bag {
            content,
            raw,
            how,
            attributes,
        });
    }
    Ok(())
}
impl Package {
    /// All bags in their order.
    pub fn bags(&self) -> impl Iterator<Item = &Bag> {
        self.safes.iter().flat_map(|safe| &safe.bags)
    }
    /// The raw bytes of what has such a content.
    pub(super) fn having(&self, content: impl Fn(Content) -> bool) -> Vec<Vec<u8>> {
        let own = self.bags().filter(|bag| content(bag.content));
        own.map(|bag| bag.raw.clone()).collect()
    }
}

/// How a part of a new package is encrypted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    /// With PBES2, as private keys are.
    Usual(Cipher),
    /// In the way that packages alone have, for programs that know nothing newer: Triple DES or
    /// RC2.
    Older(Cipher),
}
impl Scheme {
    fn seal(self, raw: &[u8], how: &How, wide: &[u8]) -> std::io::Result<(Vec<u8>, Vec<u8>)> {
        match self {
            Self::Usual(cipher) => locked::seal_with(raw, how.password, how.rounds, cipher),
            Self::Older(cipher) => locked::seal_as_package(raw, wide, how.rounds, cipher),
        }
    }
}
/// The code that protects a new package.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seal {
    pub hash: Hash,
    pub rounds: u32,
    /// The bytes of the salt, up to 64.
    pub salt: usize,
}
/// How a new package is encrypted. Without a scheme a part of it is open.
pub struct How<'a> {
    pub password: &'a [u8],
    pub certificates: Option<Scheme>,
    pub keys: Option<Scheme>,
    /// The rounds of hashing for the ciphers.
    pub rounds: u32,
    pub mac: Option<Seal>,
}
/// Something for a new package, with the name that a person sees, and the bytes that tell which
/// certificate goes with which key.
pub struct New {
    pub raw: Vec<u8>,
    pub name: Option<String>,
    pub id: Option<Vec<u8>>,
}
impl New {
    /// PKCS12Attribute (RFC 2985 sections 5.5.1 and 5.5.2).
    fn attributes(&self) -> Vec<u8> {
        let one = |oid, own: &[u8]| sequence(&[&der::value(6, oid), &der::value(49, own)]);
        let mut all = Vec::new();
        if let Some(name) = &self.name {
            let units: Vec<u8> = name.encode_utf16().flat_map(u16::to_be_bytes).collect();
            all.push(one(NAME, &der::value(30, &units)));
        }
        if let Some(id) = &self.id {
            all.push(one(ID, &der::value(4, id)));
        }
        // The values of a set go in the order of their bytes (X.690 section 11.6).
        all.sort();
        match all.is_empty() {
            true => all.concat(),
            false => der::value(49, &all.concat()),
        }
    }
    fn bag(&self, kind: u8, inside: &[u8]) -> Vec<u8> {
        let kind = der::value(6, &[BAGS, &[kind]].concat());
        sequence(&[&kind, &der::value(0xa0, inside), &self.attributes()])
    }
}
/// Write a package: the certificates in one part, and the private keys (PrivateKeyInfo) in another.
pub fn write(certificates: &[New], keys: &[New], how: &How) -> std::io::Result<Vec<u8>> {
    let oid = |oid| der::value(6, oid);
    let mut wide = locked::wide(how.password);
    let mut safes = Vec::new();
    if !certificates.is_empty() {
        let bags = certificates.iter().map(|own| {
            let raw = der::value(0xa0, &der::value(4, &own.raw));
            own.bag(3, &sequence(&[&oid(X509), &raw]))
        });
        let bags = der::value(48, &bags.collect::<Vec<_>>().concat());
        safes.push(match how.certificates {
            Some(cipher) => {
                let (scheme, data) = cipher.seal(&bags, how, &wide)?;
                let data = sequence(&[&oid(DATA), &scheme, &der::value(0x80, &data)]);
                let data = der::value(0xa0, &sequence(&[&der::integer(&[0]), &data]));
                sequence(&[&oid(ENCRYPTED), &data])
            }
            None => sequence(&[&oid(DATA), &der::value(0xa0, &der::value(4, &bags))]),
        });
    }
    if !keys.is_empty() {
        let mut bags = Vec::new();
        for own in keys {
            bags.extend(match how.keys {
                Some(cipher) => {
                    let sealed = cipher.seal(&own.raw, how, &wide)?;
                    own.bag(2, &sequence(&[&sealed.0, &der::value(4, &sealed.1)]))
                }
                None => own.bag(1, &own.raw),
            });
        }
        let bags = der::value(4, &der::value(48, &bags));
        safes.push(sequence(&[&oid(DATA), &der::value(0xa0, &bags)]));
    }
    let safes = der::value(48, &safes.concat());
    let mac = match how.mac {
        Some(own) => {
            locked::seal_package(&safes, &wide, own.hash, own.rounds, own.salt)?
        },
        None => Vec::new(),
    };
    bu_sys::wipe(&mut wide);
    let safes = sequence(&[&oid(DATA), &der::value(0xa0, &der::value(4, &safes))]);
    Ok(sequence(&[&der::integer(&[3]), &safes, &mac]))
}

/// What is written is read again, with its names, and only with its password.
#[test]
fn both_ways() {
    let key = bu_cipher::fresh::curve(crate::ec::Name::P256).unwrap();
    let new = |raw: &[u8], name: Option<&str>| New {
        raw: raw.to_vec(),
        name: name.map(Into::into),
        id: name.map(|_| vec![1, 2]),
    };
    let certificates = [new(b"\x30\x00", Some("a \u{e9}")), new(b"\x30\x01\x05", None)];
    let ciphers = [
        None,
        Some(Scheme::Usual(Cipher::Aes(32))),
        Some(Scheme::Usual(Cipher::Des3)),
        Some(Scheme::Older(Cipher::Des3)),
        Some(Scheme::Older(Cipher::Rc2(5))),
    ];
    for cipher in ciphers {
        let how = How {
            password: b"sesame",
            certificates: cipher,
            keys: cipher,
            rounds: 9,
            mac: Some(Seal {
                hash: Hash::Sha2(256),
                rounds: 9,
                salt: 8,
            }),
        };
        let raw = write(&certificates, &[new(&key, None)], &how).unwrap();
        let own = read(&raw, b"sesame").unwrap();
        let shape: Vec<_> = own.safes.iter().map(|safe| safe.bags.len()).collect();
        assert_eq!(shape, [2, 1]);
        let one = &own.safes[0].bags[0];
        assert_eq!((one.content, &one.raw[..]), (Content::Certificate, &b"\x30\x00"[..]));
        let name = (NAME.to_vec(), b"\x1e\x06\0a\0 \0\xe9".to_vec());
        // The shorter one goes first.
        assert_eq!(one.attributes, [(ID.to_vec(), b"\x04\x02\x01\x02".to_vec()), name]);
        assert_eq!(own.safes[1].bags[0].raw, key);
        assert!(is(&raw) && !is(&raw[1..]) && !is(&key));
        assert!(matches!(read(&raw, b"Sesame"), Err(Shut::Seal)));
        // Without a look at its code, only what is encrypted needs the password.
        assert!(read_with(&raw, b"sesame", false).is_ok());
        let other = read_with(&raw, b"Sesame", false);
        assert_eq!(other.is_ok(), cipher.is_none());
    }
}
/// A small file with many keys, each of which takes much hashing on its own.
#[test]
fn many_keys_have_one_bound() {
    let salted = |salt: u8| {
        let rounds = der::integer(&9_999_999u32.to_be_bytes());
        let costs = sequence(&[&der::value(4, &[salt; 8]), &rounds]);
        let kind = der::value(6, b"\x2a\x86\x48\x86\xf7\x0d\x01\x0c\x01\x06");
        let own = sequence(&[&sequence(&[&kind, &costs]), &der::value(4, &[0; 8])]);
        let bag = der::value(6, &[BAGS, &[2]].concat());
        sequence(&[&bag, &der::value(0xa0, &own)])
    };
    let raw = der::value(48, &(0..200).map(salted).collect::<Vec<_>>().concat());
    let mut opener = Opener::new(b"sesame");
    // The first one costs its key and its vector, and then nothing of this kind fits any more.
    let mut count = 0;
    let mut list = Der::sequence(&raw).unwrap();
    while let Some((own, _)) = list.element(48) {
        let one = der::value(48, own);
        match open(&one, &mut opener, DEPTH, &mut Vec::new()) {
            Err(Shut::Unsupported) => break,
            _ => count += 1,
        }
    }
    assert_eq!(count, 2);
}

#[test]
fn ber_becomes_der() {
    let pieces =
        b"\x30\x80\xa0\x80\x24\x80\x04\x02ab\x04\x01c\x00\x00\x00\x00\x02\x81\x01\x05\x00\x00";
    assert_eq!(
        plain(pieces).unwrap()[..],
        b"\x30\x0a\xa0\x05\x04\x03abc\x02\x01\x05"[..]
    );
    // The tag of a field hides that the pieces make a string.
    let field = plain(b"\xa0\x80\x04\x02ab\x24\x80\x04\x01c\x00\x00\x00\x00").unwrap();
    assert_eq!(implicit(&mut Der(&field)).as_deref(), Some(&b"abc"[..]));
    assert_eq!(implicit(&mut Der(b"\x80\x01a")).as_deref(), Some(&b"a"[..]));
    let long = [&b"\x04\x81\x80"[..], &[7; 128]].concat();
    assert!(matches!(plain(&long), Some(Cow::Borrowed(_))));
    for bad in [
        &b"\x30\x80\x02\x01\x05"[..],
        b"\x04\x80\x00\x00",
        b"\x30\x03\x02\x05\x01",
        b"\x04\x89\xff\xff\xff\xff\xff\xff\xff\xff\xff",
        b"\x24\x03\x02\x01\x05",
        b"\x02\x01\x05\x00",
    ] {
        assert!(plain(bad).is_none(), "{bad:x?}");
    }
    let deep = [[0x30, 0x80].repeat(40), vec![0; 80]].concat();
    assert!(plain(&deep).is_none());
}
