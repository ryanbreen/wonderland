//! A client's certificate and private key (RFC 5280, RFC 5958, RFC 5915, and
//! RFC 8017 appendix A.1.2), and the signature that proves they belong
//! together.
use super::cert::{fitting, leaf_key};
use super::pkcs12::Content;
use super::*;
use bu_cipher::{
    pem::blocks,
    private::{Ask, Private, Unread},
    signature::{room, Algorithm, Key},
};

/// What a client answers with when a server asks for its certificate.
pub struct Identity {
    /// The client's own certificate first, then those that lead to its issuer.
    pub(super) chain: Vec<Vec<u8>>,
    key: Private,
}
/// Why a certificate or a key is of no use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentityError {
    Certificate,
    Key,
    /// The key needs a password.
    Encrypted,
    /// The key is not the one in the certificate.
    Mismatch,
}
impl std::fmt::Display for IdentityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Certificate => "no usable certificate",
            Self::Key => "no usable private key",
            Self::Encrypted => "the private key is encrypted",
            Self::Mismatch => "the private key does not belong to the certificate",
        })
    }
}
impl std::error::Error for IdentityError {}

/// All ones for zero, and zero for anything else, without a branch.
fn zeros(byte: u8) -> u8 {
    let wide = std::hint::black_box(u16::from(byte)).wrapping_sub(1);
    (wide >> 8) as u8
}

impl Identity {
    /// Read PEM or DER files. The key can be in the same file as the
    /// certificates.
    pub fn read(certificates: &[u8], key: &[u8]) -> std::result::Result<Self, IdentityError> {
        Self::open(certificates, key, &mut || None)
    }
    /// Read a key and its certificates from a PKCS #12 file (RFC 7292). The
    /// certificate of the key comes first in the chain, and its issuers follow,
    /// each after the one that it signed (RFC 5246 section 7.4.2).
    pub fn package(raw: &[u8], password: &[u8]) -> std::result::Result<Self, Shut> {
        let found = pkcs12::read(raw, password)?;
        let is_key = |own| matches!(own, Content::Key | Content::SealedKey);
        let mut keys = found.having(is_key);
        let key = keys.first().and_then(|raw| Private::der(raw));
        keys.iter_mut().for_each(|raw| bu_sys::wipe(raw));
        let key = key.ok_or(Shut::Missing)?;
        let mut chain = found.having(|own| own == Content::Certificate);
        let fits = |raw: &Vec<u8>| leaf_key(raw).is_some_and(|own| key.fits(own));
        let own = chain.iter().position(fits).ok_or(Shut::Missing)?;
        chain[..=own].rotate_right(1);
        cert::line_up(&mut chain);
        chain.truncate(12);
        Ok(Self { chain, key })
    }
    /// As `read`, and get the password from `ask` if the key has one.
    pub fn open(
        certificates: &[u8],
        key: &[u8],
        ask: Ask,
    ) -> std::result::Result<Self, IdentityError> {
        let chain: Vec<_> = if certificates.first() == Some(&48) {
            vec![certificates.to_vec()]
        } else {
            blocks(certificates)
                .into_iter()
                .filter(|(label, _)| *label == b"CERTIFICATE")
                .filter_map(|(_, raw)| raw)
                .collect()
        };
        let key = || {
            Private::read(key, ask).map_err(|why| match why {
                Unread::Form => IdentityError::Key,
                Unread::Encrypted => IdentityError::Encrypted,
            })
        };
        Self::of(chain, key)
    }
    /// One of a key and its certificates, that of the key first.
    pub fn new(chain: Vec<Vec<u8>>, key: Private) -> std::result::Result<Self, IdentityError> {
        Self::of(chain, || Ok(key))
    }
    fn of(
        chain: Vec<Vec<u8>>,
        key: impl FnOnce() -> std::result::Result<Private, IdentityError>,
    ) -> std::result::Result<Self, IdentityError> {
        let size: usize = chain.iter().map(Vec::len).sum();
        let own = chain.first().and_then(|raw| leaf_key(raw));
        // TLS signs nothing with a key for SM2 here.
        let own = own.filter(|own| !matches!(own, bu_cipher::signature::Key::Sm2(_)));
        let own = own.filter(|_| chain.len() <= 12 && size <= 1 << 18);
        let own = own.ok_or(IdentityError::Certificate)?;
        let key = key()?;
        if !key.fits(own) {
            return Err(IdentityError::Mismatch);
        }
        Ok(Self { chain, key })
    }

    /// The certificate itself, in DER.
    pub fn certificate(&self) -> &[u8] {
        self.chain.first().map_or(&[], Vec::as_slice)
    }
    /// The question about its certificate, if that of the issuer comes with it or is among these.
    pub fn inquiry(&self, others: Option<&crate::Authorities>) -> Option<cert::Inquiry> {
        let others = others.map_or(&[][..], crate::Authorities::named);
        let known = [self.chain.get(1..)?, others].concat();
        cert::Inquiry::new(self.chain.first()?, &known)
    }
    /// Whether its key is shorter than what most servers count.
    pub fn weak(&self) -> bool {
        let own = self.chain.first().and_then(|raw| leaf_key(raw));
        own.is_none_or(|own| own.weak())
    }

    /// What a scheme means for this key, or None if the two do not go together.
    fn algorithm(&self, scheme: u16, modern: bool) -> Option<Algorithm> {
        self.fit(scheme, &leaf_key(self.chain.first()?)?, modern)
    }
    /// The same, with the key of the certificate at hand.
    fn fit(&self, scheme: u16, own: &Key, modern: bool) -> Option<Algorithm> {
        let algorithm = fitting(scheme, own, modern)?;
        let fits = match (&self.key, algorithm) {
            (Private::Rsa(key) | Private::Pss(key, _), Algorithm::Pss(own)) => {
                room(key.bits(), own.hash).is_some_and(|most| own.salt <= most)
            }
            _ => true,
        };
        fits.then_some(algorithm)
    }
    /// The first scheme on the server's list that this key can use.
    pub(super) fn scheme(&self, offered: &[u8], modern: bool) -> Option<u16> {
        offered
            .chunks_exact(2)
            .map(|s| u16::from_be_bytes([s[0], s[1]]))
            .find(|scheme| self.algorithm(*scheme, modern).is_some())
    }

    /// All schemes that this key can use. Those that `fitting` knows are in this range.
    pub(super) fn schemes(&self, modern: bool) -> Vec<u16> {
        let own = self.chain.first().and_then(|raw| leaf_key(raw));
        let fits = |scheme: &u16| own.as_ref().and_then(|own| self.fit(*scheme, own, modern));
        let all = 0x300..0x907;
        all.filter(|scheme| fits(scheme).is_some()).collect()
    }

    /// Read what a client encrypted with this RSA key (RFC 8017 section 7.2.2). A
    /// real server must not tell whether that went well (RFC 5246 section 7.4.7.1).
    #[cfg(any(test, feature = "fixture"))]
    pub(super) fn opened(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        let Private::Rsa(key) = &self.key else {
            return None;
        };
        let text = key.sign(sealed);
        let text = text.strip_prefix(&[0, 2])?;
        let end = text.iter().position(|b| *b == 0).filter(|end| *end >= 8)?;
        Some(text[end + 1..].to_vec())
    }

    /// The secret that a client chose for TLS 1.2 and encrypted with this RSA key, in which the
    /// version that it offered stands. If anything is wrong with it, the secret is another one,
    /// made from RANDOM, so that the handshake fails at its end, and nobody learns from the time
    /// or from an alert what was wrong (RFC 5246 section 7.4.7.1).
    pub(super) fn unsealed(&self, sealed: &[u8], version: u16, random: [u8; 48]) -> [u8; 48] {
        let mut secret = random;
        let Private::Rsa(key) = &self.key else {
            return secret;
        };
        // What the client sent is known to all, and so is whether it can be a number of that size.
        let (modulus, _) = key.public();
        if sealed.len() != modulus.len() || sealed >= modulus {
            return secret;
        }
        let text = key.sign(sealed);
        let (padding, own) = text.split_at(text.len() - 48);
        let (front, zero) = padding.split_at(padding.len() - 1);
        let version = version.to_be_bytes();
        let mut wrong =
            front[0] | front[1] ^ 2 | zero[0] | own[0] ^ version[0] | own[1] ^ version[1];
        for byte in &front[2..] {
            wrong |= zeros(*byte);
        }
        let good = zeros(std::hint::black_box(wrong));
        for (out, own) in secret.iter_mut().zip(own) {
            *out = std::hint::black_box(*out & !good | own & good);
        }
        secret
    }

    /// Whether this key can sign in TLS before 1.2.
    pub(super) fn signs_of_old(&self) -> bool {
        let own = self.chain.first().and_then(|raw| leaf_key(raw));
        own.is_some_and(|own| cert::of_old(&own).is_some())
    }
    /// Sign as TLS before 1.2 does.
    pub(super) fn sign_of_old(&self, message: &[u8]) -> io::Result<Vec<u8>> {
        let own = self.chain.first().and_then(|raw| leaf_key(raw));
        let algorithm = own.and_then(|own| cert::of_old(&own));
        let bad = || invalid("no signature");
        self.key
            .sign(algorithm.ok_or_else(bad)?, message)?
            .ok_or_else(bad)
    }
    /// Sign with a scheme that `scheme` chose.
    pub(super) fn sign(&self, scheme: u16, message: &[u8]) -> io::Result<Vec<u8>> {
        // TLS 1.2 has each of them.
        let algorithm = [false, true]
            .iter()
            .find_map(|modern| self.algorithm(scheme, *modern));
        let bad = || invalid("no signature");
        self.key
            .sign(algorithm.ok_or_else(bad)?, message)?
            .ok_or_else(bad)
    }
}
