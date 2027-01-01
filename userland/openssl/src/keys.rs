//! Keys: reading them from files, writing them, and showing them.
use super::{
    args::Format,
    ciphers, digests, fail,
    files::{self, Out},
    make,
    pss::Wish,
    Result,
};
use bu_cipher::{
    der::{self, Der},
    ec, edwards, field, fresh,
    locked::{self, Cipher},
    pem,
    private::{self, Private},
    pss,
    quantum::Set,
    signature::Algorithm,
    sm2, x25519, x448,
};
pub use bu_sys::accounts::session::Secret;
use bu_tls::{
    pkcs12::{self, Content, Package},
    x509,
};
use std::{ffi::OsStr, fmt::Write as _};

/// The rounds of hashing for the password of a new key (openssl-pkcs8(1ssl)).
pub const ROUNDS: u32 = 2048;

/// The labels of public keys, of certificates, and of requests.
const PUBLIC: &[&[u8]] = &[b"PUBLIC KEY", b"RSA PUBLIC KEY"];
const CERTIFICATE: &[&[u8]] = &[b"CERTIFICATE", b"X509 CERTIFICATE"];
const REQUEST: &[&[u8]] = &[b"CERTIFICATE REQUEST", b"NEW CERTIFICATE REQUEST"];

/// The name of a file in a message.
pub fn shown(path: Option<&OsStr>) -> String {
    let path = path.filter(|own| *own != "-");
    path.map_or("<stdin>".into(), |own| own.to_string_lossy().into_owned())
}
/// Whether a part of a file has a block with one of these labels.
pub fn has(raw: &[u8], labels: &[&[u8]]) -> bool {
    pem::texts(raw).iter().any(|own| labels.contains(&own.0))
}
/// Whether one of the blocks with these labels holds, as `reads` tells it.
fn holds(raw: &[u8], labels: &[&[u8]], reads: impl Fn(&[u8]) -> bool) -> bool {
    let mut own = pem::blocks(raw).into_iter();
    own.any(|(label, own)| labels.contains(&label) && own.is_some_and(|own| reads(&own)))
}
/// All of a file.
pub fn load(path: Option<&OsStr>, what: &str) -> Result<Secret> {
    let raw = files::read(path).or_else(|e| unopened(path, what, &e));
    raw.map(Secret)
}
/// A file up to the first block with one of these labels that holds. The others are passed over.
pub fn load_first(
    path: Option<&OsStr>,
    form: Option<Format>,
    labels: &[&[u8]],
    reads: impl Fn(&[u8]) -> bool,
    what: &str,
) -> Result<Secret> {
    let fits = |own: &[u8]| holds(own, labels, &reads);
    let raw = files::first(path, form != Some(Format::Pem), fits);
    raw.or_else(|e| unopened(path, what, &e)).map(Secret)
}
fn unopened<T>(path: Option<&OsStr>, what: &str, e: &std::io::Error) -> Result<T> {
    let (name, why) = (shown(path), bu_diag::file_error(e));
    fail(format!(
        "Could not open file or uri for loading {what} from {name}: {why}"
    ))
}
fn missing<T>(path: Option<&OsStr>, what: &str) -> Result<T> {
    fail(format!("Could not find {what} from {}", shown(path)))
}

/// What is asked when a key or a package has a password.
struct Asked<'a> {
    given: Option<&'a Secret>,
    /// The one that was typed.
    typed: Option<Secret>,
    name: String,
}
impl<'a> Asked<'a> {
    fn new(given: Option<&'a Secret>, path: Option<&OsStr>) -> Self {
        Self {
            given,
            typed: None,
            name: shown(path),
        }
    }
    fn get(&mut self, name: Option<&str>) -> Result<&Secret> {
        if let Some(own) = self.given {
            return Ok(own);
        }
        if self.typed.is_none() {
            let name = name.unwrap_or(&self.name);
            self.typed = Some(files::ask(
                &format!("Enter pass phrase for {name}:"),
                false,
            )?);
        }
        self.typed.as_ref().map_or_else(|| fail(""), Ok)
    }
}
/// Open a package with a password, or with none where it takes that.
fn package(raw: &[u8], asked: &mut Asked) -> Result<Option<Package>> {
    if !pkcs12::is(raw) {
        return Ok(None);
    }
    if asked.given.is_none() {
        if let Ok(own) = pkcs12::read(raw, b"") {
            return Ok(Some(own));
        }
    }
    let password = asked.get(Some("PKCS12 import pass phrase"))?;
    Ok(pkcs12::read(raw, &password.0).ok())
}
/// Whether an AlgorithmIdentifier is one of a kind of key, or of a curve, that is not built.
fn is_foreign(mut kind: Der) -> bool {
    match kind.oid() {
        Some(private::EC) => kind.oid().and_then(ec::Name::of).is_none(),
        Some(private::RSA | private::X25519 | private::X448 | pss::OID) | None => false,
        Some(own) => edwards::Name::of(own).is_none() && field::Kind::of(own).is_none(),
    }
}
/// Whether this is a whole private key of such a kind. It is the one that is meant, so none behind
/// it may be taken for it.
fn is_foreign_private(raw: &[u8]) -> bool {
    let read = || {
        let mut own = Der::sequence(raw)?;
        own.read(2)?;
        if own.peek()? == 48 {
            let kind = own.seq()?;
            return own.read(4).map(|_| is_foreign(kind));
        }
        own.read(4)?;
        let curve = Der(own.read(0xa0)?).oid();
        Some(curve.and_then(ec::Name::of).is_none())
    };
    read() == Some(true)
}
/// The same for a public one.
fn is_foreign_public(raw: &[u8]) -> bool {
    let read = || {
        let mut own = Der::sequence(raw)?;
        let kind = own.seq()?;
        own.read(3).map(|_| is_foreign(kind))
    };
    read() == Some(true)
}
/// The first private key of a file that opens, or none. The outer error is one of reading.
pub fn first_private(
    path: Option<&OsStr>,
    form: Option<Format>,
    password: Option<&Secret>,
) -> std::io::Result<Result<Option<Private>>> {
    let mut asked = Asked::new(password, path);
    let mut own = None;
    let raw = Secret(files::first(path, form != Some(Format::Pem), |raw| {
        if form != Some(Format::Der) {
            own = written(raw, &mut asked);
        }
        own.is_some()
    })?);
    Ok(match own {
        Some(own) => own,
        None if raw.0.first() == Some(&48) => found(&raw.0, form, &mut asked),
        None => Ok(None),
    })
}
/// The first private key of a file, whatever its form is. `what` is the name for it in messages.
pub fn private(
    path: Option<&OsStr>,
    form: Option<Format>,
    password: Option<&Secret>,
    what: &str,
) -> Result<Private> {
    match first_private(path, form, password).or_else(|e| unopened(path, what, &e))?? {
        Some(own) => Ok(own),
        None => missing(path, what),
    }
}
/// The same from the bytes of the file.
pub fn from(
    raw: &[u8],
    path: Option<&OsStr>,
    form: Option<Format>,
    password: Option<&Secret>,
    what: &str,
) -> Result<Private> {
    match found(raw, form, &mut Asked::new(password, path))? {
        Some(own) => Ok(own),
        None => missing(path, what),
    }
}
fn found(raw: &[u8], form: Option<Format>, asked: &mut Asked) -> Result<Option<Private>> {
    let unlock =
        |raw: &[u8], password: &Secret| locked::Opener::new(&password.0).key(raw).ok().map(Secret);
    if raw.first() == Some(&48) {
        if form == Some(Format::Pem) {
            return Ok(None);
        }
        if let Some(own) = Private::der(raw) {
            return Ok(Some(own));
        }
        // EncryptedPrivateKeyInfo begins with what tells how, and a package with a number.
        if Der::sequence(raw).and_then(Der::peek) == Some(48) {
            let own = unlock(raw, asked.get(None)?);
            return Ok(own.and_then(|own| Private::der(&own.0)));
        }
        let own = package(raw, asked)?;
        let keys = |own: &Content| matches!(own, Content::Key | Content::SealedKey);
        let bags = own.iter().flat_map(|own| own.bags());
        let first = bags.filter(|own| keys(&own.content)).take(1).next();
        return Ok(first.and_then(|own| Private::der(&own.raw)));
    }
    if form == Some(Format::Der) {
        return Ok(None);
    }
    written(raw, asked).unwrap_or(Ok(None))
}
/// The first private key in PEM that opens. One that is damaged, or has another password, is passed
/// over. None inside stands for one of a kind, or under a cipher, that is not built. That is the one
/// that is meant, so it ends the search.
fn written(raw: &[u8], asked: &mut Asked) -> Option<Result<Option<Private>>> {
    let mut blocks = pem::texts(raw).into_iter();
    blocks.find_map(|(label, body)| written_block(label, body, asked).transpose())
}
/// Those of a key without a password, or with one in the older form.
const LABELS: [&[u8]; 5] = [
    b"PRIVATE KEY",
    b"RSA PRIVATE KEY",
    b"EC PRIVATE KEY",
    b"DSA PRIVATE KEY",
    b"SM2 PRIVATE KEY",
];
/// What one block of those holds.
fn written_block(label: &[u8], body: &[u8], asked: &mut Asked) -> Result<Option<Option<Private>>> {
    let own = match (label, pem::inside(body)) {
        (b"ENCRYPTED PRIVATE KEY", Some(raw)) => {
            let sealed = || {
                let mut own = Der::sequence(&raw)?;
                own.seq()?.oid()?;
                own.read(4)
            };
            if sealed().is_none() {
                return Ok(None);
            }
            let password = asked.get(None)?;
            locked::Opener::new(&password.0).key(&raw)
        }
        (label, Some(own)) if LABELS.contains(&label) => Ok(own),
        (label, None)
            if LABELS.contains(&label) && body.windows(9).any(|own| own == b"DEK-Info:") =>
        {
            locked::older(body, &asked.get(None)?.0)
        }
        _ => return Ok(None),
    };
    let own = match own {
        Ok(own) => Secret(own),
        Err(locked::Shut::Unsupported) => return Ok(Some(None)),
        Err(_) => return Ok(None),
    };
    Ok(match Private::der(&own.0) {
        None if is_foreign_private(&own.0) => Some(None),
        own => own.map(Some),
    })
}
/// One thing of a file.
pub enum Thing {
    Certificate(Vec<u8>),
    List(Vec<u8>),
    Private(Private),
    Public(Vec<u8>),
    Parameters(super::params::Parameters),
}
/// All of a file that reads, in its order, and how many of its keys and packages do not open.
pub fn things(raw: &[u8], path: &OsStr, password: Option<&Secret>) -> Result<(Vec<Thing>, usize)> {
    let mut asked = Asked::new(password, Some(path));
    let (mut all, mut shut) = (Vec::new(), 0);
    let plain = |own: &[u8]| {
        if x509::View::read(own).is_some() {
            return Some(Thing::Certificate(own.to_vec()));
        }
        if x509::Listing::read(own).is_some() {
            return Some(Thing::List(own.to_vec()));
        }
        Public::read(own).map(|_| Thing::Public(own.to_vec()))
    };
    if raw.first() == Some(&48) {
        if let Some(own) = plain(raw) {
            return Ok((vec![own], 0));
        }
        if !pkcs12::is(raw) {
            return Ok(match found(raw, None, &mut asked)? {
                Some(own) => (vec![Thing::Private(own)], 0),
                None => (all, 1),
            });
        }
        let Some(package) = package(raw, &mut asked)? else {
            return Ok((all, 1));
        };
        for own in package.bags() {
            match own.content {
                Content::Key | Content::SealedKey => match Private::der(&own.raw) {
                    Some(own) => all.push(Thing::Private(own)),
                    None => shut += 1,
                },
                _ => all.extend(plain(&own.raw)),
            }
        }
        // The key comes first, whatever the order of the package is.
        all.sort_by_key(|own| !matches!(own, Thing::Private(_)));
        return Ok((all, shut));
    }
    for (label, body) in pem::texts(raw) {
        if label.ends_with(b"PRIVATE KEY") {
            match written_block(label, body, &mut asked)? {
                Some(Some(own)) => all.push(Thing::Private(own)),
                _ => shut += 1,
            }
            continue;
        }
        let Some(own) = pem::inside(body) else {
            continue;
        };
        all.extend(match label {
            b"RSA PUBLIC KEY" if Der::sequence(&own).is_some_and(is_numbers) => {
                plain(&wrapped(&own))
            }
            b"PUBLIC KEY" | b"X509 CRL" => plain(&own),
            b"TRUSTED CERTIFICATE" => super::trust::told(&own).and_then(|own| plain(own.0)),
            label if CERTIFICATE.contains(&label) => plain(&own),
            label => {
                let own = super::params::Parameters::block(label, &own);
                own.map(Thing::Parameters)
            }
        });
    }
    Ok((all, shut))
}
/// A public key as SubjectPublicKeyInfo, from a file with it or with the private one.
pub fn public(
    path: Option<&OsStr>,
    form: Option<Format>,
    password: Option<&Secret>,
    what: &str,
) -> Result<Vec<u8>> {
    let whole = |own: &[u8]| {
        Public::read(own).is_some()
            || is_foreign_public(own)
            || Der::sequence(own).is_some_and(is_numbers)
    };
    let raw = load_first(path, form, PUBLIC, whole, what)?;
    let is_info = |raw: &[u8]| Der::sequence(raw).and_then(Der::peek) == Some(48);
    let mut infos = Vec::new();
    if raw.0.first() == Some(&48) {
        infos.push((raw.0.clone(), !is_info(&raw.0)));
    } else {
        for (label, own) in pem::blocks(&raw.0) {
            match (label, own) {
                (b"PUBLIC KEY", Some(own)) => infos.push((own, false)),
                (b"RSA PUBLIC KEY", Some(own)) => infos.push((own, true)),
                _ => {}
            }
        }
    }
    for (own, bare) in infos {
        let own = match bare {
            true if Der::sequence(&own).is_some_and(|own| is_numbers(own)) => wrapped(&own),
            _ => own,
        };
        if Public::read(&own).is_some() {
            return Ok(own);
        }
        if is_foreign_public(&own) {
            return missing(path, what);
        }
    }
    match found(&raw.0, form, &mut Asked::new(password, path))? {
        Some(own) => Ok(own.public()),
        None => missing(path, what),
    }
}
/// RSAPublicKey (RFC 8017 appendix A.1.1) has two numbers and nothing else.
fn is_numbers(mut own: Der) -> bool {
    own.integer().is_some() && own.integer().is_some() && own.0.is_empty()
}
/// An RSAPublicKey inside of a SubjectPublicKeyInfo.
fn wrapped(raw: &[u8]) -> Vec<u8> {
    let kind = der::sequence(&[&der::value(6, private::RSA), &[5, 0]]);
    der::sequence(&[&kind, &der::value(3, &[&[0], raw].concat())])
}
/// The first certificate of a file, in PEM, DER, or a package.
pub fn certificate(
    path: Option<&OsStr>,
    form: Option<Format>,
    password: Option<&Secret>,
    what: &str,
) -> Result<Vec<u8>> {
    let reads = |own: &[u8]| x509::View::read(own).is_some();
    let raw = load_first(path, form, CERTIFICATE, reads, what)?;
    Ok(certificates_of(&raw.0, path, form, password, what)?.swap_remove(0))
}
/// All of them.
pub fn certificates(
    path: Option<&OsStr>,
    form: Option<Format>,
    password: Option<&Secret>,
    what: &str,
) -> Result<Vec<Vec<u8>>> {
    let raw = load(path, what)?;
    certificates_of(&raw.0, path, form, password, what)
}
/// The same from the bytes of the file.
pub fn certificates_of(
    raw: &[u8],
    path: Option<&OsStr>,
    form: Option<Format>,
    password: Option<&Secret>,
    what: &str,
) -> Result<Vec<Vec<u8>>> {
    let mut own: Vec<Vec<u8>> = blocks(raw, form, CERTIFICATE);
    if raw.first() == Some(&48) && x509::View::read(raw).is_none() {
        own.clear();
        if let Some(found) = package(raw, &mut Asked::new(password, path))? {
            let bags = found
                .bags()
                .filter(|own| own.content == Content::Certificate);
            own.extend(bags.map(|own| own.raw.clone()));
        }
    }
    own.retain(|own| x509::View::read(own).is_some());
    match own.is_empty() {
        true => missing(path, what),
        false => Ok(own),
    }
}
/// The first request of a file, or None when there is none or that one does not hold.
pub fn request(path: Option<&OsStr>, form: Option<Format>) -> std::io::Result<Option<Vec<u8>>> {
    let raw = files::first(path, form != Some(Format::Pem), |own| has(own, REQUEST))?;
    let mut all = blocks(&raw, form, REQUEST).into_iter();
    Ok(all.find(|own| x509::Request::read(own).is_some()))
}
/// The blocks of a file with these labels, or the whole of it when it is DER.
pub fn blocks(raw: &[u8], form: Option<Format>, labels: &[&[u8]]) -> Vec<Vec<u8>> {
    if raw.first() == Some(&48) {
        return match form {
            Some(Format::Pem) => Vec::new(),
            _ => vec![raw.to_vec()],
        };
    }
    if form == Some(Format::Der) {
        return Vec::new();
    }
    let own = pem::blocks(raw).into_iter();
    let own = own.filter(|(label, _)| labels.contains(label));
    own.filter_map(|(_, own)| own).collect()
}

/// Whether this is the number of a curve of SEC 2, X9.62, WAP, RFC 5639, or SM2. Measured: with each of
/// the 80 that `ecparam -list_curves` names, the original writes the key.
fn is_curve(oid: &[u8]) -> bool {
    match oid {
        [0x2b, 0x81, 4, 0, n] => matches!(n, 1..=10 | 15..=17 | 22..=39),
        [0x2a, 0x86, 0x48, 0xce, 0x3d, 3, 1, n] => matches!(n, 1..=7),
        [0x2a, 0x86, 0x48, 0xce, 0x3d, 3, 0, n] => matches!(n, 1..=7 | 10..=13 | 16..=20),
        [0x67, 0x2b, 1, 4, n] => matches!(n, 1 | 3..=12),
        [0x2b, 0x24, 3, 3, 2, 8, 1, 1, n] => matches!(n, 1..=14),
        _ => oid == [0x2a, 0x81, 0x1c, 0xcf, 0x55, 1, 0x82, 0x2d],
    }
}
/// A public key, taken apart.
pub enum Public<'a> {
    /// The modulus and the exponent.
    Rsa(&'a [u8], &'a [u8]),
    /// The same for RSASSA-PSS alone, and what it may sign.
    Pss(&'a [u8], &'a [u8], Option<pss::Terms>),
    Curve(ec::Name, &'a [u8]),
    Edwards(edwards::Name, &'a [u8]),
    Exchange(&'a [u8]),
    /// One of X448.
    Longer(&'a [u8]),
    /// One for DSA or Diffie-Hellman, with its number.
    Field(field::Group, Vec<u8>),
    /// One against quantum computers.
    Quantum(Set, &'a [u8]),
}
impl<'a> Public<'a> {
    pub fn read(info: &'a [u8]) -> Option<Self> {
        let mut own = Der::sequence(info).filter(|_| x509::is_key_info(info))?;
        let mut kind = own.seq()?;
        let key = own.aligned_bits()?;
        own.end()?;
        Some(match kind.oid()? {
            oid @ (private::RSA | pss::OID) => {
                let mut own = Der::sequence(key)?;
                let (n, e) = (own.integer()?, own.integer()?);
                own.end()?;
                match (oid == pss::OID, kind.peek()) {
                    (false, _) => Self::Rsa(n, e),
                    (true, None) => Self::Pss(n, e, None),
                    (true, Some(_)) => Self::Pss(n, e, Some(pss::Terms::read(kind.seq()?)?)),
                }
            }
            private::EC => {
                let name = ec::Name::of(kind.oid()?)?;
                // Nothing here goes on with both coordinates and the sign in one.
                let usual = matches!(key.first(), Some(2..=4)) && name.holds(key);
                kind.end()?;
                usual.then_some(Self::Curve(name, key))?
            }
            private::X25519 if key.len() == 32 => Self::Exchange(key),
            private::X448 if key.len() == 56 => Self::Longer(key),
            oid if field::Kind::of(oid).is_some() => {
                let own = field::Group::public(field::Kind::of(oid)?, kind.0, key)?;
                Self::Field(own.0, own.1)
            }
            oid if Set::of(oid).is_some() => {
                let set = Set::of(oid).filter(|own| own.holds(key))?;
                Self::Quantum(set, key)
            }
            oid => {
                let name = edwards::Name::of(oid)?;
                (key.len() == name.size()).then_some(Self::Edwards(name, key))?
            }
        })
    }
    /// Whether a key is none that could be written out again. One on a curve that is not built here,
    /// or that the key describes itself, can be, and so can one with the sign of its point in front of
    /// both coordinates.
    pub fn is_damaged(info: &'a [u8]) -> bool {
        let elliptic = || {
            let mut own = Der::sequence(info).filter(|_| x509::is_key_info(info))?;
            let mut kind = own.seq()?;
            (kind.oid()? == private::EC).then_some(())?;
            let Some(oid) = kind.oid() else {
                return kind.seq().map(|_| true);
            };
            Some(match ec::Name::of(oid) {
                Some(name) => own.aligned_bits().is_some_and(|own| name.holds(own)),
                None => is_curve(oid),
            })
        };
        Self::read(info).is_none() && elliptic() != Some(true)
    }
    /// The key as `Private` shows it, without what is private.
    pub fn text(&self) -> String {
        let mut out = String::new();
        match self {
            Self::Rsa(n, e) | Self::Pss(n, e, _) => {
                let _ = writeln!(out, "Public-Key: ({} bit)", bits(n));
                number(&mut out, "Modulus", n);
                number(&mut out, "Exponent", e);
                if let Self::Pss(_, _, only) = self {
                    out += &super::pss::text(*only);
                }
            }
            Self::Curve(name, point) => {
                let _ = writeln!(out, "Public-Key: ({} bit)", curve(*name).2);
                out += "pub:\n";
                rows(&mut out, point);
                named_curve(&mut out, *name);
            }
            Self::Edwards(name, key) => plain(&mut out, edwards_name(*name), "Public", None, key),
            Self::Exchange(key) => plain(&mut out, "X25519", "Public", None, key),
            Self::Longer(key) => plain(&mut out, "X448", "Public", None, key),
            Self::Quantum(set, key) => {
                let _ = writeln!(out, "{} Public-Key:", set.name());
                out += titles(*set)[1];
                rows(&mut out, key);
            }
            Self::Field(own, y) => {
                let size = own.bits();
                let (title, name) = match own.kind {
                    field::Kind::Dsa => ("Public-Key", "pub: "),
                    _ => ("DH Public-Key", "public-key:"),
                };
                let _ = writeln!(out, "{title}: ({size} bit)");
                labeled(&mut out, name, y);
                out += &group(own);
            }
        }
        out
    }
}
/// What stands ahead of the parts of a private and of a public key.
fn titles(set: Set) -> [&'static str; 2] {
    match set {
        Set::Kem(_) => ["dk:\n", "ek:\n"],
        _ => ["priv:\n", "pub:\n"],
    }
}
/// How messages call the kind of a public key.
pub fn kind_name(info: &[u8]) -> &'static str {
    match Public::read(info) {
        Some(Public::Rsa(..)) => "RSA",
        Some(Public::Pss(..)) => "RSA-PSS",
        Some(Public::Curve(ec::Name::Sm2, _)) => "SM2",
        Some(Public::Curve(..)) => "EC",
        Some(Public::Edwards(name, _)) => edwards_name(name),
        Some(Public::Exchange(_)) => "X25519",
        Some(Public::Longer(_)) => "X448",
        Some(Public::Field(own, _)) => super::params::kind_name(own.kind),
        Some(Public::Quantum(set, _)) => set.name(),
        None => "unknown",
    }
}
pub fn secret(raw: Vec<u8>) -> Secret {
    Secret(raw)
}
/// The modulus of an RSA key in a line of capitals.
pub fn modulus(info: &[u8]) -> String {
    match Public::read(info) {
        Some(Public::Rsa(own, ..) | Public::Pss(own, ..)) => {
            let zeros = own.iter().take_while(|b| **b == 0).count();
            format!("Modulus={}", super::text::capitals(&own[zeros..], ""))
        }
        Some(Public::Field(group, own)) if group.kind == field::Kind::Dsa => {
            format!("Modulus={}", super::text::capitals(&own, ""))
        }
        _ => "Modulus=No modulus for this public key type".into(),
    }
}
/// The names of a curve: that of its object identifier, and that of NIST. Then its bits.
pub fn curve(name: ec::Name) -> (&'static str, Option<&'static str>, usize) {
    match name {
        ec::Name::P256 => ("prime256v1", Some("P-256"), 256),
        ec::Name::P384 => ("secp384r1", Some("P-384"), 384),
        ec::Name::P521 => ("secp521r1", Some("P-521"), 521),
        ec::Name::Brainpool256 => ("brainpoolP256r1", None, 256),
        ec::Name::Brainpool384 => ("brainpoolP384r1", None, 384),
        ec::Name::Brainpool512 => ("brainpoolP512r1", None, 512),
        ec::Name::Sm2 => ("SM2", None, 256),
    }
}
/// The curves that keys can be on.
pub const CURVES: [ec::Name; 7] = [
    ec::Name::P384,
    ec::Name::P521,
    ec::Name::P256,
    ec::Name::Brainpool256,
    ec::Name::Brainpool384,
    ec::Name::Brainpool512,
    ec::Name::Sm2,
];
/// A curve by any of its names.
pub fn curve_named(text: &str) -> Option<ec::Name> {
    let other = match text {
        "secp256r1" => "prime256v1",
        "sm2" => "SM2",
        own => own,
    };
    let own = CURVES.iter().find(|name| {
        let (name, nist, _) = curve(**name);
        name == other || nist.is_some_and(|own| own.eq_ignore_ascii_case(other))
    });
    own.copied()
}
fn edwards_name(name: edwards::Name) -> &'static str {
    match name {
        edwards::Name::Ed25519 => "ED25519",
        edwards::Name::Ed448 => "ED448",
    }
}
pub fn named_curve(out: &mut String, name: ec::Name) {
    let (name, nist, _) = curve(name);
    let _ = writeln!(out, "ASN1 OID: {name}");
    if let Some(nist) = nist {
        let _ = writeln!(out, "NIST CURVE: {nist}");
    }
}
pub fn bits(n: &[u8]) -> usize {
    let zeros = n.iter().take_while(|b| **b == 0).count();
    let first = n.get(zeros).map_or(0, |b| b.leading_zeros() as usize);
    8 * (n.len() - zeros) - first
}
/// Bytes with colons, 15 in a row.
fn rows(out: &mut String, raw: &[u8]) {
    let mut left = raw.len();
    for row in raw.chunks(15) {
        out.push_str("    ");
        for byte in row {
            left -= 1;
            let _ = write!(out, "{byte:02x}{}", if left == 0 { "" } else { ":" });
        }
        out.push('\n');
    }
}
/// A number, which stands in one line when it is small.
fn number(out: &mut String, title: &str, raw: &[u8]) {
    labeled(out, &format!("{title}:"), raw);
}
/// What keys for Diffie-Hellman or DSA have in common.
pub fn group(own: &field::Group) -> String {
    let mut out = String::new();
    match own.name() {
        Some(name) => {
            let _ = writeln!(out, "GROUP: {name}");
        }
        None => {
            labeled(&mut out, "P:   ", &own.p);
            if !own.q.is_empty() {
                labeled(&mut out, "Q:   ", &own.q);
            }
            labeled(&mut out, "G:   ", &own.g);
        }
    }
    if let Some(proof) = &own.proof {
        out += "SEED:\n";
        rows(&mut out, &proof.seed);
        if let Some(own) = proof.index {
            let _ = writeln!(out, "gindex: {own}");
        }
        let _ = writeln!(out, "pcounter: {}", proof.counter);
        if let Some(own) = proof.base {
            let _ = writeln!(out, "h: {own}");
        }
    }
    if let Some(own) = own.length {
        let _ = writeln!(out, "recommended-private-length: {own} bits");
    }
    out
}
/// A number behind a title that has its colon.
pub fn labeled(out: &mut String, title: &str, raw: &[u8]) {
    let zeros = raw.iter().take_while(|b| **b == 0).count();
    let raw = &raw[zeros..];
    if raw.len() <= 8 {
        let own = raw.iter().fold(0u64, |n, b| n << 8 | u64::from(*b));
        let _ = writeln!(out, "{title} {own} (0x{own:x})");
        return;
    }
    let _ = writeln!(out, "{title}");
    let sign: &[u8] = if raw[0] > 127 { &[0] } else { &[] };
    let mut own = Secret([sign, raw].concat());
    rows(out, &own.0);
    bu_sys::wipe(&mut own.0);
}
fn plain(out: &mut String, name: &str, kind: &str, secret: Option<&[u8]>, public: &[u8]) {
    let _ = writeln!(out, "{name} {kind}-Key:");
    if let Some(own) = secret {
        out.push_str("priv:\n");
        rows(out, own);
    }
    out.push_str("pub:\n");
    rows(out, public);
}
/// Text that shows a private key, and that is wiped after use.
pub struct Shown(pub String);
impl Drop for Shown {
    fn drop(&mut self) {
        bu_sys::wipe(&mut std::mem::take(&mut self.0).into_bytes());
    }
}
/// All of a private key as text, with its public point in one form or the other.
pub fn text(key: &Private, short: bool) -> Result<Shown> {
    // It holds the text of the largest key without growing, so no part of it stays behind.
    let mut own = Shown(String::with_capacity(1 << 15));
    let out = &mut own.0;
    match key {
        Private::Rsa(own) | Private::Pss(own, _) => {
            let Some(own) = fresh::Rsa::of(own) else {
                return fail("This RSA key has no primes to show");
            };
            let _ = writeln!(out, "Private-Key: ({} bit, 2 primes)", bits(&own.n));
            for (title, raw) in [
                ("modulus", &own.n),
                ("publicExponent", &own.e),
                ("privateExponent", &own.d),
                ("prime1", &own.p),
                ("prime2", &own.q),
                ("exponent1", &own.dp),
                ("exponent2", &own.dq),
                ("coefficient", &own.qi),
            ] {
                number(out, title, raw);
            }
            if let Private::Pss(_, only) = key {
                *out += &super::pss::text(*only);
            }
        }
        Private::Curve(name, own) => {
            let _ = writeln!(out, "Private-Key: ({} bit)\npriv:", curve(*name).2);
            rows(out, &own.secret().0);
            out.push_str("pub:\n");
            match Public::read(&formed(&key.public(), short)) {
                Some(Public::Curve(_, point)) => rows(out, point),
                _ => rows(out, &own.public()),
            }
            named_curve(out, *name);
        }
        Private::Edwards(name, seed) => {
            plain(
                out,
                edwards_name(*name),
                "Private",
                Some(seed),
                &name.public(seed),
            );
        }
        Private::Exchange(own) => {
            let public = bu_cipher::x25519::x25519_basepoint(own);
            plain(out, "X25519", "Private", Some(own), &public);
        }
        Private::Longer(own) => {
            plain(out, "X448", "Private", Some(own), &x448::base(own));
        }
        Private::Field(own) => {
            let size = own.group.bits();
            let [title, first, second] = match own.group.kind {
                field::Kind::Dsa => ["Private-Key", "priv:", "pub: "],
                _ => ["DH Private-Key", "private-key:", "public-key:"],
            };
            let _ = writeln!(out, "{title}: ({size} bit)");
            labeled(out, first, own.secret());
            labeled(out, second, &own.public());
            *out += &group(&own.group);
        }
        Private::Quantum(own) => {
            let _ = writeln!(out, "{} Private-Key:", own.set().name());
            if let Some(seed) = own.seed() {
                out.push_str("seed:\n");
                rows(out, seed);
            }
            let [first, second] = titles(own.set());
            out.push_str(first);
            rows(out, own.bytes());
            out.push_str(second);
            rows(out, own.public());
        }
    }
    Ok(own)
}
/// What is hashed for the identifier of a key (RFC 5280 section 4.2.1.2), and its hash.
pub fn identifier(info: &[u8]) -> Vec<u8> {
    let mut own = Der::sequence(info).unwrap_or(Der(&[]));
    own.seq();
    digests::SHA1.of(&[own.aligned_bits().unwrap_or_default()])
}
/// The public point of a curve with one coordinate, or with both (SEC 1 sections 2.3.3 and
/// 2.3.4). A point that is on no curve stays as it is.
pub fn formed(info: &[u8], short: bool) -> Vec<u8> {
    let Some(Public::Curve(name, point)) = Public::read(info) else {
        return info.to_vec();
    };
    let point = match (short, point[0]) {
        (true, 4) => {
            let (x, y) = point[1..].split_at(name.size());
            Some([&[2 | y[y.len() - 1] & 1], x].concat())
        }
        (false, 2 | 3) => name.whole(point),
        _ => None,
    };
    let Some(point) = point else {
        return info.to_vec();
    };
    let kind = der::sequence(&[&der::value(6, private::EC), &der::value(6, name.oid())]);
    der::sequence(&[&kind, &der::value(3, &[&[0], &point[..]].concat())])
}

/// How a private key is written.
#[derive(Default)]
pub struct Save {
    pub der: bool,
    /// In the form of its own kind, and not as PKCS #8.
    pub older: bool,
    pub cipher: Option<Cipher>,
    pub password: Option<Secret>,
}
impl Save {
    /// The bytes of the file. A password that is missing is asked for.
    pub fn bytes(&mut self, key: &Private) -> Result<Secret> {
        self.with_prompt(key, None)
    }
    pub fn with_prompt(&mut self, key: &Private, prompt: Option<&str>) -> Result<Secret> {
        let failed = |_| super::fault("The system gives no random numbers");
        let text = |own: String| Secret(own.into_bytes());
        let stuck = || super::fault("unable to write key");
        if self.cipher.is_some() && self.password.is_none() {
            self.password = Some(match prompt {
                Some(prompt) => match files::ask(prompt, true)? {
                    own if own.0.len() < files::FEWEST => return fail("unable to write key"),
                    own => own,
                },
                None => files::new_password(None)?,
            });
        }
        let password = self.password.as_ref().map_or(&[][..], |own| &own.0);
        if self.older {
            let (label, raw) = key.older().ok_or_else(stuck)?;
            let raw = Secret(raw);
            // DER has no place for a password in this form.
            return Ok(match (self.der, self.cipher) {
                (true, _) => raw,
                (false, None) => text(pem::encode(label, &raw.0)),
                (false, Some(cipher)) => {
                    let own = locked::seal_older_with(label, &raw.0, password, cipher);
                    text(own.map_err(failed)?)
                }
            });
        }
        let raw = Secret(key.info().ok_or_else(stuck)?);
        let (label, raw) = match self.cipher {
            None => ("PRIVATE KEY", raw),
            Some(cipher) => {
                let own = locked::seal_with(&raw.0, password, ROUNDS, cipher);
                let (how, data) = own.map_err(failed)?;
                let own = der::sequence(&[&how, &der::value(4, &data)]);
                ("ENCRYPTED PRIVATE KEY", Secret(own))
            }
        };
        Ok(match self.der {
            true => raw,
            false => text(pem::encode(label, &raw.0)),
        })
    }
}
/// Whether its kind has a form of its own.
pub fn has_older(key: &Private) -> bool {
    match key {
        Private::Field(own) => own.group.kind == field::Kind::Dsa,
        Private::Curve(..) | Private::Rsa(_) => true,
        _ => false,
    }
}
/// Write a block of PEM, or the bytes alone.
pub fn put(out: &mut Out, der: bool, label: &str, raw: &[u8]) {
    let own = Secret(match der {
        true => raw.to_vec(),
        false => pem::encode(label, raw).into_bytes(),
    });
    match label.ends_with("PRIVATE KEY") {
        true => out.secret(&own.0),
        false => out.add(&own.0),
    }
}
/// What `-out` and the like name for a private key.
pub fn cipher(names: &[String]) -> Result<Option<Cipher>> {
    ciphers::for_key(names)
}

/// How a key signs with a digest. Without one it is what the key wants, or SHA-256.
pub fn algorithm(key: &Private, how: &make::How) -> Result<Algorithm> {
    let digest = how.digest;
    if let (Some(id), false) = (&how.id, matches!(key, Private::Curve(ec::Name::Sm2, _))) {
        let id = String::from_utf8_lossy(id);
        return fail(format!("parameter error \"distid:{id}\""));
    }
    let bits = |own: Option<digests::Kind>| {
        let own = own.unwrap_or(digests::SHA256);
        match own.is_signed() {
            true => Ok(own.bits),
            false => fail(format!("A signature with {} is not built", own.shown)),
        }
    };
    match key {
        Private::Rsa(own) if how.pss == Some(true) => {
            let terms = how.wish.terms(bits(digest)?, own.bits(), None);
            let small = || super::fault("This key is too small for such a signature");
            terms.map(Algorithm::Pss).ok_or_else(small)
        }
        Private::Rsa(_) if how.wish != Wish::default() => {
            fail("A salt and a mask are for the option rsa_padding_mode:pss alone")
        }
        Private::Rsa(_) => Ok(Algorithm::Pkcs1(bits(digest)?)),
        Private::Pss(_, _) if how.pss == Some(false) => {
            fail("parameter error \"rsa_padding_mode:pkcs1\"")
        }
        Private::Pss(own, only) => {
            let digest = digest.map_or_else(|| super::pss::digest(*only), Ok)?;
            let terms = how.wish.terms(bits(Some(digest))?, own.bits(), *only);
            let fits = only.is_none_or(|only| how.wish.fits(only, true));
            let terms = terms.filter(|_| fits).map(Algorithm::Pss);
            terms.ok_or_else(|| super::fault("This key does not allow such a signature"))
        }
        Private::Curve(ec::Name::Sm2, _) => match digest.is_none_or(|own| own == digests::SM3) {
            true => Ok(Algorithm::Sm2),
            false => fail("A key for SM2 signs with the digest SM3 alone"),
        },
        Private::Curve(..) => Ok(Algorithm::Ec(bits(digest)?)),
        Private::Edwards(name, _) => Ok(Algorithm::Edwards(*name)),
        Private::Field(own) if own.group.kind == field::Kind::Dsa => {
            match bits(digest)? {
                // It has no name for a signature with MD5.
                128 => fail("Error setting context"),
                bits => Ok(Algorithm::Dsa(bits)),
            }
        }
        Private::Quantum(own) if own.set().signs() => Ok(Algorithm::Quantum(own.set())),
        Private::Exchange(_) | Private::Longer(_) | Private::Field(_) | Private::Quantum(_) => {
            fail("A key of this kind signs nothing")
        }
    }
}
/// What a key and the public one of someone else have in common. None if they are not of one
/// kind.
pub fn shared(key: &Private, info: &[u8]) -> Option<Secret> {
    let own = match (key, Public::read(info)?) {
        (Private::Curve(name, own), Public::Curve(other, point))
            if *name == other && other != ec::Name::Sm2 =>
        {
            let whole = name.whole(point);
            own.shared(whole.as_deref().unwrap_or(point))
        }
        (Private::Exchange(own), Public::Exchange(point)) => {
            let own = x25519::x25519(own, point.try_into().ok()?);
            Some(own.to_vec())
        }
        (Private::Longer(own), Public::Longer(point)) => {
            let own = x448::x448(own, point.try_into().ok()?);
            Some(own.to_vec())
        }
        (Private::Field(own), Public::Field(group, y)) => {
            let other = [&group.p, &group.g];
            let same = [&own.group.p, &own.group.g] == other && own.group.kind == group.kind;
            // Zeros in front are left out (RFC 5246 section 8.1.2).
            let mut own = Secret(
                own.shared(&y)
                    .filter(|_| same && group.kind != field::Kind::Dsa)?,
            );
            let zeros = own.0.iter().take_while(|b| **b == 0).count();
            Some(own.0.split_off(zeros))
        }
        _ => None,
    };
    bu_cipher::clear_stack();
    let own = Secret(own?);
    // Points of a small order have nothing but zeros in common (RFC 7748 section 6).
    own.0.iter().any(|b| *b != 0).then_some(own)
}
/// The label that a file has for the parameters of a curve.
pub fn curve_label(name: ec::Name) -> &'static str {
    match name {
        ec::Name::Sm2 => "SM2 PARAMETERS",
        _ => "EC PARAMETERS",
    }
}
/// Sign with it, and with the identifier of the signer if there is one.
pub fn sign_as(
    key: &Private,
    algorithm: Algorithm,
    id: Option<&[u8]>,
    message: &[u8],
) -> Result<Vec<u8>> {
    let (Private::Curve(ec::Name::Sm2, own), Some(id)) = (key, id) else {
        return sign(key, algorithm, message);
    };
    let Some(front) = sm2::front(id, &own.public()) else {
        return fail("The identifier of a signer has at most 8190 bytes");
    };
    let own = key.sign_digest(algorithm, &sm2::sm3(&[&front, message]));
    own.map_err(|_| make::no_random())?
        .ok_or_else(|| super::fault("This key signs nothing"))
}
/// Sign with it.
pub fn sign(key: &Private, algorithm: Algorithm, message: &[u8]) -> Result<Vec<u8>> {
    match key.sign(algorithm, message) {
        Ok(Some(own)) => Ok(own),
        Ok(None) => fail("This key is too small for such a signature"),
        Err(_) => fail("The system gives no random numbers"),
    }
}

#[test]
fn numbers_show_their_size() {
    assert_eq!(
        [bits(&[]), bits(&[0, 0]), bits(&[0, 1, 0]), bits(&[128])],
        [0, 0, 9, 8]
    );
    let mut out = String::new();
    number(&mut out, "a", &[0, 1, 0, 1]);
    number(&mut out, "b", &[&[0x80][..], &[1; 16]].concat());
    let long = "    00:80:01:01:01:01:01:01:01:01:01:01:01:01:01:\n    01:01:01\n";
    assert_eq!(out, format!("a: 65537 (0x10001)\nb:\n{long}"));
}
