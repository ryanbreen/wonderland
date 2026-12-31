//! The numbers of RSASSA-PSS (RFC 4055 section 3.1, and RFC 8017 appendix A.2.3): a signature has
//! them, and a key for RSASSA-PSS alone can have them too, as a limit for what it signs.
use super::der::{self, Der};

/// The name of such a key and of such a signature.
pub const OID: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x0a";
/// The one function that makes masks.
const MGF1: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x08";
const SHA1: &[u8] = b"\x2b\x0e\x03\x02\x1a";
const SHA2: &[u8] = b"\x60\x86\x48\x01\x65\x03\x04\x02";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Terms {
    /// The bits of the digest, and those of the digest that makes the mask.
    pub hash: usize,
    pub mask: usize,
    /// The bytes of the salt, which for a key are the fewest.
    pub salt: usize,
}
impl Terms {
    /// What stands for a number that is left out.
    pub const LEFT_OUT: Self = Self::usual(160);
    /// One digest for all, and a salt of its size, as TLS and most certificates have it.
    pub const fn usual(hash: usize) -> Self {
        Self {
            hash,
            mask: hash,
            salt: hash / 8,
        }
    }
    /// Whether a key with these may make a signature with those.
    pub fn allow(self, own: Self) -> bool {
        self.hash == own.hash && self.mask == own.mask && self.salt <= own.salt
    }
    /// What is inside of RSASSA-PSS-params. None for a digest other than SHA-1 and SHA-2.
    pub fn read(mut own: Der) -> Option<Self> {
        let mut terms = Self::LEFT_OUT;
        if own.peek() == Some(0xa0) {
            terms.hash = digest(own.read(0xa0)?)?;
        }
        if own.peek() == Some(0xa1) {
            let mut kind = Der::sequence(own.read(0xa1)?)?;
            if kind.oid()? != MGF1 {
                return None;
            }
            terms.mask = digest(kind.0)?;
        }
        if own.peek() == Some(0xa2) {
            let mut salt = Der(own.read(0xa2)?);
            terms.salt = salt.number()? as usize;
            salt.end()?;
        }
        if own.peek() == Some(0xa3) {
            let mut last = Der(own.read(0xa3)?);
            if last.number()? != 1 {
                return None;
            }
            last.end()?;
        }
        own.end()?;
        Some(terms)
    }
    /// The whole of RSASSA-PSS-params. What is as when it is left out is left out.
    pub fn der(self) -> Vec<u8> {
        let usual = Self::LEFT_OUT;
        let mut own = Vec::new();
        if self.hash != usual.hash {
            own.extend(der::value(0xa0, &identifier(self.hash)));
        }
        if self.mask != usual.mask {
            let mask = der::sequence(&[&der::value(6, MGF1), &identifier(self.mask)]);
            own.extend(der::value(0xa1, &mask));
        }
        if self.salt != usual.salt {
            let salt = der::integer(&(self.salt as u32).to_be_bytes());
            own.extend(der::value(0xa2, &salt));
        }
        der::sequence(&[&own])
    }
}
/// The bits of the digest of an AlgorithmIdentifier.
fn digest(raw: &[u8]) -> Option<usize> {
    let mut own = Der::sequence(raw)?;
    let bits = match own.oid()? {
        SHA1 => 160,
        oid => match oid.strip_prefix(SHA2)? {
            [1] => 256,
            [2] => 384,
            [3] => 512,
            [4] => 224,
            _ => return None,
        },
    };
    // NULL may stand there or not (RFC 4055 section 2.1).
    if own.peek().is_some() && !own.read(5)?.is_empty() {
        return None;
    }
    own.end()?;
    Some(bits)
}
fn identifier(bits: usize) -> Vec<u8> {
    let oid = match bits {
        160 => SHA1.to_vec(),
        256 => [SHA2, &[1]].concat(),
        384 => [SHA2, &[2]].concat(),
        512 => [SHA2, &[3]].concat(),
        _ => [SHA2, &[4]].concat(),
    };
    der::sequence(&[&der::value(6, &oid), &[5, 0]])
}

/// The numbers go both ways, and one that says more than it may is none.
#[test]
fn numbers_of_signatures() {
    for hash in [160, 224, 256, 384, 512] {
        for mask in [160, 256] {
            for salt in [0, 20, 32, 300] {
                let own = Terms { hash, mask, salt };
                let raw = own.der();
                assert_eq!(Terms::read(Der::sequence(&raw).unwrap()), Some(own));
            }
        }
    }
    assert_eq!(Terms::LEFT_OUT.der(), [48, 0]);
    // Another trailer, a digest without a name here, and a number behind the last one.
    for bad in [
        "a303020102",
        "a00930070605 2b24030201",
        "a203020114a203020114",
    ] {
        let raw = super::bytes(&bad.replace(' ', ""));
        assert_eq!(Terms::read(Der(&raw)), None, "{bad}");
    }
    let key = Terms::usual(256);
    assert!(key.allow(Terms { salt: 40, ..key }) && !key.allow(Terms { salt: 31, ..key }));
    assert!(!key.allow(Terms { mask: 160, ..key }) && !key.allow(Terms::usual(384)));
}
