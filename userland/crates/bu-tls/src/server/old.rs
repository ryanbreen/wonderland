//! What TLS 1.1 (RFC 4346) and 1.0 (RFC 2246) have of their own at a server that names them: no
//! list of signature schemes, since the key alone says how somebody signs.
use super::*;

/// The version that goes on: the newest one of the site that the client has too. Over datagrams
/// that is TLS 1.2 or none.
pub(super) fn version(site: &Site, asked: &Asked, is_datagram: bool) -> Option<Version> {
    if is_datagram {
        let has = match asked.versions {
            Some(versions) => versions.has(u16::from_be_bytes(DATAGRAMS)),
            None => asked.version >= 0x0303,
        };
        return (has && site.has(Version::Tls12)).then_some(Version::Tls12);
    }
    let fits = |version: &Version| {
        let code = 0x300 | u16::from(version.minor());
        match asked.versions {
            // The list counts alone (RFC 8446 section 4.2.1).
            Some(versions) if *version == Version::Tls13 => versions.has(0x304),
            Some(versions) => versions.has(code),
            None => *version != Version::Tls13 && code <= asked.version,
        }
    };
    site.versions.iter().copied().filter(fits).max()
}

/// The bits that stand for a version in the state of a session.
pub(super) fn mark(version: Version) -> u8 {
    match version {
        Version::Tls13 => 1,
        Version::Tls12 => 0,
        Version::Tls11 => 4,
        Version::Tls10 => 8,
    }
}
pub(super) fn marked(byte: u8) -> Version {
    match byte & 13 {
        0 => Version::Tls12,
        4 => Version::Tls11,
        8 => Version::Tls10,
        _ => Version::Tls13,
    }
}

impl Site {
    /// The certificate for a suite whose key is on a curve that the client has, or is one of RSA.
    pub(super) fn old_signer(&self, curved: bool, has: impl Fn(u16) -> bool) -> Option<Signer> {
        let mut all = self.identities.iter().zip(&self.kinds);
        let place = all.position(|((own, _), kind)| {
            own.signs_of_old()
                && curved == cert::rsa_key(&own.chain).is_none()
                && kind.group.is_none_or(&has)
        });
        place.map(|place| Signer { place, scheme: 0 })
    }
}

/// Check that a client has the key of its certificate, which signs this text.
pub(super) fn proven(chain: &[Vec<u8>], mut body: &[u8], text: &[u8]) -> Result<(), Failure> {
    let signature = vector(&mut body, 2)?;
    ensure(body.is_empty())?;
    let curved = cert::rsa_key(chain).is_none();
    cert::proven_of_old(chain, curved, text, signature).map_err(|_| Failure(51, "bad signature"))
}
