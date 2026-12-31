//! Public keys and their signatures: Ed25519 (RFC 8709), ECDSA (RFC 5656), and RSA
//! with SHA-2 (RFC 8332). One with SHA-1 (RFC 4253) counts only where a caller names it. Those of
//! security keys have the hashes of the application and of the message in what they sign, as in
//! WebAuthn (section 6.3.3), with a byte of flags and a count between them.
use super::{wire::Fields, Error, Result};
use bu_cipher::{ec, edwards, signature};

/// A kind of host key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    P256,
    P384,
    P521,
    Ed25519,
    Rsa,
    /// Those that a security key has.
    SkEd25519,
    SkP256,
}
impl Kind {
    pub const ALL: [Self; 7] = [
        Self::P256,
        Self::P384,
        Self::P521,
        Self::Ed25519,
        Self::Rsa,
        Self::SkEd25519,
        Self::SkP256,
    ];

    /// The kind that the name at the start of a key tells.
    pub fn named(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"ecdsa-sha2-nistp256" => Self::P256,
            b"ecdsa-sha2-nistp384" => Self::P384,
            b"ecdsa-sha2-nistp521" => Self::P521,
            b"ssh-ed25519" => Self::Ed25519,
            b"ssh-rsa" => Self::Rsa,
            b"sk-ssh-ed25519@openssh.com" => Self::SkEd25519,
            b"sk-ecdsa-sha2-nistp256@openssh.com" => Self::SkP256,
            _ => return None,
        })
    }
    /// The signatures that a key of this kind can make, as a list of SSH, but for the one that
    /// others can forge.
    pub fn algorithms(self) -> &'static str {
        match self {
            Self::P256 => "ecdsa-sha2-nistp256",
            Self::P384 => "ecdsa-sha2-nistp384",
            Self::P521 => "ecdsa-sha2-nistp521",
            Self::Ed25519 => "ssh-ed25519",
            Self::Rsa => "rsa-sha2-512,rsa-sha2-256",
            Self::SkEd25519 => "sk-ssh-ed25519@openssh.com",
            Self::SkP256 => "sk-ecdsa-sha2-nistp256@openssh.com",
        }
    }
    /// All of them, the best first.
    pub fn signatures(self) -> &'static [&'static str] {
        match self {
            Self::P256 => &["ecdsa-sha2-nistp256"],
            Self::P384 => &["ecdsa-sha2-nistp384"],
            Self::P521 => &["ecdsa-sha2-nistp521"],
            Self::Ed25519 => &["ssh-ed25519"],
            Self::Rsa => &["rsa-sha2-512", "rsa-sha2-256", "ssh-rsa"],
            Self::SkEd25519 => &["sk-ssh-ed25519@openssh.com"],
            Self::SkP256 => &["sk-ecdsa-sha2-nistp256@openssh.com"],
        }
    }
    /// Whether a security key has the private half.
    pub fn is_hard(self) -> bool {
        matches!(self, Self::SkEd25519 | Self::SkP256)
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

/// The bits of the hash in a signature with RSA.
pub(crate) fn rsa_hash(algorithm: &[u8]) -> usize {
    match algorithm {
        b"rsa-sha2-512" => 512,
        b"rsa-sha2-256" => 256,
        _ => 160,
    }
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

/// What a signature proves beside that the key made it: that somebody touched the security key, and
/// that it knew who that was. A key without one proves neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Proof {
    pub touched: bool,
    pub verified: bool,
}
/// Whether a signature of any algorithm for this key is good, but for the one with SHA-1. One of a
/// security key is good without a touch, too: whoever wants one asks `serve::signed`.
pub fn is_signed(key: &[u8], message: &[u8], signature: &[u8]) -> bool {
    let algorithm = Fields(signature).string().unwrap_or_default();
    algorithm != b"ssh-rsa" && is_signed_by(key, algorithm, message, signature)
}
/// Whether a signature is good and of this algorithm, which is the caller's to allow.
pub fn is_signed_by(key: &[u8], algorithm: &[u8], message: &[u8], signature: &[u8]) -> bool {
    check(key, algorithm, message, signature).is_ok()
}
/// Check the signature that a host or a user made with this public key. A security key says more
/// about it.
pub(crate) fn check(
    key: &[u8],
    algorithm: &[u8],
    message: &[u8],
    signature: &[u8],
) -> Result<Option<Proof>> {
    let kind = kind(key).ok_or(Error::Wrong("a key of an unknown kind"))?;
    if !super::key::is_whole(key) {
        return Err(Error::Wrong("a key that is not in its one form"));
    }
    let mut signature = Fields(signature);
    // The signature is of the algorithm that both sides agreed on, and of one that
    // the key can make.
    let fits = kind
        .signatures()
        .iter()
        .any(|name| name.as_bytes() == algorithm);
    if signature.string()? != algorithm || !fits {
        return Err(Error::Wrong("a signature of another algorithm"));
    }
    let mut own = Fields(signature.string()?);
    let mut fields = Fields(key);
    fields.string()?;
    let mut proof = None;
    let good = match kind {
        Kind::SkEd25519 | Kind::SkP256 => {
            let more = signature.take(5)?;
            if !signature.0.is_empty() {
                return Err(Error::Wrong("a signature with more behind it"));
            }
            proof = Some(Proof {
                touched: more[0] & super::hard::TOUCH != 0,
                verified: more[0] & super::hard::VERIFY != 0,
            });
            let mut half = fields.string()?;
            if kind == Kind::SkP256 {
                half = fields.string()?;
            }
            let digest = |text: &[u8]| bu_cipher::hash(256, text);
            let told = [&digest(fields.string()?), more, &digest(message)].concat();
            match kind {
                Kind::SkP256 => {
                    let (r, s) = (own.integer()?, own.integer()?);
                    own.0.is_empty() && ec::Name::P256.verify(half, &digest(&told), r, s)
                }
                _ => own.0.len() == 64 && edwards::Name::Ed25519.verify(half, &told, own.0),
            }
        }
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
            let bits = rsa_hash(algorithm);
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
        Ok(proof)
    } else {
        Err(Error::Unsigned)
    }
}
