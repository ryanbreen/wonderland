//! The three kinds of keys against quantum computers behind one door: ML-KEM (FIPS 203), ML-DSA
//! (FIPS 204), and SLH-DSA (FIPS 205), and how files keep them (RFC 9935, RFC 9881, and RFC 9909).
use super::{
    der::{self, Der},
    mldsa, mlkem, random, slhdsa,
};
use std::io;

/// The parameter sets, which make a kind of key each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Set {
    /// ML-KEM, by its rank of 2, 3, or 4.
    Kem(usize),
    Lattice(mldsa::Kind),
    Hash(slhdsa::Kind),
}
/// The object identifiers of ML-KEM (RFC 9935 section 3).
const KEM: [&[u8]; 3] = [
    b"\x60\x86\x48\x01\x65\x03\x04\x04\x01",
    b"\x60\x86\x48\x01\x65\x03\x04\x04\x02",
    b"\x60\x86\x48\x01\x65\x03\x04\x04\x03",
];
impl Set {
    pub fn all() -> impl Iterator<Item = Self> {
        let kem = (2..5).map(Self::Kem);
        let lattice = mldsa::Kind::ALL.into_iter().map(Self::Lattice);
        kem.chain(lattice)
            .chain(slhdsa::Kind::all().map(Self::Hash))
    }
    pub fn oid(self) -> &'static [u8] {
        match self {
            Self::Kem(rank) => KEM[rank - 2],
            Self::Lattice(own) => own.oid(),
            Self::Hash(own) => own.oid(),
        }
    }
    pub fn of(oid: &[u8]) -> Option<Self> {
        Self::all().find(|own| own.oid() == oid)
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Kem(rank) => ["ML-KEM-512", "ML-KEM-768", "ML-KEM-1024"][rank - 2],
            Self::Lattice(own) => own.name(),
            Self::Hash(own) => own.name(),
        }
    }
    /// The one with this name, in any case. The names without a line, and those of the object
    /// identifiers, count too.
    pub fn named(name: &str) -> Option<Self> {
        let name = name.to_ascii_uppercase();
        let own = name.strip_prefix("ID-ALG-").or(name.strip_prefix("ID-"));
        let own = own.unwrap_or(&name);
        let same = |set: &Self| match set {
            Self::Hash(_) => set.name().eq_ignore_ascii_case(own),
            _ => set.name() == own || set.name().replace('-', "") == name,
        };
        Self::all().find(same)
    }
    pub fn signs(self) -> bool {
        !matches!(self, Self::Kem(_))
    }
    /// The bits of a cipher that is as strong.
    pub fn strength(self) -> usize {
        match self {
            Self::Kem(rank) => 64 * rank,
            Self::Lattice(own) => own.strength(),
            Self::Hash(own) => 8 * own.part(),
        }
    }
    /// The bytes of a seed, of a public key, and of a private one.
    pub fn seed(self) -> usize {
        match self {
            Self::Kem(_) => 64,
            Self::Lattice(_) => 32,
            Self::Hash(own) => 3 * own.part(),
        }
    }
    pub fn public(self) -> usize {
        match self {
            Self::Kem(rank) => mlkem::public(rank),
            Self::Lattice(own) => own.public(),
            Self::Hash(own) => own.public(),
        }
    }
    /// The random bytes of a signature.
    pub fn noise(self) -> usize {
        match self {
            Self::Hash(own) => own.part(),
            _ => 32,
        }
    }
    /// Whether these can be the bytes of a public key.
    pub fn holds(self, key: &[u8]) -> bool {
        match self {
            Self::Kem(rank) => mlkem::is_sound(rank, key),
            _ => key.len() == self.public(),
        }
    }
    pub fn private(self) -> usize {
        match self {
            Self::Kem(rank) => mlkem::private(rank),
            Self::Lattice(own) => own.private(),
            Self::Hash(own) => own.private(),
        }
    }
}

/// How a signature is made or checked, other than as it is done for certificates.
#[derive(Clone, Default)]
pub struct How {
    /// What the signature is for, in up to 255 bytes.
    pub context: Vec<u8>,
    /// The message has its encoding, or needs none, and the context does not count.
    pub plain: bool,
    /// The message is the 64 bytes that stand for one in ML-DSA (mu).
    pub short: bool,
    /// What stands for the random bytes. The same message has the same signature then.
    pub chosen: Option<Vec<u8>>,
    /// The same without any.
    pub settled: bool,
}
impl How {
    /// What goes ahead of the message. None for a context that is too long.
    fn front(&self) -> Option<Vec<u8>> {
        if self.plain {
            return Some(Vec::new());
        }
        let size = u8::try_from(self.context.len()).ok()?;
        Some([&[0, size], &self.context[..]].concat())
    }
    fn stands_for(&self, public: &[u8], message: &[u8]) -> Option<[u8; 64]> {
        if self.short {
            return message.try_into().ok();
        }
        let mut own = mldsa::Message::new(public);
        own.update(&self.front()?);
        own.update(message);
        Some(own.end())
    }
}

/// A private key.
pub enum Own {
    Kem(mlkem::Private),
    Lattice(mldsa::Private),
    Hash(slhdsa::Private),
}
impl Own {
    pub fn new(set: Set) -> io::Result<Self> {
        let mut seed = random::<96>()?;
        let own = Self::seeded(set, &seed[..set.seed()]);
        bu_sys::wipe(&mut seed);
        own.ok_or_else(|| io::Error::other("a seed of another size"))
    }
    /// The key that comes from a seed. None if that has another size.
    pub fn seeded(set: Set, seed: &[u8]) -> Option<Self> {
        let own = match set {
            Set::Kem(rank) => Self::Kem(mlkem::Private::new(rank, seed.try_into().ok()?)),
            Set::Lattice(kind) => Self::Lattice(mldsa::Private::new(kind, seed.try_into().ok()?)),
            Set::Hash(kind) => Self::Hash(slhdsa::Private::new(kind, seed)?),
        };
        super::clear_stack();
        Some(own)
    }
    /// The key in the form of its standard. None if its parts do not belong together.
    pub fn whole(set: Set, raw: &[u8]) -> Option<Self> {
        let own = match set {
            Set::Kem(rank) => mlkem::Private::whole(rank, raw).map(Self::Kem),
            Set::Lattice(kind) => mldsa::Private::whole(kind, raw).map(Self::Lattice),
            Set::Hash(kind) => slhdsa::Private::whole(kind, raw).map(Self::Hash),
        };
        super::clear_stack();
        own
    }
    /// What the key of PKCS #8 has: a seed, a whole key, or both (RFC 9935 section 6 and RFC 9881
    /// section 6). Other programs write either without a tag, or a whole key with the public one
    /// after it. SLH-DSA has but the whole key (RFC 9909 section 6).
    pub fn read(set: Set, raw: &[u8]) -> Option<Self> {
        if matches!(set, Set::Hash(_)) || raw.len() == set.private() {
            return Self::whole(set, raw);
        }
        if raw.len() == set.seed() {
            return Self::seeded(set, raw);
        }
        let mut own = Der(raw);
        let part = own.read(*raw.first()?)?;
        own.end()?;
        match raw[0] {
            0x80 => Self::seeded(set, part),
            4 if part.len() == set.private() + set.public() => {
                let (own, public) = part.split_at(set.private());
                Self::whole(set, own).filter(|own| own.public() == public)
            }
            4 => Self::whole(set, part),
            0x30 => {
                let mut both = Der(part);
                let own = Self::seeded(set, both.read(4)?)?;
                let whole = both.read(4)?;
                both.end()?;
                super::ct_eq(own.bytes(), whole).then_some(own)
            }
            _ => None,
        }
    }
    /// The same to write: both, if the seed is known.
    pub fn der(&self) -> Vec<u8> {
        if matches!(self, Self::Hash(_)) {
            return self.bytes().to_vec();
        }
        let whole = der::value(4, self.bytes());
        match self.seed() {
            Some(seed) => der::sequence(&[&der::value(4, seed), &whole]),
            None => whole,
        }
    }
    pub fn set(&self) -> Set {
        match self {
            Self::Kem(own) => Set::Kem(own.rank()),
            Self::Lattice(own) => Set::Lattice(own.kind()),
            Self::Hash(own) => Set::Hash(own.kind()),
        }
    }
    pub fn seed(&self) -> Option<&[u8]> {
        match self {
            Self::Kem(own) => own.seed().map(|own| &own[..]),
            Self::Lattice(own) => own.seed().map(|own| &own[..]),
            Self::Hash(_) => None,
        }
    }
    pub fn bytes(&self) -> &[u8] {
        match self {
            Self::Kem(own) => own.bytes(),
            Self::Lattice(own) => own.bytes(),
            Self::Hash(own) => own.bytes(),
        }
    }
    pub fn public(&self) -> &[u8] {
        match self {
            Self::Kem(own) => own.public(),
            Self::Lattice(own) => own.public(),
            Self::Hash(own) => own.public(),
        }
    }
    /// Whether the public key is that of the private one, which the other two kinds tell when they
    /// are read.
    pub fn is_good(&self) -> bool {
        match self {
            Self::Hash(own) => own.is_good(),
            _ => true,
        }
    }
    /// None for a message that does not fit what `how` tells of it.
    pub fn sign(&self, message: &[u8], how: &How) -> io::Result<Option<Vec<u8>>> {
        let mut noise = random::<32>()?;
        let size = self.set().noise();
        let mut noise = &mut noise[..size];
        let mut chosen = how.chosen.clone();
        if let Some(own) = &mut chosen {
            if own.len() != size {
                return Ok(None);
            }
            noise = own;
        }
        let own = match self {
            Self::Kem(_) => None,
            Self::Lattice(own) => how.stands_for(own.public(), message).map(|message| {
                if how.settled && how.chosen.is_none() {
                    noise.fill(0);
                }
                let noise = std::array::from_fn(|i| noise[i]);
                own.sign(&message, &noise)
            }),
            Self::Hash(_) if how.short => None,
            Self::Hash(own) => how.front().map(|front| {
                let noise = (!how.settled).then_some(&*noise);
                own.sign(&[&front, message], noise)
            }),
        };
        super::clear_stack();
        Ok(own)
    }
}
/// Whether the owner of a public key made this signature.
pub fn verify(set: Set, public: &[u8], message: &[u8], signature: &[u8], how: &How) -> bool {
    match set {
        Set::Kem(_) => false,
        Set::Lattice(kind) => how
            .stands_for(public, message)
            .is_some_and(|message| mldsa::verify(kind, public, &message, signature)),
        Set::Hash(_) if how.short => false,
        Set::Hash(kind) => how
            .front()
            .is_some_and(|front| slhdsa::verify(kind, public, &[&front, message], signature)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each form of a private key gives the same one, and one that is damaged gives none.
    #[test]
    fn forms() {
        for set in [Set::Kem(2), Set::Kem(4), Set::Lattice(mldsa::Kind::MlDsa65)] {
            assert_eq!(Set::of(set.oid()), Some(set));
            assert_eq!(Set::named(&set.name().to_lowercase()), Some(set));
            let seed = vec![9; set.seed()];
            let own = Own::seeded(set, &seed).unwrap();
            let whole = own.bytes().to_vec();
            assert_eq!(
                [whole.len(), own.public().len()],
                [set.private(), set.public()]
            );
            let pair = der::value(4, &[&whole, own.public()].concat());
            let seeded = [own.der(), seed.clone(), der::value(0x80, &seed)];
            for raw in seeded.iter().chain([&whole, &der::value(4, &whole), &pair]) {
                let other = Own::read(set, raw).unwrap();
                assert_eq!(other.bytes(), whole);
                assert_eq!(other.seed().is_some(), seeded.contains(raw));
                assert!(Own::read(set, &raw[1..]).is_none());
                assert!(Own::read(set, &[&raw[..], &[0]].concat()).is_none());
            }
            for at in (0..whole.len()).step_by(whole.len() / 40) {
                // What ML-KEM answers with for a bad ciphertext stands alone.
                if matches!(set, Set::Kem(_)) && at >= whole.len() - 32 {
                    continue;
                }
                let mut other = whole.clone();
                other[at] ^= 1;
                let both = der::sequence(&[&der::value(4, &seed), &der::value(4, &other)]);
                assert!(Own::read(set, &both).is_none(), "{at}");
                // The key for the random bytes of a signature does too.
                if set.signs() && (32..64).contains(&at) {
                    continue;
                }
                assert!(Own::read(set, &other).is_none(), "{set:?} {at}");
            }
        }
    }
    #[test]
    fn ways_to_sign() {
        for set in [
            Set::Lattice(mldsa::Kind::MlDsa44),
            Set::named("slh-dsa-shake-128f").unwrap(),
        ] {
            let own = Own::seeded(set, &vec![5; set.seed()]).unwrap();
            let usual = How::default();
            let settled = How {
                settled: true,
                ..How::default()
            };
            let named = How {
                context: b"for tests".to_vec(),
                ..How::default()
            };
            let made = |how| own.sign(b"text", how).unwrap();
            let good = |signature: &Option<Vec<u8>>, how| {
                verify(set, own.public(), b"text", signature.as_ref().unwrap(), how)
            };
            let [first, second] = [&usual, &settled].map(made);
            assert_ne!(first, second);
            assert_eq!(second, made(&settled));
            assert!(good(&first, &usual) && good(&second, &usual) && !good(&first, &named));
            assert!(good(&made(&named), &named));
            let long = How {
                context: vec![1; 256],
                ..How::default()
            };
            assert_eq!(made(&long), None);
            assert!(!good(&first, &long));
            let few = How {
                chosen: Some(vec![1; 15]),
                ..How::default()
            };
            assert_eq!(made(&few), None);
        }
    }
}
