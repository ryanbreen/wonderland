//! The key of a message for the owner of a public key: packet 1 (RFC 9580, 5.1; for curves
//! RFC 6637, 7, 8, and 10).
use crate::{
    algorithm::{self, bits, plain, Hash},
    cipher::Cipher,
    decrypt::SessionKey,
    key::PublicKey,
    packet::{tag, written, Bytes},
    private::Holder,
    say::{Failure, Result},
};
use bu_cipher::{aes::Aes, ct_eq, dh, signature, wrap};
use bu_secret::Secret;

/// What such a packet says, and to whom.
#[derive(Debug, PartialEq)]
pub struct Sealed {
    /// The ID of the key that it is for, or zeros where nobody shall know.
    pub id: [u8; 8],
    pub algorithm: u8,
    /// Nothing in a packet that is no good.
    numbers: Vec<Vec<u8>>,
}

fn sum(raw: &[u8]) -> [u8; 2] {
    let own = raw
        .iter()
        .fold(0u16, |sum, b| sum.wrapping_add((*b).into()));
    own.to_be_bytes()
}
/// The key that wraps the one of a message, from what two points share (RFC 6637, 7 and 8).
fn wrapper(key: &PublicKey, shared: &[u8]) -> Option<Aes> {
    let [oid, _, about] = &key.numbers[..] else {
        return None;
    };
    let [1, hash, cipher, ..] = about[..] else {
        return None;
    };
    let (hash, cipher) = (Hash(hash), Cipher(cipher));
    let is_aes = matches!(cipher, Cipher::AES | Cipher::AES192 | Cipher::AES256);
    let size = cipher.key().filter(|_| is_aes)?;
    if hash.size() < 32 || hash.size() < size || key.version != 4 {
        return None;
    }
    let mut own = Secret(hash.of(&[
        &[0, 0, 0, 1],
        shared,
        &[oid.len() as u8],
        oid,
        &[key.algorithm, about.len() as u8],
        about,
        b"Anonymous Sender    ",
        &key.fingerprint,
    ]));
    own.0.truncate(size);
    Some(Aes::new(&own))
}
/// A message with random bytes in front that are never zero (RFC 9580, 12.1.1).
fn padded(text: &[u8], size: usize) -> Result<Option<Secret>> {
    let Some(front) = size.checked_sub(text.len() + 3).filter(|own| *own >= 8) else {
        return Ok(None);
    };
    let mut own = Secret(Vec::with_capacity(size));
    own.0.extend([0, 2]);
    while own.len() < front + 2 {
        let some = bu_cipher::random::<64>()?;
        let left = front + 2 - own.len();
        own.0
            .extend(some.iter().filter(|b| **b != 0).take(left).copied());
    }
    own.0.push(0);
    own.0.extend(text);
    Ok(Some(own))
}

impl Sealed {
    /// The packet of version 3. None for another one, or one without an ID and an algorithm.
    pub fn read(raw: &[u8]) -> Option<Self> {
        let mut own = Bytes(raw);
        if own.byte()? != 3 {
            return None;
        }
        let id = own.take(8)?.try_into().ok()?;
        let algorithm = own.byte()?;
        let count = match algorithm {
            algorithm::RSA | algorithm::RSA_ENCRYPTS | algorithm::ECDH => 1,
            algorithm::ELGAMAL => 2,
            _ => 0,
        };
        let mut numbers = Vec::new();
        for _ in 0..count {
            numbers.extend(own.number().map(|own| own.1.to_vec()));
        }
        if algorithm == algorithm::ECDH {
            let size = own.byte().map(usize::from);
            numbers.extend(size.and_then(|size| own.take(size)).map(<[u8]>::to_vec));
        }
        let whole = count + usize::from(algorithm == algorithm::ECDH);
        if numbers.len() != whole {
            numbers.clear();
        }
        Some(Self {
            id,
            algorithm,
            numbers,
        })
    }
    /// Whether a key does what the packet needs.
    pub fn fits(&self, key: &PublicKey) -> bool {
        let is_rsa = |own| matches!(own, algorithm::RSA | algorithm::RSA_ENCRYPTS);
        self.algorithm == key.algorithm || is_rsa(self.algorithm) && is_rsa(key.algorithm)
    }
    /// The key in it. Every way in which it is not one for this owner looks the same.
    pub fn open(&self, by: &dyn Holder) -> Result<SessionKey> {
        let own = match (self.algorithm, &self.numbers[..]) {
            (algorithm::ECDH, [point, wrapped]) => {
                let own = by.shared(point, wrapped)?;
                let own = own.and_then(|own| wrapper(by.key(), &own));
                own.and_then(|own| wrap::unwrap(&own, wrapped))
                    .and_then(|own| {
                        let mut own = Secret(own);
                        let last = usize::from(*own.last()?);
                        let end = own.len().checked_sub(last).filter(|_| last > 0)?;
                        let right = own[end..].iter().all(|b| usize::from(*b) == last);
                        bu_sys::wipe(&mut own.0[end..]);
                        own.0.truncate(end);
                        right.then_some(own)
                    })
            }
            (_, own) => by.opened(own)?,
        };
        bu_cipher::clear_stack();
        let wrong = || Failure::new("Checksum error", (1 << 24) + 10);
        let own = own.filter(|own| own.len() > 3).ok_or_else(wrong)?;
        let (key, check) = own[1..].split_at(own.len() - 3);
        if !ct_eq(&sum(key), check) {
            return Err(wrong());
        }
        let cipher = Cipher(own[0]);
        match cipher.key() {
            Some(size) if size == key.len() => Ok(SessionKey {
                cipher,
                key: Secret(key.to_vec()),
            }),
            Some(_) => Err(wrong()),
            None if cipher.name() == "?" => Err(wrong()),
            None => {
                let text = format!("the cipher {} is not here", cipher.name());
                Err(Failure::new(text, (2 << 24) + 12))
            }
        }
    }
    /// Write the packet for a key.
    pub fn write(key: &PublicKey, hidden: bool, own: &SessionKey, out: &mut Vec<u8>) -> Result<()> {
        let bad = || Failure::new("Unusable public key", 53);
        let mut text = Secret(Vec::with_capacity(own.key.len() + 11));
        text.0.push(own.cipher.0);
        text.0.extend(&own.key[..]);
        text.0.extend(sum(&own.key));
        let mut body = vec![3];
        body.extend(if hidden { [0; 8] } else { key.id() });
        body.push(key.algorithm);
        let mut number = |own: &[u8]| {
            body.extend((bits(own) as u16).to_be_bytes());
            body.extend(plain(own));
        };
        let public = |at: usize| plain(&key.numbers[at]);
        match key.algorithm {
            algorithm::RSA | algorithm::RSA_ENCRYPTS => {
                let (n, e) = (public(0), public(1));
                let own = padded(&text, n.len())?.filter(|_| signature::sound(n, e));
                number(&dh::public_power(n, &own.ok_or_else(bad)?, e));
            }
            algorithm::ELGAMAL => {
                let (p, g, y) = (public(0), public(1), public(2));
                let sound = (128..=1024).contains(&p.len())
                    && p[p.len() - 1] & 1 == 1
                    && dh::inside(p, g)
                    && dh::inside(p, y);
                let own = padded(&text, p.len())?.filter(|_| sound).ok_or_else(bad)?;
                // More bits than that would not make it stronger than its field does.
                let once = Secret(bu_cipher::random::<64>()?.to_vec());
                number(&dh::power(p, g, &once));
                let shared = Secret(dh::power(p, y, &once));
                number(&dh::product(p, &shared, &own));
            }
            algorithm::ECDH => {
                let curve = key.curve().ok_or_else(bad)?;
                let (point, shared) = curve.once(&key.numbers[1])?.ok_or_else(bad)?;
                let with = wrapper(key, &shared).ok_or_else(bad)?;
                let left = 8 - text.len() % 8;
                text.0.extend(std::iter::repeat_n(left as u8, left));
                number(&point);
                let own = wrap::wrap(&with, &text);
                body.push(own.len() as u8);
                body.extend(own);
            }
            _ => return Err(bad()),
        }
        bu_cipher::clear_stack();
        written(tag::SESSION_KEY, &body, out);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{algorithm::Curve, packet::Packets, private::Make};

    fn body(packet: &[u8]) -> Vec<u8> {
        let from = Box::new(std::io::Cursor::new(packet.to_vec()));
        match Packets::new(from, false).next().unwrap().unwrap().content {
            crate::packet::Content::Bytes(own) => own,
            _ => panic!(),
        }
    }
    #[test]
    fn a_key_goes_to_its_owner_alone() {
        let names = [
            "cv25519",
            "cv448",
            "nistp256",
            "nistp384",
            "nistp521",
            "brainpoolP256r1",
            "brainpoolP384r1",
            "brainpoolP512r1",
        ];
        let curves = names.map(|own| Make::Curve(Curve::named(own).unwrap(), true));
        for make in curves.into_iter().chain([Make::Rsa(1024)]) {
            let [one, two] = [1, 2].map(|at| make.key(at).unwrap());
            for cipher in [2, 7, 8, 9, 13].map(Cipher) {
                let key = SessionKey::random(cipher).unwrap();
                let mut out = Vec::new();
                Sealed::write(&one.key, false, &key, &mut out).unwrap();
                let raw = body(&out);
                let own = Sealed::read(&raw).unwrap();
                assert!(own.id == one.key.id() && own.fits(&one.key));
                let again = own.open(&one).unwrap();
                assert!(again.cipher == cipher && again.key[..] == key.key[..]);
                assert_eq!(own.open(&two).err().unwrap().text, "Checksum error");
            }
        }
    }
    /// Whatever somebody changes in such a packet, it is no key or the same one, and all ways to
    /// be none look alike.
    #[test]
    fn a_damaged_one_is_no_other_key() {
        for make in [
            Make::Curve(Curve::named("cv25519").unwrap(), true),
            Make::Curve(Curve::named("nistp256").unwrap(), true),
            Make::Rsa(1024),
        ] {
            let by = make.key(1).unwrap();
            let key = SessionKey::random(Cipher::AES256).unwrap();
            let mut out = Vec::new();
            Sealed::write(&by.key, true, &key, &mut out).unwrap();
            let raw = body(&out);
            assert_eq!(raw[1..9], [0; 8]);
            for at in 10..raw.len() {
                let mut bad = raw.clone();
                bad[at] ^= 1 << (at % 8);
                let Some(own) = Sealed::read(&bad) else {
                    continue;
                };
                match own.open(&by) {
                    Ok(own) => assert!(own.key[..] == key.key[..]),
                    Err(e) => assert_eq!(e.text, "Checksum error"),
                }
                let short = Sealed::read(&raw[..at]).unwrap();
                assert_eq!(short.open(&by).err().unwrap().text, "Checksum error");
            }
        }
    }
}
