//! Private keys: their numbers, how a passphrase guards them in a packet (RFC 9580, 5.5.3), and
//! what they do. No number leaves here but in a [`Secret`], which nobody can read afterwards.
use crate::{
    algorithm::{self, bits, plain, Curve, Doing, Hash},
    cipher::{Cipher, Stretch},
    key::PublicKey,
    packet::Bytes,
    say::{Failure, Result},
};
use bu_cipher::{ct_eq, dh, dsa, edwards, fresh, rsa, signature, x25519, x448};
use bu_secret::Secret;

/// Who does what a private key does: the key, or a program that keeps it. An error is that nobody
/// did it, as where the owner gave no passphrase.
pub trait Holder {
    fn key(&self) -> &PublicKey;
    /// The numbers of a signature over a digest.
    fn sign(&self, hash: Hash, digest: &[u8]) -> Result<Vec<Vec<u8>>>;
    /// The first coordinate of the point that this key and another one share. The wrapped key of
    /// the message is for whoever wants to know what it is asked for.
    fn shared(&self, point: &[u8], wrapped: &[u8]) -> Result<Option<Secret>>;
    /// What the numbers of a message say to a key of RSA or ElGamal, without the padding.
    fn opened(&self, numbers: &[Vec<u8>]) -> Result<Option<Secret>>;
}
impl Holder for Private {
    fn key(&self) -> &PublicKey {
        &self.key
    }
    fn sign(&self, hash: Hash, digest: &[u8]) -> Result<Vec<Vec<u8>>> {
        Self::sign(self, hash, digest)
    }
    fn shared(&self, point: &[u8], _: &[u8]) -> Result<Option<Secret>> {
        let own = self.shared(point);
        Ok(own.and_then(|own| Some(Secret(first(&own)?.to_vec()))))
    }
    fn opened(&self, numbers: &[Vec<u8>]) -> Result<Option<Secret>> {
        let own = self.opened(numbers);
        Ok(own.and_then(|own| unpadded(&own)))
    }
}
/// The first coordinate of a point in any of its forms.
pub fn first(point: &[u8]) -> Option<&[u8]> {
    match point {
        [4, own @ ..] if own.len() % 2 == 0 => Some(&own[..own.len() / 2]),
        // 41 is for the first coordinate alone, as some cards give it.
        [0x40 | 0x41, own @ ..] if own.len() % 2 == 0 => Some(own),
        own => (own.len() % 2 == 0 && !own.is_empty()).then_some(own),
    }
}
/// What stands behind the padding of a message to RSA or ElGamal, with or without its first zero.
pub fn unpadded(own: &[u8]) -> Option<Secret> {
    let own = own.strip_prefix(&[0]).unwrap_or(own).strip_prefix(&[2])?;
    let end = own.iter().position(|b| *b == 0)?;
    (end >= 8).then(|| Secret(own[end + 1..].to_vec()))
}
/// The numbers of a private key that belong to a public one.
pub struct Private {
    pub key: PublicKey,
    /// As the packets have them, without zeros in front: d, p, q, and u for RSA, and one for the
    /// others.
    numbers: Vec<Secret>,
}
/// What stands behind the public part of a key in a packet.
pub enum Part {
    Open(Private),
    Locked(Locked),
    /// Only a word that the private part is somewhere else.
    Missing,
    /// The same, and it is in a card.
    Card,
}
/// Numbers that a passphrase opens.
#[derive(Clone)]
pub struct Locked {
    pub cipher: Cipher,
    pub stretch: Stretch,
    pub iv: Vec<u8>,
    /// Whether a sum stands behind the numbers, and not a digest.
    pub sums: bool,
    pub data: Vec<u8>,
}

/// How many private numbers a key has.
pub fn count(algorithm: u8) -> usize {
    match algorithm {
        algorithm::RSA | algorithm::RSA_ENCRYPTS | algorithm::RSA_SIGNS => 4,
        _ => 1,
    }
}
fn bad() -> Failure {
    Failure::new("Bad secret key", 7)
}
/// So many bytes with a number at their end.
pub fn filled(own: &[u8], size: usize) -> Option<Secret> {
    let own = plain(own);
    let mut out = Secret(vec![0; size]);
    let from = size.checked_sub(own.len())?;
    out.0[from..].copy_from_slice(own);
    Some(out)
}
fn turned(mut own: Secret) -> Secret {
    own.0.reverse();
    own
}
fn sum(raw: &[u8]) -> [u8; 2] {
    raw.iter()
        .fold(0u16, |sum, b| sum.wrapping_add((*b).into()))
        .to_be_bytes()
}

impl Private {
    /// The key with its private numbers. An error is one whose two halves do not fit.
    pub fn new(key: &PublicKey, numbers: Vec<Secret>) -> Result<Self> {
        let numbers = numbers
            .into_iter()
            .map(|own| Secret(plain(&own).to_vec()))
            .collect();
        let own = Self {
            key: key.clone(),
            numbers,
        };
        match own.numbers.len() == count(key.algorithm) && own.fits() {
            true => Ok(own),
            false => Err(bad()),
        }
    }
    pub fn numbers(&self) -> &[Secret] {
        &self.numbers
    }
    fn rsa(&self) -> Option<rsa::Private> {
        let [n, e] = [0, 1].map(|at| plain(&self.key.numbers[at]));
        let e = filled(e, 4)?;
        let e = u32::from_be_bytes(e[..].try_into().ok()?);
        let [d, p, q, u] = &self.numbers[..] else {
            return None;
        };
        // The last one is the inverse of the first prime, which makes it the second here.
        Some(rsa::Private::new(n, e, d)?.with(q, p, u))
    }
    /// The number on a curve in the order of bytes that it has there.
    fn scalar(&self) -> Option<(&'static Curve, Secret)> {
        let curve = self.key.curve()?;
        let own = filled(&self.numbers[0], curve.size())?;
        Some(match curve.does() {
            Doing::X25519 | Doing::X448 => (curve, turned(own)),
            _ => (curve, own),
        })
    }
    /// Whether the public numbers follow from the private ones. A file that somebody else could
    /// write gives a key away if it is used without a look at this.
    fn fits(&self) -> bool {
        let fits = || {
            let public = |at: usize| plain(&self.key.numbers[at]);
            Some(match self.key.algorithm {
                algorithm::RSA | algorithm::RSA_ENCRYPTS | algorithm::RSA_SIGNS => {
                    let (n, e) = (public(0), public(1));
                    let own = self.rsa().filter(|_| signature::sound(n, e))?;
                    let mut any = vec![0x5a; n.len()];
                    any[0] = 0;
                    dh::public_power(n, &own.sign(&any), e) == any
                }
                algorithm::DSA | algorithm::ELGAMAL | algorithm::ELGAMAL_OLD => {
                    let is_dsa = self.key.algorithm == algorithm::DSA;
                    let (p, g, y) = match is_dsa {
                        true => (public(0), public(2), public(3)),
                        false => (public(0), public(1), public(2)),
                    };
                    let sound = (96..=1024).contains(&p.len())
                        && p[p.len() - 1] & 1 == 1
                        && self.numbers[0].len() <= p.len()
                        && g.len() <= p.len()
                        && (g.len() < p.len() || g < p);
                    sound && plain(&dh::power(p, g, &self.numbers[0])) == y
                }
                _ => {
                    let (curve, scalar) = self.scalar()?;
                    let point = curve.public(&scalar)?;
                    let own = &self.key.numbers[1];
                    own == &point || own.strip_prefix(b"\x40") == Some(&point[..])
                }
            })
        };
        let own = fits().unwrap_or(false);
        bu_cipher::clear_stack();
        own
    }
    /// The numbers of a signature over a digest.
    pub fn sign(&self, hash: Hash, digest: &[u8]) -> Result<Vec<Vec<u8>>> {
        let own = self.signed(hash, digest);
        bu_cipher::clear_stack();
        let own = own?.ok_or_else(|| Failure::new("Unusable secret key", 54))?;
        // A fault of the machine in the middle of this can give the key away.
        let own: Vec<_> = own.iter().map(|own| plain(own).to_vec()).collect();
        match algorithm::holds(self.key.algorithm, &self.key.numbers, hash, digest, &own) {
            Ok(true) => Ok(own),
            _ => Err(bad()),
        }
    }
    fn signed(&self, hash: Hash, digest: &[u8]) -> Result<Option<Vec<Vec<u8>>>> {
        let public = |at: usize| plain(&self.key.numbers[at]);
        Ok(match self.key.algorithm {
            algorithm::RSA | algorithm::RSA_SIGNS => {
                let size = public(0).len();
                let Some(own) = self.rsa().filter(|_| size >= hash.size() + 30) else {
                    return Ok(None);
                };
                Some(vec![own.sign(&algorithm::encoded(hash, digest, size))])
            }
            algorithm::DSA => {
                let [p, q, g, y] = [0, 1, 2, 3].map(public);
                let own = dsa::Key { p, q, g, y }.sign(&self.numbers[0], digest)?;
                own.map(Vec::from)
            }
            _ => self.scalar().and_then(|(curve, own)| match curve.does() {
                Doing::Ecdsa(name) if self.key.algorithm == algorithm::ECDSA => {
                    let mac = |key: &[u8], raw: &[u8]| hash.keyed(key, raw);
                    let (r, s) = name.key(&own)?.sign(digest, &mac)?;
                    Some(vec![r, s])
                }
                Doing::Edwards(name) if self.key.algorithm == algorithm::EDDSA => {
                    let own = name.sign(&own, digest);
                    let (r, s) = own.split_at(own.len() / 2);
                    Some(vec![r.to_vec(), s.to_vec()])
                }
                _ => None,
            }),
        })
    }
    /// The point that this key and another one share, in the form that the curve has for it.
    pub fn shared(&self, point: &[u8]) -> Option<Secret> {
        let (curve, own) = self.scalar()?;
        let shared = curve.shared(&own, point);
        bu_cipher::clear_stack();
        shared
    }
    /// What the numbers of a message say to a key of RSA or ElGamal, padding and all.
    pub fn opened(&self, numbers: &[Vec<u8>]) -> Option<Secret> {
        let own = match (self.key.algorithm, numbers) {
            (algorithm::RSA | algorithm::RSA_ENCRYPTS, [own]) => self.rsa()?.raw(plain(own)),
            (algorithm::ELGAMAL, [a, b]) => {
                let p = plain(&self.key.numbers[0]);
                bu_cipher::elgamal::decrypt(p, &self.numbers[0], plain(a), plain(b))
            }
            _ => None,
        };
        bu_cipher::clear_stack();
        own.map(Secret)
    }
    /// The numbers as a packet has them.
    fn raw(&self) -> Secret {
        let size = self.numbers.iter().map(|own| own.len() + 2).sum::<usize>();
        // There is room for what stands behind them.
        let mut out = Secret(Vec::with_capacity(size + 20));
        for own in &self.numbers {
            out.0.extend((bits(own) as u16).to_be_bytes());
            out.0.extend(&own[..]);
        }
        out
    }
    /// The body of a packet with this key, and with a passphrase around it if there is one.
    pub fn packet(&self, word: Option<&[u8]>, count: u8) -> Result<Vec<u8>> {
        let mut raw = self.raw();
        let mut out = self.key.body.clone();
        let Some(word) = word.filter(|own| !own.is_empty()) else {
            out.push(0);
            out.extend(&raw[..]);
            out.extend(sum(&raw));
            return Ok(out);
        };
        let digest = Hash::SHA1.of(&[&raw]);
        raw.0.extend(digest);
        let (cipher, stretch) = (Cipher::AES, Stretch::new(3, Hash::SHA1, count)?);
        let iv = bu_cipher::random::<16>()?;
        let key = stretch.key(word, 16).ok_or_else(bad)?;
        let mut run = cipher.stream(&key, &iv, true).ok_or_else(bad)?;
        run.run(&mut raw.0);
        let own = Locked {
            cipher,
            stretch,
            iv: iv.to_vec(),
            sums: false,
            data: raw.to_vec(),
        };
        own.write(&mut out);
        Ok(out)
    }
}
/// The body of a packet for a key whose private part is not given away.
pub fn empty(key: &PublicKey) -> Vec<u8> {
    let mut out = key.body.clone();
    out.extend(b"\xff\x00\x65\x00GNU\x01");
    out
}
/// The body of a packet for a key that is in a card, which has this serial number.
pub fn in_card(key: &PublicKey, serial: &[u8]) -> Vec<u8> {
    let mut out = key.body.clone();
    let serial = &serial[..serial.len().min(16)];
    out.extend(b"\xff\x00\x65\x00GNU\x02");
    out.push(serial.len() as u8);
    out.extend(serial);
    out
}
impl Part {
    /// What is behind the public part of a key.
    pub fn read(key: &PublicKey, raw: &[u8]) -> Result<Self> {
        let not = |why: &str| Err(Failure::new(why, 84));
        let short = || Failure::invalid_packet();
        let mut own = Bytes(raw);
        let usage = own.byte().ok_or_else(short)?;
        if key.version != 4 {
            return not("a private key of this version is not here yet");
        }
        if usage == 0 {
            let mut size = 0;
            let mut numbers = Vec::new();
            for _ in 0..count(key.algorithm) {
                let (_, one) = own.number().ok_or_else(short)?;
                size += 2 + one.len();
                numbers.push(Secret(one.to_vec()));
            }
            if own.0 != sum(&raw[1..1 + size]) {
                return Err(Failure::new("Checksum error", 10));
            }
            return Ok(Self::Open(Private::new(key, numbers)?));
        }
        let (cipher, stretch) = match usage {
            254 | 255 => {
                let cipher = Cipher(own.byte().ok_or_else(short)?);
                if let [101, _, b'G', b'N', b'U', kind, ..] = own.0 {
                    return match kind {
                        1 => Ok(Self::Missing),
                        2 => Ok(Self::Card),
                        _ => not("unknown form of a private key"),
                    };
                }
                let own = Stretch::read(&mut own);
                (cipher, own.map_err(|why| Failure::new(why, 84))?)
            }
            253 => return not("a private key in this form is not here yet"),
            own => {
                let stretch = Stretch {
                    mode: 0,
                    hash: Hash::MD5,
                    salt: [0; 8],
                    count: 0,
                };
                (Cipher(own), stretch)
            }
        };
        if cipher.key().is_none() {
            return Err(Failure::new("Invalid cipher algorithm", 12));
        }
        let iv = own.take(cipher.block()).ok_or_else(short)?.to_vec();
        Ok(Self::Locked(Locked {
            cipher,
            stretch,
            iv,
            sums: usage != 254,
            data: own.0.to_vec(),
        }))
    }
}
impl Locked {
    /// What stands behind the public part.
    pub fn write(&self, out: &mut Vec<u8>) {
        out.push(if self.sums { 255 } else { 254 });
        out.push(self.cipher.0);
        self.stretch.write(out);
        out.extend(&self.iv);
        out.extend(&self.data);
    }
    /// The key. None for a passphrase that is not the right one.
    pub fn open(&self, key: &PublicKey, word: &[u8]) -> Result<Option<Private>> {
        let Some(raw) = self.text(word) else {
            return Ok(None);
        };
        let mut rest = Bytes(&raw);
        let mut numbers = Vec::new();
        for _ in 0..count(key.algorithm) {
            numbers.push(Secret(rest.number().ok_or_else(bad)?.1.to_vec()));
        }
        match rest.0.is_empty() {
            true => Private::new(key, numbers).map(Some),
            false => Err(bad()),
        }
    }
    fn text(&self, word: &[u8]) -> Option<Secret> {
        let own = self.stretch.key(word, self.cipher.key()?)?;
        let mut raw = Secret(self.data.clone());
        self.cipher.stream(&own, &self.iv, false)?.run(&mut raw.0);
        let end = raw.len().checked_sub(if self.sums { 2 } else { 20 })?;
        let (text, check) = raw.split_at(end);
        let right = match self.sums {
            true => ct_eq(&sum(text), check),
            false => ct_eq(&Hash::SHA1.of(&[text]), check),
        };
        right.then(|| Secret(text.to_vec()))
    }
}

/// What a new key is made of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Make {
    /// The bits of the modulus.
    Rsa(usize),
    /// A curve, and whether the key encrypts.
    Curve(&'static Curve, bool),
}
impl Make {
    /// A new key of a time, from the random numbers of the kernel.
    pub fn key(self, created: u32) -> Result<Private> {
        let mut body = vec![4];
        body.extend(created.to_be_bytes());
        let mut public = |algorithm: u8, all: &[&[u8]], curve: Option<&[u8]>| {
            body.push(algorithm);
            if let Some(own) = curve {
                body.push(own.len() as u8);
                body.extend(own);
            }
            for own in all {
                body.extend((bits(own) as u16).to_be_bytes());
                body.extend(plain(own));
            }
        };
        let numbers = match self {
            Self::Rsa(size) => {
                let own = fresh::Rsa::new(size)?;
                public(algorithm::RSA, &[&own.n, &own.e], None);
                // The smaller prime comes first, and then the inverse is that of it.
                let all = [&own.d, &own.q, &own.p, &own.qi];
                all.map(|own| Secret(own.clone())).into()
            }
            Self::Curve(curve, encrypts) => {
                let own = curve.random()?;
                let mut point = curve.public(&own).ok_or_else(bad)?;
                if !matches!(curve.does(), Doing::Ecdsa(_) | Doing::Koblitz) {
                    point.insert(0, 0x40);
                }
                let algorithm = match curve.does() {
                    _ if encrypts => algorithm::ECDH,
                    Doing::Edwards(_) => algorithm::EDDSA,
                    _ => algorithm::ECDSA,
                };
                public(algorithm, &[&point], Some(curve.oid()));
                if encrypts {
                    let (hash, cipher) = curve.wraps();
                    body.extend([3, 1, hash.0, cipher.0]);
                }
                vec![match curve.does() {
                    Doing::X25519 | Doing::X448 => turned(own),
                    _ => own,
                }]
            }
        };
        let (key, _) = PublicKey::read(&body).map_err(|_| bad())?;
        Private::new(&key, numbers)
    }
}
/// What curves do with a private number, in the order of bytes that each has.
impl Curve {
    /// The bytes of a private number.
    pub fn size(&self) -> usize {
        match self.does() {
            Doing::Edwards(own) => own.size(),
            _ => self.bits.div_ceil(8),
        }
    }
    fn random(&self) -> Result<Secret> {
        let mut own = Secret(bu_cipher::random::<66>()?[..self.size()].to_vec());
        match self.does() {
            Doing::Ecdsa(name) => loop {
                // P-521 is the one whose order has fewer bits than its bytes.
                own.0[0] &= if self.bits == 521 { 1 } else { 255 };
                if name.key(&own).is_some() {
                    break;
                }
                own.0
                    .copy_from_slice(&bu_cipher::random::<66>()?[..self.size()]);
            },
            // The form that RFC 7748, 5, gives them, which other programs want in the file.
            Doing::X25519 => {
                own.0[0] &= 248;
                own.0[31] = own.0[31] & 127 | 64;
            }
            Doing::X448 => {
                own.0[0] &= 252;
                own.0[55] |= 128;
            }
            Doing::Edwards(edwards::Name::Ed25519) => {}
            _ => return Err(Failure::new("Unsupported algorithm", 84)),
        }
        Ok(own)
    }
    fn public(&self, own: &[u8]) -> Option<Vec<u8>> {
        Some(match self.does() {
            Doing::Ecdsa(name) => name.key(own)?.public(),
            Doing::Edwards(name) => name.public(own),
            Doing::X25519 => x25519::x25519_basepoint(own.try_into().ok()?).to_vec(),
            Doing::X448 => x448::base(own.try_into().ok()?).to_vec(),
            Doing::Koblitz => return None,
        })
    }
    /// What this private number and a public point share.
    fn shared(&self, own: &[u8], point: &[u8]) -> Option<Secret> {
        let short = point.strip_prefix(b"\x40").unwrap_or(point);
        let shared = match self.does() {
            Doing::Ecdsa(name) => name.key(own)?.product(point)?,
            Doing::X25519 => x25519::x25519(own.try_into().ok()?, short.try_into().ok()?).to_vec(),
            Doing::X448 => x448::x448(own.try_into().ok()?, short.try_into().ok()?).to_vec(),
            _ => return None,
        };
        // Zeros alone come from a point that somebody chose for it (RFC 7748, 6.1).
        let shared = Secret(shared);
        (!ct_eq(&shared, &vec![0; shared.len()])).then_some(shared)
    }
    /// A new pair for one message: the point, and what it shares with another one.
    pub fn once(&self, point: &[u8]) -> Result<Option<(Vec<u8>, Secret)>> {
        let own = self.random()?;
        let shared = self.shared(&own, point);
        let shared = shared.and_then(|own| Some(Secret(first(&own)?.to_vec())));
        let mut mine = self.public(&own);
        if let (Some(mine), Doing::X25519 | Doing::X448) = (&mut mine, self.does()) {
            mine.insert(0, 0x40);
        }
        bu_cipher::clear_stack();
        Ok(mine.zip(shared))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> impl Iterator<Item = Make> {
        let curves = Curve::names().filter(|own| !matches!(*own, "ed448" | "secp256k1"));
        let curves = curves
            .filter_map(Curve::named)
            .flat_map(|own| match own.does() {
                Doing::Ecdsa(_) => vec![Make::Curve(own, false), Make::Curve(own, true)],
                Doing::Edwards(_) => vec![Make::Curve(own, false)],
                _ => vec![Make::Curve(own, true)],
            });
        curves.chain([Make::Rsa(1024)])
    }
    #[test]
    fn a_new_key_goes_through_a_packet() {
        for make in all() {
            let own = make.key(1_700_000_000).unwrap();
            for word in [None, Some(&b"a word"[..])] {
                let raw = own.packet(word, 0).unwrap();
                let (key, rest) = PublicKey::read(&raw).unwrap();
                assert_eq!(key, own.key);
                let again = match (Part::read(&key, rest).unwrap(), word) {
                    (Part::Open(own), None) => own,
                    (Part::Locked(own), Some(word)) => {
                        assert!(own.open(&key, b"another").unwrap().is_none());
                        own.open(&key, word).unwrap().unwrap()
                    }
                    _ => panic!("{make:?}"),
                };
                assert!(again.raw()[..] == own.raw()[..], "{make:?}");
                let last = raw.len() - 1;
                let short = PublicKey::read(&raw[..last]).unwrap().1.to_vec();
                match Part::read(&key, &short) {
                    Ok(Part::Locked(own)) => {
                        assert!(own.open(&key, word.unwrap()).unwrap().is_none());
                    }
                    own => assert!(own.is_err(), "{make:?}"),
                }
            }
        }
    }
    #[test]
    fn a_foreign_half_is_no_key() {
        for make in all() {
            let [one, two] = [1, 2].map(|at| make.key(at).unwrap());
            let numbers = |own: &Private| {
                let all = own.numbers.iter();
                all.map(|own| Secret(own.to_vec())).collect::<Vec<_>>()
            };
            assert!(Private::new(&two.key, numbers(&one)).is_err(), "{make:?}");
            assert!(Private::new(&one.key, numbers(&one)).is_ok(), "{make:?}");
        }
    }
    #[test]
    fn signatures_hold() {
        for make in all().filter(|own| !matches!(own, Make::Curve(_, true))) {
            let own = make.key(1).unwrap();
            for hash in Hash::all() {
                let digest = hash.of(&[b"text"]);
                let Ok(sig) = own.sign(hash, &digest) else {
                    // A curve asks for a digest that is long enough.
                    let is_short = own.key.algorithm == algorithm::ECDSA;
                    assert!(
                        is_short && hash.size() * 8 < own.key.size(),
                        "{make:?} {hash:?}"
                    );
                    continue;
                };
                let holds = |digest: &[u8]| {
                    algorithm::holds(own.key.algorithm, &own.key.numbers, hash, digest, &sig)
                };
                assert_eq!(holds(&digest).ok(), Some(true), "{make:?} {hash:?}");
                assert_ne!(holds(&hash.of(&[b"other"])).ok(), Some(true));
            }
        }
    }
}
