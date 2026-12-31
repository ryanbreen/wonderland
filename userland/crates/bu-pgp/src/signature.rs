//! Signatures (RFC 9580, 5.2; RFC 4880, 5.2; and version 5 of LibrePGP, 5.2).
use crate::{
    algorithm::{self, Hash},
    key::Reason,
    packet::Bytes,
    say::hex,
};
use bu_hash::Digest;

/// The types of the subpackets that a program looks at.
pub mod sub {
    pub const CREATED: u8 = 2;
    pub const EXPIRES: u8 = 3;
    pub const EXPORTABLE: u8 = 4;
    pub const TRUST: u8 = 5;
    pub const REGEX: u8 = 6;
    pub const REVOCABLE: u8 = 7;
    pub const KEY_EXPIRES: u8 = 9;
    pub const REVOKER: u8 = 12;
    pub const ISSUER: u8 = 16;
    pub const NOTATION: u8 = 20;
    pub const KEYSERVER: u8 = 24;
    pub const PRIMARY: u8 = 25;
    pub const POLICY: u8 = 26;
    pub const FLAGS: u8 = 27;
    pub const SIGNER: u8 = 28;
    pub const REASON: u8 = 29;
    pub const EMBEDDED: u8 = 32;
    pub const FINGERPRINT: u8 = 33;
    pub const KEY_BLOCK: u8 = 38;
}

#[derive(Clone, Debug, PartialEq)]
pub struct Signature {
    pub version: u8,
    pub class: u8,
    pub algorithm: u8,
    pub hash: Hash,
    pub created: u32,
    pub hashed: Vec<u8>,
    pub unhashed: Vec<u8>,
    /// The first bytes of the digest.
    pub start: [u8; 2],
    pub numbers: Vec<Vec<u8>>,
    pub bits: Vec<usize>,
    /// The packet without its header.
    pub body: Vec<u8>,
}
/// One subpacket.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sub<'a> {
    pub kind: u8,
    pub critical: bool,
    pub body: &'a [u8],
}
/// The subpackets of an area. What does not fit into it ends them.
pub fn subs(area: &[u8]) -> impl Iterator<Item = Sub<'_>> {
    let mut rest = Bytes(area);
    std::iter::from_fn(move || {
        let size = match rest.byte()? {
            own @ 0..=191 => u32::from(own),
            255 => rest.word()?,
            own => (u32::from(own) - 192 << 8) + 192 + u32::from(rest.byte()?),
        };
        let own = rest.take(size.try_into().ok()?);
        let Some([kind, body @ ..]) = own else {
            rest.0 = &[];
            return None;
        };
        Some(Sub {
            kind: kind & 127,
            critical: kind & 128 != 0,
            body,
        })
    })
}
/// Whether the area is made of whole subpackets.
fn is_whole(area: &[u8]) -> bool {
    let mut rest = Bytes(area);
    let mut next = || {
        let size = match rest.byte()? {
            own @ 0..=191 => u32::from(own),
            255 => rest.word()?,
            own => (u32::from(own) - 192 << 8) + 192 + u32::from(rest.byte()?),
        };
        rest.take(size.try_into().ok()?)
            .filter(|own| !own.is_empty())?;
        Some(rest.0.is_empty())
    };
    loop {
        match next() {
            Some(false) => {}
            own => return own.is_some() || area.is_empty(),
        }
    }
}
/// A remark that the owner made part of a signature.
#[derive(Debug, PartialEq)]
pub struct Notation<'a> {
    pub readable: bool,
    pub critical: bool,
    pub name: &'a [u8],
    pub value: &'a [u8],
}
pub fn notation<'a>(own: Sub<'a>) -> Option<Notation<'a>> {
    let mut raw = Bytes(own.body);
    let flags = raw.take(4)?;
    let (name, value) = (raw.short()?, raw.short()?);
    let name = raw.take(name.into())?;
    let value = raw.take(value.into())?;
    raw.0.is_empty().then_some(Notation {
        readable: flags[0] & 0x80 != 0,
        critical: own.critical,
        name,
        value,
    })
}
/// The bytes in a digest that say what a version 5 signature is about: the kind of data, its
/// name, and its time.
pub const DETACHED: &[u8] = &[0; 6];
pub const CLEAR: &[u8] = b"t\0\0\0\0\0";

impl Signature {
    pub fn read(raw: &[u8]) -> Result<Self, Reason> {
        let short = || String::from("too short");
        let mut own = Bytes(raw);
        let version = own.byte().ok_or_else(short)?;
        if raw.len() < 16 {
            return Err(short());
        }
        if !(2..=5).contains(&version) {
            return Err(format!("with unknown version {version}"));
        }
        let mut next = || own.byte().ok_or_else(short);
        let mut sig = if version < 4 {
            next()?;
            let class = next()?;
            let created = own.word().ok_or_else(short)?;
            let issuer = own.take(8).ok_or_else(short)?;
            // The issuer is where the other versions have it.
            let unhashed = [&[9, sub::ISSUER][..], issuer].concat();
            let mut next = || own.byte().ok_or_else(short);
            let (algorithm, hash) = (next()?, Hash(next()?));
            Self {
                version,
                class,
                algorithm,
                hash,
                created,
                hashed: Vec::new(),
                unhashed,
                start: [0; 2],
                numbers: Vec::new(),
                bits: Vec::new(),
                body: raw.to_vec(),
            }
        } else {
            let (class, algorithm, hash) = (next()?, next()?, Hash(next()?));
            let size = own.short().ok_or_else(short)?;
            let hashed = own.take(size.into()).ok_or_else(short)?.to_vec();
            let size = own.short().ok_or_else(short)?;
            let unhashed = own.take(size.into()).ok_or_else(short)?.to_vec();
            if !is_whole(&hashed) || !is_whole(&unhashed) {
                return Err("with a broken subpacket".into());
            }
            Self {
                version,
                class,
                algorithm,
                hash,
                created: 0,
                hashed,
                unhashed,
                start: [0; 2],
                numbers: Vec::new(),
                bits: Vec::new(),
                body: raw.to_vec(),
            }
        };
        if version > 3 {
            sig.created = sig.word(sub::CREATED).unwrap_or(0);
        }
        let start = own.take(2).ok_or_else(short)?;
        sig.start = [start[0], start[1]];
        match algorithm::counts(sig.algorithm) {
            Some((_, count)) => {
                for _ in 0..count {
                    let (bits, number) = own.number().ok_or_else(short)?;
                    sig.bits.push(bits);
                    sig.numbers.push(number.to_vec());
                }
            }
            None => {
                sig.bits.push(own.0.len() * 8);
                sig.numbers.push(own.0.to_vec());
            }
        }
        Ok(sig)
    }
    /// The subpackets that the signature covers.
    pub fn subs(&self) -> impl Iterator<Item = Sub<'_>> {
        subs(&self.hashed)
    }
    /// Those that no digest is over.
    pub fn outer_subs(&self) -> impl Iterator<Item = Sub<'_>> {
        subs(&self.unhashed)
    }
    pub fn all_subs(&self) -> impl Iterator<Item = Sub<'_>> {
        self.subs().chain(self.outer_subs())
    }
    pub fn sub(&self, kind: u8) -> Option<&[u8]> {
        self.subs().find(|own| own.kind == kind).map(|own| own.body)
    }
    fn word(&self, kind: u8) -> Option<u32> {
        Bytes(self.sub(kind)?).word()
    }
    /// When it ends to be good.
    pub fn expires(&self) -> Option<u64> {
        let own = self.word(sub::EXPIRES).filter(|own| *own != 0)?;
        Some(u64::from(self.created) + u64::from(own))
    }
    pub fn is_expired(&self, now: u64) -> bool {
        self.expires().is_some_and(|own| own <= now)
    }
    /// How long the key lives after it was made.
    pub fn key_expires(&self) -> Option<u32> {
        self.word(sub::KEY_EXPIRES).filter(|own| *own != 0)
    }
    /// The fingerprint of who made it, which counts only where the signature covers it.
    pub fn issuer(&self) -> Option<&[u8]> {
        let own = self.sub(sub::FINGERPRINT)?;
        match own {
            [4, own @ ..] if own.len() == 20 => Some(own),
            [5, own @ ..] if own.len() == 32 => Some(own),
            _ => None,
        }
    }
    pub fn issuer_id(&self) -> [u8; 8] {
        let told = self.all_subs().find(|own| own.kind == sub::ISSUER);
        if let Some(own) = told.and_then(|own| <[u8; 8]>::try_from(own.body).ok()) {
            return own;
        }
        let of = |own: &[u8]| <[u8; 8]>::try_from(own).unwrap_or([0; 8]);
        match self.issuer() {
            Some(own) if own.len() == 32 => of(&own[..8]),
            Some(own) => of(&own[own.len() - 8..]),
            None => [0; 8],
        }
    }
    pub fn long_id(&self) -> String {
        hex(&self.issuer_id())
    }
    /// The key ID of who made it, as far as the signature covers that. Any other word for it only
    /// helps to find a key.
    pub fn signer_id(&self) -> [u8; 8] {
        let of = |own: Option<&[u8]>| own.and_then(|own| own.try_into().ok());
        let print = self.issuer().and_then(|own| match own.len() {
            32 => of(own.get(..8)),
            size => of(own.get(size - 8..)),
        });
        print.unwrap_or_else(|| self.issuer_id())
    }
    /// Whether it names another key as well.
    pub fn names_two(&self) -> bool {
        let id = self.signer_id();
        let mut all = self.all_subs().filter(|own| own.kind == sub::ISSUER);
        all.any(|own| own.body.len() == 8 && own.body != id)
    }
    pub fn notations(&self) -> impl Iterator<Item = Notation<'_>> {
        let own = self.subs().filter(|own| own.kind == sub::NOTATION);
        own.filter_map(notation)
    }
    /// Whether a remark is cut short.
    pub fn has_short_notation(&self) -> bool {
        let mut own = self.subs().filter(|own| own.kind == sub::NOTATION);
        own.any(|own| notation(own).is_none())
    }
    /// Whether something says that a program has to know it, and this one does not. What the
    /// signature does not cover counts too: it can only take trust away.
    pub fn has_unknown(&self, known: &[String]) -> bool {
        let is_known = |own: &Sub<'_>| match own.kind {
            sub::NOTATION => match notation(*own) {
                Some(own) => known.iter().any(|name| name.as_bytes() == own.name),
                None => false,
            },
            2..=7 | 9 | 11 | 12 | 16 | 21 | 22 | 24..=27 | 29 | 30 | 32..=34 | 37 => true,
            _ => false,
        };
        self.all_subs().any(|own| own.critical && !is_known(&own))
    }
    /// A text signature reads all ends of lines alike.
    pub fn is_text(&self) -> bool {
        self.class == 1
    }
    /// The end of the digest, behind what is signed.
    pub fn finish(&self, digest: &mut dyn Digest, about: &[u8]) {
        if self.version < 4 {
            digest.update(&[self.class]);
            digest.update(&self.created.to_be_bytes());
            return;
        }
        let size = 6 + self.hashed.len();
        digest.update(&self.body[..size]);
        if self.version == 4 {
            digest.update(&[4, 0xff]);
            digest.update(&(size as u32).to_be_bytes());
        } else {
            // The size that follows leaves out what is said about the data.
            if self.class < 2 {
                digest.update(about);
            }
            digest.update(&[5, 0xff]);
            digest.update(&(size as u64).to_be_bytes());
        }
    }
    /// The number that a status line gives a signature: nothing else has the same one.
    pub fn number(&self) -> String {
        let mut all = vec![self.algorithm, self.hash.0];
        all.extend(self.created.to_be_bytes());
        for own in &self.numbers {
            all.extend((algorithm::bits(own) as u16).to_be_bytes());
            all.extend(algorithm::plain(own));
        }
        let mut out = Vec::new();
        crate::armor::encode(&Hash::SHA1.of(&[&all]), &mut out);
        let own = String::from_utf8(out).unwrap_or_default();
        own.trim_end_matches('=').to_owned()
    }
}
/// The address in the name of a user, as far as it has one.
pub fn mailbox(name: &[u8]) -> Option<Vec<u8>> {
    let own = match name.iter().position(|b| *b == b'<') {
        Some(at) => {
            let rest = &name[at + 1..];
            &rest[..rest.iter().position(|b| *b == b'>')?]
        }
        None => name,
    };
    let at = own.iter().position(|b| *b == b'@')?;
    let odd =
        |b: &u8| b.is_ascii_whitespace() || b.is_ascii_control() || b"<>\"(),;:\\".contains(b);
    let good = at > 0 && at + 1 < own.len() && !own.iter().any(odd);
    let single = own.iter().filter(|b| **b == b'@').count() == 1;
    let dots = !own.windows(2).any(|own| own == b"..") && !own.ends_with(b".");
    let dots = dots && !own[at + 1..].starts_with(b".");
    (good && single && dots).then(|| own.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::mailbox;

    #[test]
    fn a_word_that_is_no_address_has_none() {
        let words = "@ a@ @a < <> a<b@> a<b@c a@.b a@b. a@b@c a@b..c";
        for own in words.split(' ').chain([""]) {
            assert_eq!(mailbox(own.as_bytes()), None, "{own}");
        }
        for own in ["Ann@Example.org", "Ann <ann@example.org>"] {
            assert_eq!(mailbox(own.as_bytes()).unwrap(), b"ann@example.org");
        }
    }
}
