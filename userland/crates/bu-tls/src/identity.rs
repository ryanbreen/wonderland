//! A client's certificate and private key (RFC 5280, RFC 5958, RFC 5915, and
//! RFC 8017 appendix A.1.2), and the signature that proves they belong
//! together.
use super::cert::{fitting, leaf_key};
use super::*;
use bu_cipher::{
    pem::blocks,
    private::{Ask, Private, Unread},
    signature::{roomy, Algorithm, Key},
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
        let key = found.keys.first().and_then(|raw| Private::der(raw));
        let key = key.ok_or(Shut::Missing)?;
        let mut chain = found.certificates;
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
        let size: usize = chain.iter().map(Vec::len).sum();
        let own = chain.first().and_then(|raw| leaf_key(raw));
        let own = own.filter(|_| chain.len() <= 12 && size <= 1 << 18);
        let own = own.ok_or(IdentityError::Certificate)?;
        let key = Private::read(key, ask).map_err(|why| match why {
            Unread::Form => IdentityError::Key,
            Unread::Encrypted => IdentityError::Encrypted,
        })?;
        if !key.fits(own) {
            return Err(IdentityError::Mismatch);
        }
        Ok(Self { chain, key })
    }

    /// Whether its key is shorter than what most servers count.
    pub fn weak(&self) -> bool {
        let own = self.chain.first().and_then(|raw| leaf_key(raw));
        own.is_none_or(|own| own.weak())
    }

    /// What a scheme means for this key, or None if the two do not go together.
    fn algorithm(&self, scheme: u16, modern: bool) -> Option<Algorithm> {
        let own = leaf_key(self.chain.first()?)?;
        let algorithm = fitting(scheme, &own, modern)?;
        let fits = match (&self.key, algorithm, own) {
            (_, Algorithm::Pss(bits), Key::Pss(_, _, Some(only))) if bits != only => false,
            (Private::Rsa(key), Algorithm::Pss(bits), _) => roomy(key.bits(), bits),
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
