//! Public keys and their signatures: Ed25519 (RFC 8709), ECDSA (RFC 5656), and RSA
//! with SHA-2 (RFC 8332). A signature with SHA-1 counts for nothing.
use super::{
    wire::{names, Fields},
    Error, Result,
};
use bu_cipher::{ec, edwards, signature};

/// A kind of host key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    P256,
    P384,
    P521,
    Ed25519,
    Rsa,
}
impl Kind {
    pub const ALL: [Self; 5] = [Self::P256, Self::P384, Self::P521, Self::Ed25519, Self::Rsa];

    /// The kind that the name at the start of a key tells.
    pub fn named(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"ecdsa-sha2-nistp256" => Self::P256,
            b"ecdsa-sha2-nistp384" => Self::P384,
            b"ecdsa-sha2-nistp521" => Self::P521,
            b"ssh-ed25519" => Self::Ed25519,
            b"ssh-rsa" => Self::Rsa,
            _ => return None,
        })
    }
    /// The signatures that a key of this kind can make, as a list of SSH.
    pub fn algorithms(self) -> &'static str {
        match self {
            Self::P256 => "ecdsa-sha2-nistp256",
            Self::P384 => "ecdsa-sha2-nistp384",
            Self::P521 => "ecdsa-sha2-nistp521",
            Self::Ed25519 => "ssh-ed25519",
            Self::Rsa => "rsa-sha2-512,rsa-sha2-256",
        }
    }
    /// The curve of ECDSA, and the bits of its hash (RFC 5656 section 6.2.1).
    pub(crate) fn curve(self) -> Option<(ec::Name, usize)> {
        Some(match self {
            Self::P256 => (ec::Name::P256, 256),
            Self::P384 => (ec::Name::P384, 384),
            Self::P521 => (ec::Name::P521, 512),
            _ => return None,
        })
    }
}
/// The kind of a public key in the form of SSH, or None for one that is unknown
/// here, such as a certificate.
pub fn kind(key: &[u8]) -> Option<Kind> {
    Kind::named(Fields(key).string().ok()?)
}

/// The bits of the modulus of an RSA key, and None for a key of another kind.
pub fn rsa_bits(key: &[u8]) -> Option<usize> {
    let mut fields = Fields(key);
    if Kind::named(fields.string().ok()?)? != Kind::Rsa {
        return None;
    }
    fields.integer().ok()?;
    let n = fields.integer().ok()?;
    Some(8 * n.len() - n.first()?.leading_zeros() as usize)
}

/// Whether a signature of any algorithm for this key is good.
pub fn is_signed(key: &[u8], message: &[u8], signature: &[u8]) -> bool {
    let algorithm = Fields(signature).string();
    algorithm.is_ok_and(|algorithm| check(key, algorithm, message, signature).is_ok())
}
/// Check the signature that a host or a user made with this public key.
pub(crate) fn check(key: &[u8], algorithm: &[u8], message: &[u8], signature: &[u8]) -> Result<()> {
    let kind = kind(key).ok_or(Error::Wrong("a key of an unknown kind"))?;
    let mut signature = Fields(signature);
    // The signature is of the algorithm that both sides agreed on, and of one that
    // the key can make.
    let fits = names(kind.algorithms().as_bytes()).any(|name| name == algorithm);
    if signature.string()? != algorithm || !fits {
        return Err(Error::Wrong("a signature of another algorithm"));
    }
    let mut own = Fields(signature.string()?);
    let mut fields = Fields(key);
    fields.string()?;
    let good = match kind {
        Kind::Ed25519 => {
            let (key, own) = (fields.string()?, own.0);
            key.len() == 32 && own.len() == 64 && edwards::Name::Ed25519.verify(key, message, own)
        }
        Kind::Rsa => {
            let e = fields.integer()?;
            let n = fields.integer()?;
            if e.len() > 4 {
                return Err(Error::Wrong("an RSA key with a large exponent"));
            }
            let e = e.iter().fold(0, |all, b| all << 8 | u64::from(*b));
            let bits = if algorithm.ends_with(b"512") {
                512
            } else {
                256
            };
            // Some leave the zeros in front out.
            let missing = n.len().saturating_sub(own.0.len());
            let own = [&vec![0; missing][..], own.0].concat();
            let algorithm = signature::Algorithm::Pkcs1(bits);
            signature::Key::Rsa(n, e).made(algorithm, message, &own)
        }
        Kind::P256 | Kind::P384 | Kind::P521 => {
            let (curve, bits) = kind.curve().expect("these three have one");
            let name = fields.string()?;
            let point = fields.string()?;
            let (r, s) = (own.integer()?, own.integer()?);
            let digest = bu_cipher::hash(bits, message);
            kind.algorithms().as_bytes().ends_with(name)
                && name.len() == 8
                && curve.verify(point, &digest, r, s)
        }
    };
    if good {
        Ok(())
    } else {
        Err(Error::Unsigned)
    }
}
