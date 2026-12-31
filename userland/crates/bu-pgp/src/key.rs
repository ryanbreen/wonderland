//! Public keys (RFC 9580, 5.5.2 and 5.5.4; RFC 6637, 9). Of a private key only the public part
//! is kept.
use crate::{
    algorithm::{self, bits, Curve, Hash},
    packet::{tag, Bytes},
};

#[derive(Clone, Debug, PartialEq)]
pub struct PublicKey {
    pub version: u8,
    pub created: u32,
    /// How many days a key of version 3 lives, 0 for ever.
    pub days: u16,
    pub algorithm: u8,
    /// The numbers, for a curve its object identifier first. Without a known algorithm, all of
    /// them in one.
    pub numbers: Vec<Vec<u8>>,
    /// The bits of each as the packet has them.
    pub bits: Vec<usize>,
    /// The bytes that belong to it in the packet.
    pub body: Vec<u8>,
    pub fingerprint: Vec<u8>,
}
/// Why a packet has no key or signature, in the words after its number.
pub type Reason = String;

impl PublicKey {
    /// The key at the front of a packet, and what comes behind it.
    pub fn read(raw: &[u8]) -> Result<(Self, &[u8]), Reason> {
        let short = || String::from("too short");
        let mut own = Bytes(raw);
        let version = own.byte().ok_or_else(short)?;
        if !(2..=5).contains(&version) {
            return Err(format!("with unknown version {version}"));
        }
        if raw.len() < 11 {
            return Err(short());
        }
        let created = own.word().ok_or_else(short)?;
        let days = match version {
            2 | 3 => own.short().ok_or_else(short)?,
            _ => 0,
        };
        let algorithm = own.byte().ok_or_else(short)?;
        if version == 5 {
            // The size of what follows, which its numbers tell as well.
            let size = own.word().ok_or_else(short)? as usize;
            let rest = own.0;
            if size > rest.len() {
                return Err(short());
            }
        }
        let (mut numbers, mut told) = (Vec::new(), Vec::new());
        let count = algorithm::counts(algorithm).map_or(0, |own| own.0);
        for at in 0..count {
            let curve = matches!(
                algorithm,
                algorithm::ECDH | algorithm::ECDSA | algorithm::EDDSA
            );
            let (size, number) = if curve && at != 1 {
                let size = usize::from(own.byte().ok_or_else(short)?);
                ((size + 1) * 8, own.take(size).ok_or_else(short)?)
            } else {
                own.number().ok_or_else(short)?
            };
            numbers.push(number.to_vec());
            told.push(size);
        }
        if count == 0 {
            numbers.push(own.0.to_vec());
            told.push(own.0.len() * 8);
            own.0 = &[];
        }
        let body = raw[..raw.len() - own.0.len()].to_vec();
        let mut key = Self {
            version,
            created,
            days,
            algorithm,
            numbers,
            bits: told,
            body,
            fingerprint: Vec::new(),
        };
        key.fingerprint = match version {
            2 | 3 => {
                let all = key.numbers.iter().map(|own| &own[..]);
                Hash::MD5.of(&all.collect::<Vec<_>>())
            }
            5 => Hash::SHA256.of(&[&key.hashed()]),
            _ => Hash::SHA1.of(&[&key.hashed()]),
        };
        Ok((key, own.0))
    }
    /// The bytes that stand for the key in a digest.
    pub fn hashed(&self) -> Vec<u8> {
        let size = self.body.len();
        let mut own = match self.version {
            5 => [&[0x9a][..], &(size as u32).to_be_bytes()].concat(),
            _ => [&[0x99][..], &(size as u16).to_be_bytes()].concat(),
        };
        own.extend(&self.body);
        own
    }
    pub fn id(&self) -> [u8; 8] {
        let own = match self.version {
            2 | 3 => {
                let n = &self.numbers[0];
                let end = &n[n.len().saturating_sub(8)..];
                return std::array::from_fn(|at| {
                    (at + end.len()).checked_sub(8).map_or(0, |at| end[at])
                });
            }
            5 => &self.fingerprint[..8],
            _ => &self.fingerprint[self.fingerprint.len() - 8..],
        };
        std::array::from_fn(|at| own[at])
    }
    pub fn long_id(&self) -> String {
        crate::say::hex(&self.id())
    }
    pub fn hex(&self) -> String {
        crate::say::hex(&self.fingerprint)
    }
    /// The form that ssh has for it (RFC 4253, 6.6, RFC 5656, 3.1, and RFC 8709, 4), if it has one.
    pub fn ssh(&self) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let mut put = |own: &[u8]| {
            out.extend((own.len() as u32).to_be_bytes());
            out.extend(own);
        };
        match self.algorithm {
            algorithm::RSA | algorithm::RSA_SIGNS => {
                put(b"ssh-rsa");
                for own in [&self.numbers[1], &self.numbers[0]] {
                    let from = own.iter().take_while(|b| **b == 0).count();
                    let own = &own[from..];
                    // A number whose first bit is set would be a negative one.
                    let sign = own.first().is_some_and(|b| *b >= 0x80);
                    put(&[&[0][..usize::from(sign)], own].concat());
                }
            }
            algorithm::EDDSA if self.curve()?.bits == 255 => {
                put(b"ssh-ed25519");
                let own = &self.numbers[1];
                put(own.strip_prefix(b"\x40").unwrap_or(own));
            }
            algorithm::ECDSA => {
                let own = self.curve()?.name;
                if !own.starts_with("nistp") {
                    return None;
                }
                put(format!("ecdsa-sha2-{own}").as_bytes());
                put(own.as_bytes());
                put(&self.numbers[1]);
            }
            _ => return None,
        }
        Some(out)
    }
    pub fn curve(&self) -> Option<&'static Curve> {
        let own = matches!(
            self.algorithm,
            algorithm::ECDH | algorithm::ECDSA | algorithm::EDDSA
        );
        own.then(|| Curve::of(&self.numbers[0])).flatten()
    }
    pub fn size(&self) -> usize {
        match self.algorithm {
            algorithm::ECDH | algorithm::ECDSA | algorithm::EDDSA => {
                self.curve().map_or(0, |own| own.bits)
            }
            _ if algorithm::counts(self.algorithm).is_none() => 0,
            _ => bits(&self.numbers[0]),
        }
    }
    /// The algorithm with its size, or the name of the curve.
    pub fn kind(&self) -> String {
        let name = match self.algorithm {
            algorithm::RSA | algorithm::RSA_ENCRYPTS | algorithm::RSA_SIGNS => "rsa",
            algorithm::ELGAMAL => "elg",
            algorithm::ELGAMAL_OLD => "xxx",
            algorithm::DSA => "dsa",
            algorithm::ECDH | algorithm::ECDSA | algorithm::EDDSA => {
                return match self.curve() {
                    Some(own) => own.name.into(),
                    None => "E_error".into(),
                }
            }
            own => return format!("unknown_{own}"),
        };
        format!("{name}{}", self.size())
    }
    pub fn keygrip(&self) -> Option<Vec<u8>> {
        algorithm::keygrip(self.algorithm, &self.numbers)
    }
    /// Whether the key fits what the German office for security asks of one, which a listing
    /// tells for whoever has to know.
    pub fn is_compliant(&self) -> bool {
        match self.algorithm {
            algorithm::RSA | algorithm::RSA_ENCRYPTS | algorithm::RSA_SIGNS => {
                matches!(self.size(), 2048 | 3072 | 4096)
            }
            algorithm::DSA => matches!(self.size(), 2048 | 3072) && bits(&self.numbers[1]) == 256,
            _ => self
                .curve()
                .is_some_and(|own| own.name.starts_with("brainpool")),
        }
    }
    /// The packet of this key, `primary` or not.
    pub fn write(&self, primary: bool, out: &mut Vec<u8>) {
        let tag = match primary {
            true => tag::PUBLIC_KEY,
            false => tag::PUBLIC_SUBKEY,
        };
        crate::packet::written(tag, &self.body, out);
    }
}
