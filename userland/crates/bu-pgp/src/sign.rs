//! New signatures of version 4 (RFC 9580, 5.2.3), over keys, names, and messages.
use crate::{
    algorithm::{self, bits, plain, Hash},
    key::PublicKey,
    private::Holder,
    say::{Failure, Result},
    signature::{sub, Signature},
};

/// The hash that a key signs with if nobody asks for another one: one that is as strong as the
/// key, and that has room in it.
pub fn usual(key: &PublicKey) -> Hash {
    let size = match key.algorithm {
        algorithm::DSA => bits(&key.numbers[1]),
        algorithm::ECDSA => key.size(),
        _ => 512,
    };
    match size {
        0..=160 => Hash::SHA1,
        161..=224 => Hash(11),
        225..=256 => Hash::SHA256,
        257..=384 => Hash::SHA384,
        _ => Hash::SHA512,
    }
}
/// Whether a digest is long enough for a key.
pub fn fits(key: &PublicKey, hash: Hash) -> bool {
    let least = match key.algorithm {
        algorithm::DSA => bits(&key.numbers[1]).div_ceil(8),
        algorithm::ECDSA => key.size().min(512) / 8,
        algorithm::RSA | algorithm::RSA_SIGNS => return key.size() / 8 >= hash.size() + 30,
        _ => 0,
    };
    hash.size() >= least
}

/// The subpackets of a new signature, in their order.
#[derive(Clone, Default)]
pub struct Subs(pub Vec<u8>);
impl Subs {
    pub fn add(&mut self, kind: u8, body: &[u8]) {
        self.any(kind, false, body);
    }
    /// One that whoever reads it has to know, or to take the signature for a bad one.
    pub fn any(&mut self, kind: u8, critical: bool, body: &[u8]) {
        let size = body.len() + 1;
        match size {
            0..=191 => self.0.push(size as u8),
            192..=8383 => {
                let own = (size - 192) as u16;
                self.0.extend([(own >> 8) as u8 + 192, own as u8]);
            }
            _ => {
                self.0.push(255);
                self.0.extend((size as u32).to_be_bytes());
            }
        }
        self.0.push(kind | if critical { 128 } else { 0 });
        self.0.extend(body);
    }
    pub fn word(&mut self, kind: u8, own: u32) {
        self.add(kind, &own.to_be_bytes());
    }
    /// All of a list but some kinds.
    pub fn copied(&mut self, area: &[u8], but: &[u8]) {
        for own in crate::signature::subs(area).filter(|own| !but.contains(&own.kind)) {
            self.any(own.kind, own.critical, own.body);
        }
    }
}
/// What a signature says, before there are any numbers in it.
pub struct Draft<'a> {
    pub by: &'a dyn Holder,
    pub class: u8,
    pub hash: Hash,
    pub created: u32,
    /// What the signature covers behind the name of its key and the time.
    pub subs: Subs,
    /// What stands in it behind the number of its key.
    pub loose: Subs,
}
impl<'a> Draft<'a> {
    pub fn new(by: &'a dyn Holder, class: u8, created: u32) -> Self {
        Self {
            by,
            class,
            hash: usual(by.key()),
            created,
            subs: Subs::default(),
            loose: Subs::default(),
        }
    }
    /// The signature without its numbers, for the end of the digest.
    pub fn started(&self) -> Result<Signature> {
        let key = self.by.key();
        let mut hashed = Subs::default();
        let print = [&[key.version][..], &key.fingerprint].concat();
        hashed.add(sub::FINGERPRINT, &print);
        hashed.word(sub::CREATED, self.created);
        hashed.0.extend(&self.subs.0);
        let mut unhashed = Subs::default();
        unhashed.add(sub::ISSUER, &key.id());
        unhashed.0.extend(&self.loose.0);
        let mut body = vec![4, self.class, key.algorithm, self.hash.0];
        for own in [&hashed.0, &unhashed.0] {
            let size = u16::try_from(own.len());
            let size = size.map_err(|_| Failure::new("Provided object is too large", 67))?;
            body.extend(size.to_be_bytes());
            body.extend(own);
        }
        Ok(Signature {
            version: 4,
            class: self.class,
            algorithm: key.algorithm,
            hash: self.hash,
            created: self.created,
            hashed: hashed.0,
            unhashed: unhashed.0,
            start: [0; 2],
            numbers: Vec::new(),
            bits: Vec::new(),
            body,
        })
    }
    /// The whole signature, from the digest over all that it covers.
    pub fn ended(&self, mut own: Signature, digest: &[u8]) -> Result<Signature> {
        let wrong = || Failure::new("Invalid digest algorithm", 5);
        let numbers = self.by.sign(self.hash, digest)?;
        own.body.extend(digest.get(..2).ok_or_else(wrong)?);
        for own_number in &numbers {
            own.body.extend((bits(own_number) as u16).to_be_bytes());
            own.body.extend(plain(own_number));
        }
        Signature::read(&own.body).map_err(|why| Failure::new(why, 1))
    }
    /// A signature over these parts.
    pub fn over(&self, parts: &[&[u8]]) -> Result<Signature> {
        let own = self.started()?;
        let start = self.hash.start();
        let mut digest = start.ok_or_else(|| Failure::new("Invalid digest algorithm", 5))?;
        parts.iter().for_each(|part| digest.update(part));
        own.finish(&mut *digest, &[]);
        self.ended(own, &digest.finish())
    }
}
