//! DHKEM (RFC 9180 section 4.1): a secret that whoever has a private key of a curve can find again
//! from one public key more.
use super::{
    ec, hmac, joined,
    private::Private,
    random,
    x25519::{x25519, x25519_basepoint},
    x448,
};
use std::io;

/// The curves of section 7.1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Curve(ec::Name),
    X25519,
    X448,
}
/// Bytes that no copy stays of.
struct Hidden(Vec<u8>);
impl Drop for Hidden {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.0);
    }
}
impl Group {
    /// The number of the KEM, the bits of its hash, and the bytes of a private key.
    fn sizes(self) -> Option<(u8, usize, usize)> {
        Some(match self {
            Self::Curve(ec::Name::P256) => (0x10, 256, 32),
            Self::Curve(ec::Name::P384) => (0x11, 384, 48),
            Self::Curve(ec::Name::P521) => (0x12, 512, 66),
            Self::X25519 => (0x20, 256, 32),
            Self::X448 => (0x21, 512, 56),
            Self::Curve(_) => return None,
        })
    }
    /// Whether there is a KEM with this curve.
    pub fn is_known(self) -> bool {
        self.sizes().is_some()
    }
    /// The bytes that the pair of `encap` can be made from have at least this size.
    pub fn size(self) -> usize {
        self.sizes().map_or(0, |own| own.2)
    }
    fn extract(self, label: &[u8], own: &[u8]) -> Option<Hidden> {
        let (id, bits, _) = self.sizes()?;
        let whole = Hidden(joined(&[b"HPKE-v1KEM", &[0, id], label, own]));
        Some(Hidden(hmac(bits, &[], &whole.0)))
    }
    /// HKDF-Expand of RFC 5869 section 2.3.
    fn expand(self, key: &Hidden, label: &[u8], info: &[u8], size: usize) -> Option<Hidden> {
        let (id, bits, _) = self.sizes()?;
        let front = [0, size as u8];
        let info = joined(&[&front, b"HPKE-v1KEM", &[0, id], label, info]);
        let mut out = Hidden(Vec::with_capacity(size + bits / 8));
        let mut last = Hidden(Vec::new());
        for count in 1.. {
            last = Hidden(hmac(bits, &key.0, &joined(&[&last.0, &info, &[count]])));
            out.0.extend(&last.0);
            if out.0.len() >= size {
                break;
            }
        }
        bu_sys::wipe(&mut out.0[size..]);
        out.0.truncate(size);
        Some(out)
    }
    /// The pair of section 7.1.3.
    fn pair(self, seed: &[u8]) -> Option<Private> {
        let (_, _, size) = self.sizes()?;
        let key = self.extract(b"dkp_prk", seed)?;
        let Self::Curve(name) = self else {
            let own = self.expand(&key, b"sk", &[], size)?;
            return Some(match self {
                Self::X448 => Private::Longer(own.0[..].try_into().ok()?),
                _ => Private::Exchange(own.0[..].try_into().ok()?),
            });
        };
        (0..=255).find_map(|count| {
            let mut own = self.expand(&key, b"candidate", &[count], size)?;
            if name == ec::Name::P521 {
                own.0[0] &= 1;
            }
            Some(Private::Curve(name, name.key(&own.0)?))
        })
    }
    fn secret(self, shared: &Hidden, sealed: &[u8], public: &[u8]) -> Option<Vec<u8>> {
        // Points of a small order have nothing but zeros in common (section 7.1.4).
        shared.0.iter().any(|b| *b != 0).then_some(())?;
        let key = self.extract(b"eae_prk", &shared.0)?;
        let context = [sealed, public].concat();
        let size = self.sizes()?.1 / 8;
        let mut own = self.expand(&key, b"shared_secret", &context, size)?;
        Some(std::mem::take(&mut own.0))
    }
    /// The public key of a pair that is made here, and the secret for the owner of `public`. The
    /// pair comes from `chosen`, or from random bytes without it. None for a key that is none.
    pub fn encap(self, public: &[u8], chosen: Option<&[u8]>) -> io::Result<Option<[Vec<u8>; 2]>> {
        let mut seed = random::<66>()?;
        let own = chosen.unwrap_or(&seed[..self.size()]);
        let own = self.pair(own).and_then(|own| {
            let (sealed, shared) = (public_of(&own)?, shared(&own, public)?);
            let secret = self.secret(&shared, &sealed, public)?;
            Some([sealed, secret])
        });
        bu_sys::wipe(&mut seed);
        super::clear_stack();
        Ok(own)
    }
}
/// The secret that `encap` made with this public key.
pub fn decap(key: &Private, sealed: &[u8]) -> Option<Vec<u8>> {
    let group = match key {
        Private::Curve(name, _) => Group::Curve(*name),
        Private::Exchange(_) => Group::X25519,
        Private::Longer(_) => Group::X448,
        _ => return None,
    };
    let own = shared(key, sealed).and_then(|own| group.secret(&own, sealed, &public_of(key)?));
    super::clear_stack();
    own
}
fn public_of(key: &Private) -> Option<Vec<u8>> {
    match key {
        Private::Curve(_, own) => Some(own.public()),
        Private::Exchange(own) => Some(x25519_basepoint(own).to_vec()),
        Private::Longer(own) => Some(x448::base(own).to_vec()),
        _ => None,
    }
}
/// Only the whole form of a point counts.
fn shared(key: &Private, public: &[u8]) -> Option<Hidden> {
    let own = match key {
        Private::Curve(_, own) => own.shared(public)?,
        Private::Exchange(own) => x25519(own, public.try_into().ok()?).to_vec(),
        Private::Longer(own) => x448::x448(own, public.try_into().ok()?).to_vec(),
        _ => return None,
    };
    Some(Hidden(own))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bytes;

    /// The base cases of RFC 9180 appendices A.1, A.3, and A.6.
    #[test]
    fn vectors() {
        let text = include_str!("../tests/data/dhkem.txt");
        let groups = [
            Group::X25519,
            Group::Curve(ec::Name::P256),
            Group::Curve(ec::Name::P521),
        ];
        for (group, part) in groups.into_iter().zip(text.split("\n\n")) {
            let part: Vec<_> = part.lines().map(bytes).collect();
            let [ephemeral, own, public, sealed, secret] = &part[..] else {
                panic!("a line is missing");
            };
            let made = group.encap(public, Some(ephemeral)).unwrap().unwrap();
            assert_eq!(made, [sealed.clone(), secret.clone()]);
            let key = group.pair(own).unwrap();
            assert_eq!(&public_of(&key).unwrap(), public);
            assert_eq!(decap(&key, sealed).as_ref(), Some(secret));
            assert!(decap(&key, &sealed[1..]).is_none() && decap(&key, &[]).is_none());
            assert!(decap(&key, &vec![0; sealed.len()]).is_none());
        }
        // Without vectors there, both sides agree.
        for group in [Group::X448, Group::Curve(ec::Name::P384)] {
            let key = group.pair(&[7; 66]).unwrap();
            let public = public_of(&key).unwrap();
            let [sealed, secret] = group.encap(&public, None).unwrap().unwrap();
            assert_eq!(decap(&key, &sealed), Some(secret));
        }
        assert!(!Group::Curve(ec::Name::Brainpool256).is_known());
    }
}
