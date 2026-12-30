//! What proves to a key that the user knows its PIN, without that the PIN goes over the wire
//! (sections 6.5.6 and 6.5.7 of CTAP).
use super::cbor::Value;
use bu_cipher::{aes::Aes, ec, hash, hmac, locked, random};
use std::io;

/// The two ways that keys know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    One = 1,
    Two = 2,
}

/// A point of P-256 as a key of COSE (RFC 9053, section 7.1.1).
pub fn point(point: &[u8], algorithm: i64) -> Value {
    Value::numbered(vec![
        (1, 2.into()),
        (3, algorithm.into()),
        (-1, 1.into()),
        (-2, point[1..33].into()),
        (-3, point[33..65].into()),
    ])
}
/// The uncompressed point of such a key.
pub fn uncompressed(key: &Value) -> Option<Vec<u8>> {
    let half = |at: i64| key.at(at)?.bytes().filter(|own| own.len() == 32);
    let fits = [(1, 2), (-1, 1)];
    let fits = fits
        .iter()
        .all(|(at, own)| key.at(*at).and_then(Value::number) == Some(*own));
    let (x, y) = (half(-2)?, half(-3)?);
    // One that is not on the curve is none: its first half has another second one there.
    let point = ec::Name::P256.whole(&[&[2 + (y[31] & 1)], x].concat())?;
    (fits && point[33..] == *y).then_some(point)
}

/// What this side and the key know, and nobody who listens.
pub struct Shared {
    way: Way,
    mac: Vec<u8>,
    aes: Vec<u8>,
}
impl Drop for Shared {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.mac);
        bu_sys::wipe(&mut self.aes);
    }
}
impl Shared {
    pub fn new(way: Way, own: &dyn ec::Scalar, peer: &[u8]) -> Option<Self> {
        let mut both = own.shared(peer)?;
        let (mac, aes) = match way {
            Way::One => {
                let key = hash(256, &both);
                (key.clone(), key)
            }
            Way::Two => {
                // HKDF (RFC 5869) for one block of 32 bytes.
                let base = hmac(256, &[0; 32], &both);
                let key = |name: &[u8]| hmac(256, &base, &[name, &[1]].concat());
                (key(b"CTAP2 HMAC key"), key(b"CTAP2 AES key"))
            }
        };
        bu_sys::wipe(&mut both);
        Some(Self { way, mac, aes })
    }
    /// Encrypt whole blocks.
    pub fn seal(&self, text: &[u8]) -> io::Result<Vec<u8>> {
        let vector: [u8; 16] = match self.way {
            Way::One => [0; 16],
            Way::Two => random()?,
        };
        let mut out = text.to_vec();
        locked::chain(&self.aes, false, &vector, &mut out);
        Ok(match self.way {
            Way::One => out,
            Way::Two => [&vector[..], &out].concat(),
        })
    }
    pub fn open(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        let (mut before, text) = match self.way {
            Way::One => ([0; 16], sealed),
            Way::Two => {
                let (vector, text) = sealed.split_first_chunk::<16>()?;
                (*vector, text)
            }
        };
        let aes = Aes::new(&self.aes);
        let mut out = text.to_vec();
        let (blocks, rest) = out.as_chunks_mut::<16>();
        for block in blocks {
            let sealed = *block;
            aes.decrypt_blocks(std::slice::from_mut(block));
            block.iter_mut().zip(before).for_each(|(a, b)| *a ^= b);
            before = sealed;
        }
        rest.is_empty().then_some(out)
    }
    #[cfg(any(test, feature = "fixture"))]
    pub fn stamp(&self, text: &[u8]) -> Vec<u8> {
        stamp(self.way, &self.mac, text)
    }
}
/// What shows that whoever has this secret wants this.
pub fn stamp(way: Way, key: &[u8], text: &[u8]) -> Vec<u8> {
    let mut own = hmac(256, key, text);
    if way == Way::One {
        own.truncate(16);
    }
    own
}

/// What a key gives for its PIN. For some commands, and for a short time, it stands for the user.
pub struct Ticket {
    pub(crate) way: Way,
    pub(crate) secret: Vec<u8>,
}
impl Drop for Ticket {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.secret);
    }
}
impl Ticket {
    pub(crate) fn stamp(&self, text: &[u8]) -> Value {
        Value::Bytes(stamp(self.way, &self.secret, text))
    }
}
/// What the key compares: never the PIN itself.
pub fn digest(pin: &[u8]) -> Vec<u8> {
    let mut whole = hash(256, pin);
    bu_sys::wipe(&mut whole[16..]);
    whole.truncate(16);
    whole
}
