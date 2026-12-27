//! The key exchanges: X25519 (RFC 8731), ECDH (RFC 5656), X25519 together with ML-KEM (RFC 10042)
//! or with Streamlined NTRU Prime (draft-ietf-sshm-ntruprime-ssh), and for older servers
//! Diffie-Hellman in a group of theirs (RFC 4419) or in a fixed one (RFC 8268 and RFC 4253), and
//! the keys that come out of them.
use super::{
    wire::{Fields, Put},
    Error, Result,
};
use bu_cipher::{ct_eq, dh, ec, hash, mlkem, random, sntrup, x25519};

/// Those that a program offers when its user has no say in it.
pub const EXCHANGES: [&str; 8] = [
    "mlkem768x25519-sha256",
    "curve25519-sha256",
    "curve25519-sha256@libssh.org",
    "ecdh-sha2-nistp256",
    "ecdh-sha2-nistp384",
    "ecdh-sha2-nistp521",
    "diffie-hellman-group-exchange-sha256",
    "diffie-hellman-group14-sha256",
];
/// Whether the server chooses the group of this exchange.
pub(crate) fn theirs(name: &str) -> bool {
    name.starts_with("diffie-hellman-group-exchange")
}
/// The least, the best, and the largest size of such a group in bits. The best one is what
/// NIST SP 800-57 part 1 has for keys of 128 bits.
pub(crate) const SIZES: [u32; 3] = [2048, 3072, 8192];
/// The bits of the hash of an exchange.
pub(crate) fn bits(name: &str) -> usize {
    match name {
        "ecdh-sha2-nistp384" => 384,
        "ecdh-sha2-nistp521" => 512,
        _ if name.contains("sha512") => 512,
        _ if name.ends_with("sha1") => 160,
        _ => 256,
    }
}
/// The fixed group of an exchange. That of the name "group1" is the second one of RFC 2409.
fn group(name: &str) -> Option<u32> {
    let number = name.strip_prefix("diffie-hellman-group")?.split('-').next();
    Some(match number? {
        "1" => 2,
        "16" => 16,
        "18" => 18,
        _ => 14,
    })
}
fn curve(name: &str) -> Option<ec::Name> {
    Some(match name {
        "ecdh-sha2-nistp256" => ec::Name::P256,
        "ecdh-sha2-nistp384" => ec::Name::P384,
        "ecdh-sha2-nistp521" => ec::Name::P521,
        _ => return None,
    })
}

/// Our half of an exchange.
pub(crate) enum Secret {
    X25519([u8; 32]),
    Curve(Box<dyn ec::Scalar>),
    Hybrid(Box<dyn Kem>, [u8; 32]),
    Group(dh::Secret),
}
/// The half of a hybrid exchange that is safe from a quantum computer.
pub(crate) trait Kem: Send {
    /// The bits of the hash that joins both secrets.
    fn bits(&self) -> usize;
    fn public(&self) -> &[u8];
    /// The bytes of a ciphertext.
    fn size(&self) -> usize;
    fn open(&self, sealed: &[u8]) -> Option<[u8; 32]>;
}
impl Kem for mlkem::Private {
    fn bits(&self) -> usize {
        256
    }
    fn public(&self) -> &[u8] {
        self.public()
    }
    fn size(&self) -> usize {
        self.size()
    }
    fn open(&self, sealed: &[u8]) -> Option<[u8; 32]> {
        self.open(sealed)
    }
}
impl Kem for sntrup::Private {
    fn bits(&self) -> usize {
        512
    }
    fn public(&self) -> &[u8] {
        self.public()
    }
    fn size(&self) -> usize {
        sntrup::SEALED
    }
    fn open(&self, sealed: &[u8]) -> Option<[u8; 32]> {
        self.open(sealed)
    }
}
/// What X25519 makes of both halves, which is 0 for a bad one (RFC 8731 section 3).
fn joined(own: &[u8; 32], peer: &[u8]) -> Result<[u8; 32]> {
    const BAD: Error = Error::Wrong("a bad half of a key exchange");
    let shared = x25519::x25519(own, peer.try_into().map_err(|_| BAD)?);
    if ct_eq(&shared, &[0; 32]) {
        return Err(BAD);
    }
    Ok(shared)
}
/// The secret as a number, which is how the hashes take it.
fn number(digits: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.integer(digits);
    out
}
/// The secret of an exchange that has two (RFC 10042 section 2.4).
fn both(bits: usize, one: &[u8], two: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.string(&hash(bits, &[one, two].concat()));
    out
}
impl Secret {
    pub(crate) fn new(name: &str) -> Result<Self> {
        if let Some(curve) = curve(name) {
            return Ok(Self::Curve(curve.secret(&random()?)));
        }
        if let Some(group) = group(name) {
            return Ok(Self::Group(dh::Secret::numbered(group)?));
        }
        Ok(if name.starts_with("mlkem") {
            Self::Hybrid(Box::new(mlkem::Private::new(3, &random()?)), random()?)
        } else if name.starts_with("sntrup") {
            Self::Hybrid(Box::new(sntrup::Private::new()?), random()?)
        } else {
            Self::X25519(random()?)
        })
    }
    /// In a group of the server, whose size is one of those that it was asked for.
    pub(crate) fn within(modulus: &[u8], base: &[u8]) -> Result<Self> {
        let fits = (SIZES[0]..=SIZES[2]).contains(&(8 * modulus.len() as u32));
        let own = fits.then(|| dh::Secret::new(modulus, base)).transpose()?;
        let own = own.flatten().map(Self::Group);
        own.ok_or(Error::Wrong("a bad group for a key exchange"))
    }
    /// What the other side has to know.
    pub(crate) fn public(&self) -> Vec<u8> {
        match self {
            Self::X25519(own) => x25519::x25519_basepoint(own).to_vec(),
            Self::Curve(own) => own.public(),
            Self::Hybrid(kem, own) => [kem.public(), &x25519::x25519_basepoint(own)].concat(),
            // It goes out as a number.
            Self::Group(own) => number(&own.public()).split_off(4),
        }
    }
    /// The secret that both share, in the form that goes into the hashes.
    pub(crate) fn shared(&self, reply: &[u8]) -> Result<Vec<u8>> {
        const BAD: Error = Error::Wrong("a bad half of a key exchange");
        Ok(match self {
            Self::X25519(own) => number(&joined(own, reply)?),
            Self::Curve(own) => number(&own.shared(reply).ok_or(BAD)?),
            Self::Hybrid(kem, own) => {
                let halves = reply.split_at_checked(kem.size());
                let (sealed, peer) = halves.ok_or(BAD)?;
                let classic = joined(own, peer)?;
                both(kem.bits(), &kem.open(sealed).ok_or(BAD)?, &classic)
            }
            // A number with this bit first is below zero.
            Self::Group(_) if reply.first().is_none_or(|first| *first > 127) => return Err(BAD),
            Self::Group(own) => number(&own.shared(reply).ok_or(BAD)?),
        })
    }
}
/// What a server answers, and the secret.
pub(crate) fn answer(name: &str, half: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
    let prime = name.starts_with("sntrup");
    if !prime && !name.starts_with("mlkem") {
        let own = Secret::new(name)?;
        return Ok((own.public(), own.shared(half)?));
    }
    const BAD: Error = Error::Wrong("a bad half of a key exchange");
    let halves = half.len().checked_sub(32).ok_or(BAD)?;
    let (kem, peer) = half.split_at(halves);
    let sealed = match prime {
        true => sntrup::seal(kem)?,
        false => mlkem::seal(3, kem, &random()?),
    };
    let (secret, sealed) = sealed.ok_or(BAD)?;
    let own = random()?;
    let shared = both(bits(name), &secret, &joined(&own, peer)?);
    Ok((
        [&sealed[..], &x25519::x25519_basepoint(&own)].concat(),
        shared,
    ))
}

/// What a session has in common from an exchange.
pub(crate) struct Common<'a> {
    pub(crate) bits: usize,
    pub(crate) shared: &'a [u8],
    pub(crate) hash: &'a [u8],
    pub(crate) session: &'a [u8],
}
impl Common<'_> {
    /// The bytes for a letter (RFC 4253 section 7.2).
    pub(crate) fn key(&self, letter: u8, size: usize) -> Vec<u8> {
        let start = [self.shared, self.hash].concat();
        let mut out = hash(self.bits, &[&start[..], &[letter], self.session].concat());
        while out.len() < size {
            out.extend(hash(self.bits, &[&start[..], &out].concat()));
        }
        out.truncate(size);
        out
    }
}

/// The lists of an SSH_MSG_KEXINIT (section 7.1).
pub(crate) struct Lists<'a> {
    pub(crate) lists: [&'a [u8]; 10],
    /// Whether a guess at the first message follows.
    pub(crate) guess: bool,
}
impl<'a> Lists<'a> {
    pub(crate) fn read(message: &'a [u8]) -> Result<Self> {
        let mut fields = Fields(message);
        fields.take(17)?;
        let mut lists = [&[][..]; 10];
        for list in &mut lists {
            *list = fields.string()?;
        }
        Ok(Self {
            lists,
            guess: fields.flag()?,
        })
    }
}
