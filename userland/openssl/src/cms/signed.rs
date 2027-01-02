//! What is signed (RFC 5652 section 5, and RFC 2315 section 9 for the older command), with the
//! attributes of S/MIME (RFC 8551 section 2.5) and of enhanced security (RFC 2634 and RFC 5035).
use super::super::{
    digests::{self, Kind},
    fail, fault, keys,
    make::{self, How},
    Result,
};
use bu_cipher::{
    der::{self, sequence, value, Der},
    private::Private,
    signature::{Algorithm, Salt},
};
use bu_tls::x509::{self, form, View};

pub const DATA: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x07\x01";
pub const SIGNED: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x07\x02";
/// The kinds of content of RFC 2634, and of a text whose lines all end the same way (RFC 5485).
pub const RECEIPT: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x10\x01\x01";
pub const ASCII: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x10\x01\x1b";

const CONTENT_TYPE: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x03";
const DIGEST: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x04";
const TIME: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x05";
const CAPABILITIES: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x0f";
pub const RECEIPT_REQUEST: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x10\x02\x01";
const DIGEST_OF_SIGNED: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x10\x02\x05";
const CERTIFICATE: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x10\x02\x0c";
const CERTIFICATE_2: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x10\x02\x2f";
const RSA: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x01";

/// What a message says that it is, and what is inside of that.
pub fn kind(raw: &[u8]) -> Option<(&[u8], Option<&[u8]>)> {
    let mut own = Der::sequence(raw)?;
    let kind = form::oid(&mut own)?;
    let inside = match own.peek() {
        Some(0xa0) => Some(own.read(0xa0)?),
        _ => None,
    };
    own.end()?;
    Some((kind, inside))
}

/// Which certificate is meant: that of an issuer with a number, or that whose key has this
/// identifier.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Who<'a> {
    Issued(&'a [u8], &'a [u8]),
    Key(&'a [u8]),
}
impl<'a> Who<'a> {
    pub fn read(own: &mut Der<'a>) -> Option<Self> {
        if own.peek()? == 0x80 {
            return own.read(0x80).map(Self::Key);
        }
        let mut own = own.seq()?;
        let who = Self::Issued(form::name(&mut own)?, form::integer(&mut own)?);
        own.end()?;
        Some(who)
    }
    pub fn is(&self, raw: &[u8]) -> bool {
        let Some(own) = View::read(raw) else {
            return false;
        };
        match self {
            Self::Issued(issuer, serial) => own.issuer == *issuer && own.serial == *serial,
            Self::Key(id) => own.key_id() == Some(id),
        }
    }
}
/// The same for a certificate, as a message has it. None if it has no identifier for its key.
pub fn who(own: &View, keyid: bool, tag: u8) -> Option<Vec<u8>> {
    match keyid {
        true => own.key_id().map(|id| value(tag, id)),
        false => Some(sequence(&[own.issuer, &value(2, own.serial)])),
    }
}
/// The value of an attribute that is there once, from what is inside of their set.
pub fn attribute<'a>(set: &'a [u8], oid: &[u8]) -> Option<&'a [u8]> {
    let mut set = Der(set);
    while set.peek().is_some() {
        let mut own = set.seq()?;
        if own.oid()? != oid {
            continue;
        }
        let mut values = Der(own.read(49)?);
        let tag = values.peek()?;
        let one = values.element(tag)?.0;
        values.end()?;
        return Some(one);
    }
    None
}
/// An attribute with this value.
fn told(oid: &[u8], own: &[u8]) -> Vec<u8> {
    sequence(&[&value(6, oid), &value(49, own)])
}
/// The digest of an AlgorithmIdentifier.
pub fn digest(mut own: Der) -> Option<Kind> {
    digests::named(&x509::short(own.oid()?))
}

/// One who signed.
pub struct Signer<'a> {
    pub raw: &'a [u8],
    pub who: Who<'a>,
    pub digest: Der<'a>,
    /// What is inside of the set of what is signed besides the content.
    pub signed: Option<&'a [u8]>,
    pub algorithm: Der<'a>,
    pub signature: &'a [u8],
}
impl<'a> Signer<'a> {
    pub fn read(raw: &'a [u8]) -> Option<Self> {
        let mut own = Der::sequence(raw)?;
        own.number()?;
        let signer = Self {
            raw,
            who: Who::read(&mut own)?,
            digest: form::algorithm(&mut own)?,
            signed: match own.peek()? {
                0xa0 => Some(own.read(0xa0).filter(|own| form::are_attributes(own))?),
                _ => None,
            },
            algorithm: form::algorithm(&mut own)?,
            signature: own.read(4)?,
        };
        if own.peek().is_some() {
            own.read(0xa1).filter(|own| form::are_attributes(own))?;
        }
        own.end()?;
        Some(signer)
    }
    /// Whether the key of this certificate signed the attributes, or the content when there are
    /// none. The attributes tell nothing about this content before `is_of` compared them with it.
    pub fn is_made_by(&self, raw: &[u8], digest_of_content: &[u8]) -> bool {
        let read = || {
            let own = View::read(raw)?;
            let key = x509::key(own.info)?;
            let digest = digest(self.digest)?;
            let algorithm = match { self.algorithm }.oid()? {
                RSA => Algorithm::Pkcs1(digest.hash().map(|_| digest.bits)?),
                bu_cipher::private::EC => Algorithm::Ec(digest.bits),
                own if own == bu_cipher::field::Kind::Dsa.oid() => Algorithm::Dsa(digest.bits),
                _ => x509::algorithm(self.algorithm)?,
            };
            if let (Algorithm::Sm2, None) = (algorithm, self.signed) {
                // Without attributes it signs the digest of the content as it is.
                return Some(key.made_digest(
                    algorithm,
                    digest_of_content,
                    self.signature,
                    Salt::ANY,
                ));
            }
            let Some(bits) = algorithm.bits() else {
                let set = value(49, self.signed?);
                return Some(key.made(algorithm, &set, self.signature));
            };
            if bits != digest.bits {
                return None;
            }
            let own;
            let hashed = match self.signed {
                Some(set) => {
                    own = digest.of(&[&value(49, set)]);
                    &own
                }
                None => digest_of_content,
            };
            let salt = match algorithm {
                Algorithm::Pss(own) => Salt::Of(own.salt),
                _ => Salt::ANY,
            };
            Some(key.made_digest(algorithm, hashed, self.signature, salt))
        };
        read().unwrap_or(false)
    }
    /// The digest of the content, as the attributes have it.
    pub fn hashed(&self) -> Option<&'a [u8]> {
        Der(attribute(self.signed?, DIGEST)?).read(4)
    }
    /// Whether the attributes, if there are any, are those of a content of this kind with this
    /// digest.
    pub fn is_of(&self, kind: &[u8], digest: &[u8]) -> bool {
        let Some(set) = self.signed else {
            // Without attributes nothing says what else the content could be.
            return true;
        };
        let read = || {
            let own = Der(attribute(set, CONTENT_TYPE)?).oid()?;
            let told = Der(attribute(set, DIGEST)?).read(4)?;
            Some(own == kind && told == digest)
        };
        read().unwrap_or(false)
    }
    /// Whether an attribute names the certificate of the signer (RFC 5035 section 4). None without
    /// such an attribute.
    pub fn names(&self, raw: &[u8]) -> Option<bool> {
        let set = self.signed?;
        let (own, first) = match attribute(set, CERTIFICATE_2) {
            Some(own) => (own, true),
            None => (attribute(set, CERTIFICATE)?, false),
        };
        let read = || {
            let mut one = Der::sequence(own)?.seq()?.seq()?;
            let kind = match one.peek()? {
                48 if first => digest(one.seq()?)?,
                _ if first => digests::SHA256,
                _ => digests::SHA1,
            };
            let same = one.read(4)? == kind.of(&[raw]);
            let mut named = true;
            if one.peek().is_some() {
                let mut issuer = one.seq()?;
                let mut names = issuer.seq()?;
                let (view, serial) = (View::read(raw)?, issuer.read(2)?);
                named = names.read(0xa4)? == view.issuer && serial == view.serial;
            }
            Some(same && named)
        };
        Some(read().unwrap_or(false))
    }
}

/// SignedData.
pub struct Signed<'a> {
    pub digests: Vec<&'a [u8]>,
    pub kind: &'a [u8],
    pub content: Option<&'a [u8]>,
    pub certificates: Vec<&'a [u8]>,
    pub lists: Vec<&'a [u8]>,
    pub signers: Vec<Signer<'a>>,
}
/// Each element of a set.
pub fn each(raw: &[u8]) -> Option<Vec<&[u8]>> {
    let mut own = Der(raw);
    let mut out = Vec::new();
    while let Some(tag) = own.peek() {
        out.push(own.element(tag)?.0);
    }
    Some(out)
}
impl<'a> Signed<'a> {
    /// Read one from what `kind` gives.
    pub fn read(raw: &'a [u8]) -> Option<Self> {
        let mut own = Der::sequence(raw)?;
        own.number()?;
        let digests = each(own.read(49)?)?;
        for raw in &digests {
            let mut one = Der(raw);
            form::algorithm(&mut one)?;
            one.end()?;
        }
        let (kind, content) = content(own.seq()?)?;
        let mut set = |tag| match own.peek() {
            Some(next) if next == tag => each(own.read(tag)?),
            _ => Some(Vec::new()),
        };
        let mut certificates = set(0xa0)?;
        let mut lists = set(0xa1)?;
        // Other kinds of them have tags of their own.
        for all in [&mut certificates, &mut lists] {
            let known = all.iter().all(|own| matches!(own[0], 48 | 0xa0..=0xa3));
            known.then_some(())?;
            all.retain(|own| own[0] == 48);
        }
        let whole = certificates.iter().all(|own| View::read(own).is_some())
            && lists.iter().all(|own| x509::Listing::read(own).is_some());
        whole.then_some(())?;
        let signers = each(own.read(49)?)?;
        let signers = signers.into_iter().map(Signer::read);
        let signers = signers.collect::<Option<_>>()?;
        own.end()?;
        Some(Self {
            digests,
            kind,
            content,
            certificates,
            lists,
            signers,
        })
    }
    /// Whether the message says ahead of its content that this digest is needed. Whoever reads it
    /// in one go makes those digests and no others.
    pub fn announces(&self, one: &Signer) -> bool {
        let oid = |mut own: Der<'a>| own.oid();
        let wanted = { one.digest }.oid();
        self.digests
            .iter()
            .any(|raw| Der::sequence(raw).and_then(oid) == wanted)
    }
}
/// EncapsulatedContentInfo. What is there and is no string of bytes is what PKCS #7 lets stand
/// there, and it counts without its tag and length.
pub fn content<'a>(mut own: Der<'a>) -> Option<(&'a [u8], Option<&'a [u8]>)> {
    let kind = form::oid(&mut own)?;
    let content = match own.peek() {
        None => None,
        Some(_) => {
            let mut inside = Der(own.read(0xa0)?);
            let tag = inside.peek().filter(|tag| kind != DATA || *tag == 4)?;
            let raw = inside.read(tag)?;
            inside.end()?;
            Some(raw)
        }
    };
    own.end()?;
    Some((kind, content))
}

/// One who will sign.
pub struct Hand {
    pub certificate: Vec<u8>,
    pub key: Private,
    pub digest: Kind,
    /// The padding of an RSA key. Its digest does not count.
    pub how: How,
}
/// What a signature says besides what it signs.
#[derive(Clone, Default)]
pub struct Manner {
    /// As PKCS #7 has it, with a parameter behind each digest.
    pub older: bool,
    pub bare: bool,
    pub without_time: bool,
    pub without_capabilities: bool,
    /// Name the key of the signer, and not the issuer of the certificate.
    pub keyid: bool,
    /// Name the certificate among what is signed.
    pub cades: bool,
    pub request: Option<Vec<u8>>,
}
/// The same for a list of digests or a signer: with an empty parameter where the digest is one of
/// those that always had it.
pub fn told_digest(own: Kind, older: bool) -> Result<Vec<u8>> {
    let first = ["md5", "ripemd160", "sm3", "blake2b512", "blake2s256"];
    identifier(own, older || first.contains(&own.name))
}
/// The AlgorithmIdentifier of a digest.
pub fn identifier(own: Kind, older: bool) -> Result<Vec<u8>> {
    let oid = x509::named(own.name).ok_or_else(|| fault("This digest has no identifier"))?;
    let null: &[u8] = if older { &[5, 0] } else { &[] };
    Ok(sequence(&[&value(6, &oid), null]))
}
/// The ciphers that a signer can read, the best one first (RFC 8551 section 2.5.2). The numbers are
/// the bits of a key.
fn capabilities() -> Vec<u8> {
    let own = |oid: &[u8], more: &[u8]| sequence(&[&value(6, oid), more]);
    let aes = |last| own(&[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 1, last], &[]);
    let rsa = |last, more: &[u8]| own(&[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 3, last], more);
    sequence(&[
        &aes(42),
        &aes(22),
        &aes(2),
        &rsa(7, &[]),
        &rsa(2, &der::integer(&[128])),
        &rsa(2, &der::integer(&[64])),
        &own(&[0x2b, 0x0e, 3, 2, 7], &[]),
        &rsa(2, &der::integer(&[40])),
    ])
}
/// The attribute that names the certificate of the signer.
fn own_certificate(view: &View, digest: Kind) -> Result<Vec<u8>> {
    names(&[(view, true)], digest)
}
/// The same as a time stamp has it: without the issuer of the first one, and with others behind it.
pub fn named(view: &View, others: &[View], digest: Kind) -> Result<Vec<u8>> {
    let others = others.iter().map(|own| (own, true));
    let all: Vec<_> = [(view, false)].into_iter().chain(others).collect();
    names(&all, digest)
}
/// The attribute for these certificates, each with its issuer or without.
fn names(all: &[(&View, bool)], digest: Kind) -> Result<Vec<u8>> {
    let (oid, first) = match digest.name {
        "sha1" => (CERTIFICATE, Vec::new()),
        // This is the one that it has when it names none.
        "sha256" => (CERTIFICATE_2, Vec::new()),
        _ => (CERTIFICATE_2, identifier(digest, false)?),
    };
    let one = |(view, whole): &(&View, bool)| {
        let hash = value(4, &digest.of(&[view.raw]));
        let issuer = sequence(&[&value(0xa4, view.issuer)]);
        let issuer = sequence(&[&issuer, &value(2, view.serial)]);
        let issuer: &[u8] = if *whole { &issuer } else { &[] };
        sequence(&[&first, &hash, issuer])
    };
    let all: Vec<_> = all.iter().map(one).collect();
    Ok(told(oid, &sequence(&[&sequence(&[&all.concat()])])))
}
impl Hand {
    /// SignerInfo for a content of this kind with this digest, which is that of the hand.
    pub fn sign(&self, kind: &[u8], content: &[u8], own: &Manner) -> Result<Vec<u8>> {
        self.sign_with(kind, content, own, Vec::new())
    }
    /// The same with more attributes.
    pub fn sign_with(
        &self,
        kind: &[u8],
        content: &[u8],
        own: &Manner,
        more: Vec<Vec<u8>>,
    ) -> Result<Vec<u8>> {
        let view = View::read(&self.certificate).ok_or_else(|| fault(""))?;
        let how = How {
            digest: Some(self.digest),
            ..self.how.clone()
        };
        let algorithm = keys::algorithm(&self.key, &how)?;
        let scheme = match algorithm {
            Algorithm::Pkcs1(_) => Some(sequence(&[&value(6, RSA), &[5, 0]])),
            // It signs a text as a whole (RFC 8419 section 2.3), which the set of attributes is.
            Algorithm::Edwards(_) | Algorithm::Quantum(_) if own.bare => {
                return fail("A key of this kind signs no message without attributes")
            }
            own => digests::scheme(own),
        };
        let scheme = scheme.ok_or_else(|| fault("A signature with this digest is not built"))?;
        let mut set = Vec::new();
        if !own.bare {
            set.push(told(CONTENT_TYPE, &value(6, kind)));
            set.push(told(DIGEST, &value(4, content)));
            if !own.without_time {
                set.push(told(TIME, &make::time(make::now())));
            }
            if !own.without_capabilities {
                set.push(told(CAPABILITIES, &capabilities()));
            }
            if own.cades {
                set.push(own_certificate(&view, self.digest)?);
            }
            if let Some(request) = &own.request {
                set.push(told(RECEIPT_REQUEST, request));
            }
            set.extend(more);
        }
        set.sort();
        let set = set.concat();
        let signature = match (algorithm.bits(), own.bare) {
            (None, false) => {
                let id = self.how.id.as_deref();
                keys::sign_as(&self.key, algorithm, id, &value(49, &set))
                    .map(|own| Ok(Some(own)))?
            }
            (_, true) => self.key.sign_digest(algorithm, content),
            (_, false) => {
                let hashed = self.digest.of(&[&value(49, &set)]);
                self.key.sign_digest(algorithm, &hashed)
            }
        };
        let signature = signature
            .map_err(|_| make::no_random())?
            .ok_or_else(|| fault("This key is too small for such a signature"))?;
        let who = who(&view, own.keyid, 0x80)
            .ok_or_else(|| fault("The certificate of a signer has no identifier of its key"))?;
        let version = if own.keyid { 3 } else { 1 };
        let set = match own.bare {
            true => Vec::new(),
            false => value(0xa0, &set),
        };
        Ok(sequence(&[
            &der::integer(&[version]),
            &who,
            &told_digest(self.digest, own.older)?,
            &set,
            &scheme,
            &value(4, &signature),
        ]))
    }
}
/// What stands ahead of the content and behind it in a SignedData.
pub fn around(
    kind: &[u8],
    digests: &[Vec<u8>],
    certificates: &[Vec<u8>],
    lists: &[&[u8]],
    signers: &[Vec<u8>],
    older: bool,
) -> (Vec<u8>, Vec<u8>) {
    let set = |tag, mut own: Vec<Vec<u8>>| {
        // The older command leaves them in their order.
        if !older || tag == 49 {
            own.sort();
        }
        own.dedup();
        match tag != 49 && own.is_empty() {
            true => Vec::new(),
            false => value(tag, &own.concat()),
        }
    };
    let third = kind != DATA || signers.iter().any(|own| is_third(own));
    let version = if third && !older { 3 } else { 1 };
    let lists = lists.iter().map(|own| own.to_vec()).collect();
    (
        [der::integer(&[version]), set(49, digests.to_vec())].concat(),
        [
            set(0xa0, certificates.to_vec()),
            set(0xa1, lists),
            set(49, signers.to_vec()),
        ]
        .concat(),
    )
}
/// Whether a SignerInfo names its signer by the key.
fn is_third(raw: &[u8]) -> bool {
    Der::sequence(raw).and_then(|mut own| own.number()) == Some(3)
}

/// Who should answer that the message came, and to whom (RFC 2634 section 2.7).
pub struct Request<'a> {
    pub id: &'a [u8],
    /// 0 for all, and 1 for those who got it first.
    pub from: std::result::Result<u32, Vec<&'a [u8]>>,
    pub to: Vec<&'a [u8]>,
}
impl<'a> Request<'a> {
    pub fn read(raw: &'a [u8]) -> Option<Self> {
        let mut own = Der::sequence(raw)?;
        let id = own.read(4)?;
        let names = |raw| {
            let mut out = Vec::new();
            for own in each(raw)? {
                out.extend(each(Der::sequence(own)?.0)?);
            }
            Some(out)
        };
        let from = match own.peek()? {
            0x80 => {
                let own = own.read(0x80)?;
                Ok(own.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)))
            }
            _ => Err(names(own.read(0xa1)?)?),
        };
        let to = names(own.seq()?.0)?;
        own.end()?;
        Some(Self { id, from, to })
    }
}
/// A request with a new identifier. An answer from all, or from these addresses.
pub fn request(first: bool, from: &[&str], to: &[&str]) -> Result<Vec<u8>> {
    let id = bu_cipher::random::<32>().map_err(|_| make::no_random())?;
    let names = |tag, own: &[&str]| {
        let own = own.iter();
        let own = own.map(|own| sequence(&[&value(0x81, own.as_bytes())]));
        value(tag, &own.collect::<Vec<_>>().concat())
    };
    let from = match from.is_empty() {
        true => value(0x80, &[u8::from(first)]),
        false => names(0xa1, from),
    };
    Ok(sequence(&[&value(4, &id), &from, &names(48, to)]))
}
/// The answer to a message from one of its signers who asked for it, and its signature (RFC 2634
/// section 2.4). None if the signer did not ask.
pub fn receipt(
    asked: &Signer,
    kind: &[u8],
    hand: &Hand,
    own: &Manner,
) -> Result<Option<[Vec<u8>; 2]>> {
    let set = asked.signed.unwrap_or_default();
    let Some(request) = attribute(set, RECEIPT_REQUEST).and_then(Request::read) else {
        return Ok(None);
    };
    let text = sequence(&[
        &der::integer(&[1]),
        &value(6, kind),
        &value(4, request.id),
        &value(4, asked.signature),
    ]);
    let digest = digest(asked.digest).ok_or_else(|| fault("Unknown digest"))?;
    let signed = digest.of(&[&value(49, set)]);
    let more = vec![told(DIGEST_OF_SIGNED, &value(4, &signed))];
    let signer = hand.sign_with(RECEIPT, &hand.digest.of(&[&text]), own, more)?;
    Ok(Some([text, signer]))
}
/// Whether this answer, which `signer` signed, is one to this message (section 2.6).
pub fn answers(text: &[u8], signer: &Signer, message: &Signed) -> bool {
    let read = || {
        let mut own = Der::sequence(text)?;
        if own.number()? != 1 {
            return None;
        }
        let (kind, id, signature) = (own.oid()?, own.read(4)?, own.read(4)?);
        own.end()?;
        let asked = message.signers.iter();
        let asked = { asked }.find(|own| own.signature == signature)?;
        let set = asked.signed?;
        let request = Request::read(attribute(set, RECEIPT_REQUEST)?)?;
        let told = Der(attribute(signer.signed?, DIGEST_OF_SIGNED)?).read(4)?;
        let hash = digest(asked.digest)?.of(&[&value(49, set)]);
        Some(kind == message.kind && id == request.id && told == hash)
    };
    read().unwrap_or(false)
}
