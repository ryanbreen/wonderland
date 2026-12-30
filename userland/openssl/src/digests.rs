//! The digests: their names, and what a signature with each is called.
use bu_cipher::{locked::Hash, signature::Algorithm};
use bu_hash::{Digest, Shake};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kind {
    /// The name as an option.
    pub name: &'static str,
    /// The name beside a digest.
    pub shown: &'static str,
    engine: &'static str,
    engine_bits: Option<usize>,
    pub bits: usize,
    /// The bytes of a block, for HMAC.
    pub block: usize,
}
const fn row(
    name: &'static str,
    shown: &'static str,
    engine: (&'static str, Option<usize>),
    bits: usize,
    block: usize,
) -> Kind {
    Kind {
        name,
        shown,
        engine: engine.0,
        engine_bits: engine.1,
        bits,
        block,
    }
}
/// A function of any length has 0 bits here.
pub const ALL: [Kind; 19] = [
    row("blake2b512", "BLAKE2B-512", ("blake2b", None), 512, 128),
    row("blake2s256", "BLAKE2S-256", ("blake2s", None), 256, 64),
    row("md5", "MD5", ("md5", None), 128, 64),
    row("md5-sha1", "MD5-SHA1", ("", None), 288, 64),
    row("ripemd160", "RIPEMD-160", ("ripemd160", None), 160, 64),
    row("sha1", "SHA1", ("sha1", None), 160, 64),
    row("sha224", "SHA2-224", ("sha224", None), 224, 64),
    row("sha256", "SHA2-256", ("sha256", None), 256, 64),
    row("sha3-224", "SHA3-224", ("sha3", Some(224)), 224, 144),
    row("sha3-256", "SHA3-256", ("sha3", Some(256)), 256, 136),
    row("sha3-384", "SHA3-384", ("sha3", Some(384)), 384, 104),
    row("sha3-512", "SHA3-512", ("sha3", Some(512)), 512, 72),
    row("sha384", "SHA2-384", ("sha384", None), 384, 128),
    row("sha512", "SHA2-512", ("sha512", None), 512, 128),
    row("sha512-224", "SHA2-512/224", ("sha512-224", None), 224, 128),
    row("sha512-256", "SHA2-512/256", ("sha512-256", None), 256, 128),
    row("shake128", "SHAKE-128", ("shake", None), 0, 0),
    row("shake256", "SHAKE-256", ("shake", None), 0, 0),
    row("sm3", "SM3", ("sm3", None), 256, 64),
];
/// The two digests that TLS signed before version 1.2, one behind the other.
struct Pair([Box<dyn Digest>; 2]);
impl Digest for Pair {
    fn update(&mut self, data: &[u8]) {
        self.0.iter_mut().for_each(|own| own.update(data));
    }
    fn finish(self: Box<Self>) -> Vec<u8> {
        self.0.into_iter().flat_map(|own| own.finish()).collect()
    }
}
/// What an extensible function makes its digest with.
struct Long(Shake, usize);
impl Digest for Long {
    fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }
    fn finish(mut self: Box<Self>) -> Vec<u8> {
        let mut own = vec![0; self.1];
        self.0.read(&mut own);
        own
    }
}
impl Kind {
    pub fn is_long(self) -> bool {
        self.bits == 0
    }
    /// Begin. `size` is that of an extensible function, in bytes.
    pub fn start(self, size: usize) -> Box<dyn Digest> {
        if self.is_long() {
            let own = if self.name == "shake128" { 128 } else { 256 };
            return Box::new(Long(Shake::new(own), size));
        }
        if self.engine.is_empty() {
            return Box::new(Pair([MD5, SHA1].map(|own| own.start(0))));
        }
        bu_hash::new(self.engine, self.engine_bits).expect("each row names one")
    }
    pub fn of(self, parts: &[&[u8]]) -> Vec<u8> {
        let mut own = self.start(0);
        parts.iter().for_each(|part| own.update(part));
        own.finish()
    }
    /// The same for what derives keys, if it knows this one.
    pub fn hash(self) -> Option<Hash> {
        Some(match self.name {
            "md5" => Hash::Md5,
            "sha1" => Hash::Sha1,
            "sha224" | "sha256" | "sha384" | "sha512" => Hash::Sha2(self.bits),
            _ => return None,
        })
    }
    /// Whether RSA and ECDSA sign it here.
    pub fn is_signed(self) -> bool {
        self.hash().is_some()
    }
}
pub const SHA256: Kind = ALL[7];
pub const SHA1: Kind = ALL[5];
pub const MD5: Kind = ALL[2];

/// The digest of a name in any case, such as sha256, SHA2-256, RSA-SHA256, or
/// sha256WithRSAEncryption.
pub fn named(name: &str) -> Option<Kind> {
    let name = name.to_ascii_lowercase();
    let own = name.strip_suffix("withrsaencryption");
    let own = own.or_else(|| name.strip_prefix("rsa-")).unwrap_or(&name);
    let own = match own {
        "ssl3-md5" => "md5",
        "sha-1" | "ssl3-sha1" => "sha1",
        "ripemd" | "rmd160" | "ripemd-160" => "ripemd160",
        "blake2b-512" => "blake2b512",
        "blake2s-256" => "blake2s256",
        "shake-128" => "shake128",
        "shake-256" => "shake256",
        "sha2-512/224" | "sha-512/224" => "sha512-224",
        "sha2-512/256" | "sha512-256" | "sha-512/256" => "sha512-256",
        own => own
            .strip_prefix("sha2-")
            .or(own.strip_prefix("sha-"))
            .unwrap_or(own),
    };
    let plain = |kind: &&Kind| kind.name == own || kind.name.strip_prefix("sha") == Some(own);
    // 224 to 512 alone are what is left of sha2-256.
    let bare = own.starts_with(|c: char| c.is_ascii_digit()) && own == name;
    ALL.iter().find(plain).copied().filter(|_| !bare)
}
/// Those that the original knows and that are missing here.
const MISSING: [&str; 5] = ["md4", "whirlpool", "mdc2", "md2", "keccak-256"];
pub fn is_missing(name: &str) -> bool {
    MISSING.contains(&&name.to_ascii_lowercase()[..])
}
/// Whether an option names a digest.
pub fn is(name: &str) -> bool {
    named(name).is_some() || is_missing(name)
}
/// The digest that the last such option names, or an error for one that is missing here.
pub fn chosen(names: &[String]) -> super::Result<Option<Kind>> {
    let Some(name) = names.last() else {
        return Ok(None);
    };
    match named(name) {
        Some(kind) => Ok(Some(kind)),
        None => super::fail(format!("The digest {name} is not built")),
    }
}

/// How a signature with a hash is named where a certificate has it (RFC 4055, RFC 5758, and RFC
/// 8410).
pub fn scheme(algorithm: Algorithm) -> Option<Vec<u8>> {
    use bu_cipher::der::{integer, sequence, value};
    let rsa = |last: u8| [b"\x2a\x86\x48\x86\xf7\x0d\x01\x01", &[last][..]].concat();
    let null = value(5, &[]);
    Some(match algorithm {
        Algorithm::Pkcs1(bits) => {
            let last = match bits {
                128 => 4,
                160 => 5,
                256 => 11,
                384 => 12,
                512 => 13,
                224 => 14,
                _ => return None,
            };
            sequence(&[&value(6, &rsa(last)), &null])
        }
        Algorithm::Ec(bits) => {
            let last: &[u8] = match bits {
                160 => &[1],
                224 => &[3, 1],
                256 => &[3, 2],
                384 => &[3, 3],
                512 => &[3, 4],
                _ => return None,
            };
            let oid = [b"\x2a\x86\x48\xce\x3d\x04", last].concat();
            sequence(&[&value(6, &oid)])
        }
        Algorithm::Dsa(bits) => {
            let newer = b"\x60\x86\x48\x01\x65\x03\x04\x03";
            let oid = match bits {
                160 => b"\x2a\x86\x48\xce\x38\x04\x03".to_vec(),
                224 => [&newer[..], &[1]].concat(),
                256 => [&newer[..], &[2]].concat(),
                384 => [&newer[..], &[3]].concat(),
                512 => [&newer[..], &[4]].concat(),
                _ => return None,
            };
            sequence(&[&value(6, &oid)])
        }
        Algorithm::Pss(bits) => {
            let last = match bits {
                256 => 1,
                384 => 2,
                512 => 3,
                _ => return None,
            };
            let hash = [b"\x60\x86\x48\x01\x65\x03\x04\x02", &[last][..]].concat();
            let hash = sequence(&[&value(6, &hash), &null]);
            let mask = sequence(&[&value(6, &rsa(8)), &hash]);
            let salt = integer(&((bits / 8) as u32).to_be_bytes());
            let more = [value(0xa0, &hash), value(0xa1, &mask), value(0xa2, &salt)];
            sequence(&[
                &value(6, &rsa(10)),
                &sequence(&more.each_ref().map(|own| &own[..])),
            ])
        }
        Algorithm::Edwards(name) => sequence(&[&value(6, name.oid())]),
        Algorithm::Quantum(set) => sequence(&[&value(6, set.oid())]),
    })
}

#[test]
fn names_of_digests() {
    for (name, own) in [
        ("sha256", Some("sha256")),
        ("SHA2-256", Some("sha256")),
        ("SHA-256", Some("sha256")),
        ("RSA-SHA384", Some("sha384")),
        ("sha512WithRSAEncryption", Some("sha512")),
        ("sha3-256", Some("sha3-256")),
        ("SHA512-256", Some("sha512-256")),
        ("SHA2-512/256", Some("sha512-256")),
        ("SHAKE256", Some("shake256")),
        ("256", None),
        ("3-256", None),
        ("", None),
        ("sha", None),
    ] {
        assert_eq!(named(name).map(|own| own.name), own, "{name}");
    }
    assert!(is("md4") && !is("foo"));
}
