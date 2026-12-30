//! `openssl kdf` (openssl-kdf(1ssl)): keys from a secret or a password. pkeyutl makes some of
//! them too.
use super::{
    args::{Any, Args, Asked, Flag, Number, Rest, Row, SOURCES},
    ciphers,
    dgst::Engine,
    digests, fail, fault,
    files::Out,
    generate,
    keys::Secret,
    mac, text, Result,
};
use bu_cipher::{
    argon2::{self, argon2},
    der::{sequence, value},
    locked::{scrypt, Hash},
    modes::{Mode, Run, Suite},
};
use bu_hash::Digest;
use std::ffi::OsString;

const OPTIONS: &[Row] = &[
    ("keylen", Number, "how many bytes to make"),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    ("binary", Flag, "write the bytes as they are, and no digits"),
    ("digest", Any("DIGEST"), "the digest to make them with"),
    ("cipher", Any("CIPHER"), "the cipher, for CMAC and KRB5KDF"),
    ("mac", Any("NAME"), "HMAC, CMAC, KMAC128, or KMAC256"),
    (
        "kdfopt",
        Any("NAME:VALUE"),
        "what goes in: openssl(1) has the names for each",
    ),
];

/// The functions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Hkdf,
    Tls1,
    Tls13,
    Pbkdf2,
    Scrypt,
    Single,
    X963,
    X942,
    Ssh,
    Counter,
    Kerberos,
    Package,
    Argon2(argon2::Kind),
}
/// What an option has.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sort {
    /// Bytes, which `hex` ahead of the name gives as digits.
    Bytes,
    /// The same, and another one of the name is added to it.
    More,
    Word,
    Count,
}
use Sort::{Bytes, Count, More, Word};
impl Kind {
    /// The function of a name in any case. An error for one that is missing here.
    pub fn named(name: &str) -> Result<Option<Self>> {
        Ok(Some(match &name.to_ascii_uppercase()[..] {
            "HKDF" => Self::Hkdf,
            "TLS1-PRF" => Self::Tls1,
            "TLS13-KDF" => Self::Tls13,
            "PBKDF2" | "1.2.840.113549.1.5.12" => Self::Pbkdf2,
            "SCRYPT" | "ID-SCRYPT" | "1.3.6.1.4.1.11591.4.11" => Self::Scrypt,
            "SSKDF" => Self::Single,
            "X963KDF" | "X942KDF-CONCAT" => Self::X963,
            "X942KDF-ASN1" | "X942KDF" => Self::X942,
            "SSHKDF" => Self::Ssh,
            "KBKDF" => Self::Counter,
            "KRB5KDF" => Self::Kerberos,
            "PKCS12KDF" => Self::Package,
            "ARGON2D" => Self::Argon2(argon2::Kind::D),
            "ARGON2I" => Self::Argon2(argon2::Kind::I),
            "ARGON2ID" => Self::Argon2(argon2::Kind::Id),
            "HMAC-DRBG-KDF" | "PVKKDF" | "PBKDF1" => {
                return fail(format!("The KDF {name} is not built"));
            }
            _ => return Ok(None),
        }))
    }
    fn options(self) -> &'static [(&'static str, Sort)] {
        match self {
            Self::Hkdf => &[
                ("digest", Word),
                ("key", Bytes),
                ("salt", Bytes),
                ("info", More),
                ("mode", Word),
            ],
            Self::Tls1 => &[("digest", Word), ("secret", Bytes), ("seed", More)],
            Self::Tls13 => &[
                ("digest", Word),
                ("key", Bytes),
                ("salt", Bytes),
                ("mode", Word),
                ("prefix", Bytes),
                ("label", Bytes),
                ("data", Bytes),
            ],
            Self::Pbkdf2 => &[
                ("digest", Word),
                ("pass", Bytes),
                ("salt", Bytes),
                ("iter", Count),
                ("pkcs5", Count),
            ],
            Self::Scrypt => &[
                ("pass", Bytes),
                ("salt", Bytes),
                ("n", Count),
                ("r", Count),
                ("p", Count),
                ("maxmem_bytes", Count),
            ],
            Self::Single => &[
                ("digest", Word),
                ("mac", Word),
                ("maclen", Count),
                ("key", Bytes),
                ("secret", Bytes),
                ("salt", Bytes),
                ("info", More),
            ],
            Self::X963 => &[
                ("digest", Word),
                ("key", Bytes),
                ("secret", Bytes),
                ("info", More),
            ],
            Self::X942 => &[
                ("digest", Word),
                ("key", Bytes),
                ("secret", Bytes),
                ("cekalg", Word),
                ("partyu-info", Bytes),
                ("use-keybits", Count),
            ],
            Self::Ssh => &[
                ("digest", Word),
                ("key", Bytes),
                ("xcghash", Bytes),
                ("session_id", Bytes),
                ("type", Word),
            ],
            Self::Counter => &[
                ("digest", Word),
                ("cipher", Word),
                ("mac", Word),
                ("mode", Word),
                ("key", Bytes),
                ("salt", Bytes),
                ("info", More),
                ("seed", Bytes),
                ("use-l", Count),
                ("use-separator", Count),
                ("r", Count),
            ],
            Self::Kerberos => &[("cipher", Word), ("key", Bytes), ("constant", Bytes)],
            Self::Package => &[
                ("digest", Word),
                ("pass", Bytes),
                ("salt", Bytes),
                ("iter", Count),
                ("id", Count),
            ],
            Self::Argon2(_) => &[
                ("pass", Bytes),
                ("salt", Bytes),
                ("secret", Bytes),
                ("ad", Bytes),
                ("iter", Count),
                ("memcost", Count),
                ("lanes", Count),
                ("threads", Count),
                ("version", Count),
                ("early_clean", Count),
            ],
        }
    }
}
/// What is wrong with an option.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bad {
    /// It has another name than the options of the function.
    Name,
    /// It has no value, or one that cannot be read.
    Form,
    /// The function takes no such value.
    Value,
}
/// The digests of TLS before 1.2 are two at once.
#[derive(Clone, Copy)]
enum Hashes {
    One(digests::Kind),
    Pair,
}
/// What the options tell.
pub struct Told {
    kind: Kind,
    digest: Option<Hashes>,
    given: Vec<(&'static str, Secret)>,
    counts: Vec<(&'static str, u64)>,
}
type Taken = std::result::Result<(), Bad>;
impl Told {
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            digest: None,
            given: Vec::new(),
            counts: Vec::new(),
        }
    }
    /// Take one option.
    pub fn take(&mut self, option: &str) -> Taken {
        let (name, text) = option.split_once(':').ok_or(Bad::Form)?;
        let options = self.kind.options();
        let find = |name: &str| options.iter().find(|own| own.0 == name).copied();
        let plain = name.strip_prefix("hex").and_then(find);
        let plain = plain.filter(|own| matches!(own.1, Bytes | More));
        let is_hex = plain.is_some();
        let (name, sort) = plain.or_else(|| find(name)).ok_or(Bad::Name)?;
        if sort == Count {
            let (digits, base) = match text.strip_prefix("0x") {
                Some(own) => (own, 16),
                None => (text, 10),
            };
            let count = u64::from_str_radix(digits, base).map_err(|_| Bad::Form)?;
            self.fits(name, count)?;
            self.counts.push((name, count));
            return Ok(());
        }
        let raw = match is_hex {
            true => generate::hex(text).ok_or(Bad::Form)?,
            false => text.as_bytes().to_vec(),
        };
        let raw = Secret(raw);
        if name == "digest" {
            let one = digests::named(text).filter(|own| !own.is_long());
            self.digest = Some(match one {
                Some(own) => Hashes::One(own),
                None if self.kind == Kind::Tls1 && text.eq_ignore_ascii_case("md5-sha1") => {
                    Hashes::Pair
                }
                None => return Err(Bad::Value),
            });
            return Ok(());
        }
        let known = match name {
            "mode" if self.kind == Kind::Counter => {
                ["counter", "feedback"].contains(&&text.to_ascii_lowercase()[..])
            }
            "mode" => ["EXTRACT_ONLY", "EXPAND_ONLY", "EXTRACT_AND_EXPAND"].contains(&text),
            "mac" => mac::Kind::named(text).is_ok_and(|own| own.is_some()),
            "type" => matches!(text.as_bytes(), [b'A'..=b'F']),
            "cekalg" => wrapping(text).is_some(),
            "salt" if matches!(self.kind, Kind::Argon2(_)) => raw.0.len() >= 8,
            _ => true,
        };
        if !known {
            return Err(Bad::Value);
        }
        let old = self.given.iter_mut().find(|own| own.0 == name);
        match old.filter(|_| sort == More) {
            Some(own) => {
                // Built anew, so that no part stays where a longer one had no room.
                own.1 = Secret([&own.1 .0[..], &raw.0].concat());
            }
            None => self.given.push((name, raw)),
        }
        Ok(())
    }
    fn fits(&self, name: &str, count: u64) -> Taken {
        let good = match (self.kind, name) {
            (Kind::Counter, "r") => [8, 16, 24, 32].contains(&count),
            (Kind::Scrypt, "n") => count.is_power_of_two() && count > 1,
            (Kind::Scrypt, _) | (_, "iter" | "lanes") => count > 0,
            (Kind::Argon2(_), "memcost") => count >= 8,
            // Threads change no key, and there are none here.
            (Kind::Argon2(_), "threads") => count == 1,
            (Kind::Argon2(_), "version") => [0x10, 0x13].contains(&count),
            _ => true,
        };
        good.then_some(()).ok_or(Bad::Value)
    }
    fn get(&self, name: &str) -> Option<&[u8]> {
        let mut own = self.given.iter().rev();
        own.find(|own| own.0 == name).map(|own| &own.1 .0[..])
    }
    fn some(&self, name: &str) -> &[u8] {
        self.get(name).unwrap_or_default()
    }
    fn count(&self, name: &str, usual: u64) -> u64 {
        let mut own = self.counts.iter().rev();
        own.find(|own| own.0 == name).map_or(usual, |own| own.1)
    }
    fn small(&self, name: &str, usual: u32) -> Option<u32> {
        self.count(name, usual.into()).try_into().ok()
    }
    fn mode(&self) -> &str {
        std::str::from_utf8(self.some("mode")).unwrap_or_default()
    }
    fn one(&self) -> Option<digests::Kind> {
        match self.digest {
            Some(Hashes::One(own)) => Some(own),
            _ => None,
        }
    }
    /// The code that -mac names, with this key and output.
    fn code(&self, key: &[u8], custom: &str, size: usize) -> Option<Box<dyn Digest>> {
        let name = std::str::from_utf8(self.get("mac")?).ok()?;
        let kind = mac::Kind::named(name).ok()??;
        let mut own = mac::Told::with(key, self.one());
        match kind {
            mac::Kind::Hmac => {}
            mac::Kind::Cmac if self.kind == Kind::Counter => {
                own.cipher = Some(String::from_utf8_lossy(self.some("cipher")).into());
            }
            mac::Kind::Kmac(_) => {
                own.take(kind, custom).ok()?;
                own.take(kind, &format!("size:{size}")).ok()?;
            }
            _ => return None,
        }
        own.start(kind)
    }
    /// Make the key. None if something is missing, or does not fit.
    pub fn make(&self, size: usize) -> Option<Secret> {
        let secret = || self.get("key").or(self.get("secret"));
        Some(Secret(match self.kind {
            Kind::Hkdf => {
                let (digest, key) = (self.one()?, self.get("key")?);
                let info = self.some("info");
                match self.mode() {
                    "EXTRACT_ONLY" => (size == digest.bits / 8)
                        .then(|| code(digest, self.some("salt"), &[key]))?,
                    "EXPAND_ONLY" => expand(digest, key, info, size)?,
                    _ => {
                        let key = Secret(code(digest, self.some("salt"), &[key]));
                        expand(digest, &key.0, info, size)?
                    }
                }
            }
            Kind::Tls13 => self.modern(size)?,
            Kind::Tls1 => {
                let (secret, seed) = (self.get("secret")?, self.get("seed")?);
                match self.digest? {
                    Hashes::One(digest) => repeated(digest, secret, seed, size),
                    // RFC 4346 section 5: each half has the middle byte of an odd length.
                    Hashes::Pair => {
                        let half = secret.len().div_ceil(2);
                        let first = Secret(repeated(digests::MD5, &secret[..half], seed, size));
                        let second = &secret[secret.len() - half..];
                        let mut own = repeated(digests::SHA1, second, seed, size);
                        own.iter_mut().zip(&first.0).for_each(|(a, b)| *a ^= b);
                        own
                    }
                }
            }
            Kind::Pbkdf2 => {
                let (pass, salt) = (self.get("pass")?, self.get("salt")?);
                let rounds = self.small("iter", 2048)?;
                // SP 800-132 sections 5.1 to 5.3.
                let strict = self.count("pkcs5", 1) == 0;
                if strict && (rounds < 1000 || salt.len() < 16 || size < 14) {
                    return None;
                }
                let digest = match self.digest {
                    None => digests::SHA1,
                    Some(_) => self.one()?,
                };
                match digest.hash() {
                    Some(own) => own.stretch(pass, salt, rounds, size),
                    None => stretched(digest, pass, salt, rounds, size),
                }
            }
            Kind::Scrypt => {
                let cost = [
                    self.small("n", 1 << 20)?,
                    self.small("r", 8)?,
                    self.small("p", 1)?,
                ];
                let most = self.count("maxmem_bytes", 1025 << 20);
                let most = usize::try_from(most).unwrap_or(usize::MAX);
                scrypt(self.get("pass")?, self.get("salt")?, cost, size, most)?
            }
            Kind::Single => self.single(secret()?, size)?,
            Kind::X963 => {
                let (digest, key, info) = (self.one()?, secret()?, self.some("info"));
                counted(size, |count| digest.of(&[key, &count, info]))
            }
            Kind::X942 => {
                let (digest, key) = (self.one()?, secret()?);
                let oid = wrapping(std::str::from_utf8(self.get("cekalg")?).ok()?)?;
                let bits = u32::try_from(8 * size).ok()?;
                counted(size, |count| {
                    // OtherInfo of RFC 2631 section 2.1.2.
                    let info = sequence(&[oid, &value(4, &count)]);
                    let mut parts = vec![info];
                    if let Some(own) = self.get("partyu-info") {
                        parts.push(value(0xa0, &value(4, own)));
                    }
                    if self.count("use-keybits", 1) != 0 {
                        parts.push(value(0xa2, &value(4, &bits.to_be_bytes())));
                    }
                    let parts: Vec<_> = parts.iter().map(|own| &own[..]).collect();
                    digest.of(&[key, &sequence(&parts)])
                })
            }
            Kind::Ssh => {
                // RFC 4253 section 7.2.
                let (digest, key) = (self.one()?, self.get("key")?);
                let (hash, id) = (self.get("xcghash")?, self.get("session_id")?);
                let mut own = Vec::with_capacity(size + 2 * digest.bits / 8);
                own.extend(digest.of(&[key, hash, self.get("type")?, id]));
                while own.len() < size {
                    let next = digest.of(&[key, hash, &own]);
                    own.extend(next);
                }
                bu_sys::wipe(&mut own[size..]);
                own.truncate(size);
                own
            }
            Kind::Counter => self.counter(size)?,
            Kind::Kerberos => self.kerberos(size)?,
            Kind::Package => {
                let hash: Hash = self.one()?.hash()?;
                let id = u8::try_from(self.count("id", 0)).ok()?;
                let rounds = self.small("iter", 1)?;
                let (pass, salt) = (self.get("pass")?, self.get("salt")?);
                hash.package(id, pass, salt, rounds, size)
            }
            Kind::Argon2(kind) => {
                let how = argon2::How {
                    kind,
                    passes: self.small("iter", 3)?,
                    memory: self.small("memcost", 8)?,
                    lanes: self.small("lanes", 1)?,
                    version: self.small("version", 0x13)?,
                    secret: self.some("secret"),
                    data: self.some("ad"),
                };
                argon2(self.get("pass")?, self.get("salt")?, &how, size)?
            }
        }))
    }
    /// The two functions of RFC 8446 section 7.1.
    fn modern(&self, size: usize) -> Option<Vec<u8>> {
        let digest = self.one()?;
        let label = [self.some("prefix"), self.some("label")].concat();
        let labeled = |key: &[u8], data: &[u8], size: usize| {
            let [size_bytes, length, context] = [size, label.len(), data.len()];
            let info = [
                &u16::try_from(size_bytes).ok()?.to_be_bytes()[..],
                &[u8::try_from(length).ok()?],
                &label,
                &[u8::try_from(context).ok()?],
                data,
            ];
            expand(digest, key, &info.concat(), size)
        };
        let whole = digest.bits / 8;
        match self.mode() {
            "EXPAND_ONLY" => labeled(self.get("key")?, self.some("data"), size),
            "EXTRACT_ONLY" if size == whole => {
                // Without a key there are zeros, and the secret before this one gives the salt.
                let zeros = vec![0; whole];
                let salt = match self.get("salt") {
                    Some(own) => Secret(labeled(own, &digest.of(&[]), whole)?),
                    None => Secret(zeros.clone()),
                };
                Some(code(digest, &salt.0, &[self.get("key").unwrap_or(&zeros)]))
            }
            _ => None,
        }
    }
    /// SP 800-56C section 4.1.
    fn single(&self, key: &[u8], size: usize) -> Option<Vec<u8>> {
        let info = self.some("info");
        let Some(name) = self.get("mac") else {
            let digest = self.one()?;
            return Some(counted(size, |count| digest.of(&[&count, key, info])));
        };
        // The salt without one is as long as a block, and that of KMAC a little shorter.
        let usual = match &name.to_ascii_lowercase()[..] {
            b"hmac" => 1,
            own if own.ends_with(b"128") => 164,
            _ => 132,
        };
        let zeros = vec![0; usual];
        let salt = self.get("salt").unwrap_or(&zeros);
        let step = match self.count("maclen", 0) {
            0 => size,
            own => usize::try_from(own).ok()?,
        };
        self.code(salt, "custom:KDF", step)?;
        Some(counted(size, |count| {
            let mut own = self
                .code(salt, "custom:KDF", step)
                .expect("it began before");
            [&count, key, info].iter().for_each(|part| own.update(part));
            own.finish()
        }))
    }
    /// SP 800-108 sections 4.1, 4.2, and 4.4.
    fn counter(&self, size: usize) -> Option<Vec<u8>> {
        let (key, label, context) = (self.get("key")?, self.some("salt"), self.some("info"));
        let name = self.get("mac")?.to_ascii_lowercase();
        if name.starts_with(b"kmac") {
            let digits: String = label.iter().map(|b| format!("{b:02x}")).collect();
            let mut own = self.code(key, &format!("hexcustom:{digits}"), size)?;
            own.update(context);
            return Some(own.finish());
        }
        let bits = u32::try_from(8 * size).ok()?.to_be_bytes();
        let gap = &[0][usize::from(self.count("use-separator", 1) == 0)..];
        let bits = &bits[..if self.count("use-l", 1) == 0 { 0 } else { 4 }];
        let width = self.count("r", 32) as usize / 8;
        let feeds = self.mode().eq_ignore_ascii_case("feedback");
        let mut last = self.some("seed").to_vec();
        let whole = self.code(key, "", 0)?.finish().len();
        if feeds && !last.is_empty() && last.len() != whole {
            return None;
        }
        let blocks = size.div_ceil(whole) as u64;
        if blocks >> (8 * width) != 0 {
            return None;
        }
        Some(counted(size, |count| {
            let mut own = self.code(key, "", 0).expect("it began before");
            let front = if feeds { &last[..] } else { &[] };
            let parts = [front, &count[4 - width..], label, gap, context, bits];
            parts.iter().for_each(|part| own.update(part));
            last = own.finish();
            last.clone()
        }))
    }
    /// DR of RFC 3961 section 5.1 with AES, whose keys take the bytes as they are (RFC 3962).
    fn kerberos(&self, size: usize) -> Option<Vec<u8>> {
        let (key, constant) = (self.get("key")?, self.get("constant")?);
        let cipher = std::str::from_utf8(self.get("cipher")?).ok()?;
        let (suite, _) = ciphers::named(cipher)?;
        let Suite::Blocks(_, Mode::Cbc) = suite else {
            return None;
        };
        let block = suite.block();
        let fits = block == 16 && size == key.len() && !constant.is_empty();
        if !fits || constant.len() > block {
            return None;
        }
        let mut last = folded(constant, block);
        let mut out = Vec::with_capacity(size + block);
        while out.len() < size {
            Run::new(suite, key, &vec![0; block], true)?.run(&mut last);
            out.extend(&last);
        }
        bu_sys::wipe(&mut last);
        bu_sys::wipe(&mut out[size..]);
        out.truncate(size);
        Some(out)
    }
}
/// HMAC.
fn code(digest: digests::Kind, key: &[u8], parts: &[&[u8]]) -> Vec<u8> {
    let mut own = Engine::start(digest, 0, Some(&Secret(key.to_vec())));
    parts.iter().for_each(|part| own.update(part));
    Box::new(own).finish()
}
/// As many blocks as fill a key, the first of which has the number 1.
fn counted(size: usize, mut block: impl FnMut([u8; 4]) -> Vec<u8>) -> Vec<u8> {
    let mut out = Vec::with_capacity(size + 64);
    for count in 1u32.. {
        if out.len() >= size {
            break;
        }
        let own = Secret(block(count.to_be_bytes()));
        out.extend(&own.0[..own.0.len().min(size - out.len())]);
    }
    out
}
/// HKDF-Expand (RFC 5869 section 2.3).
fn expand(digest: digests::Kind, key: &[u8], info: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut last = Secret(Vec::new());
    (size <= 255 * digest.bits / 8).then(|| {
        counted(size, |count| {
            last = Secret(code(digest, key, &[&last.0, info, &count[3..]]));
            last.0.clone()
        })
    })
}
/// P_hash (RFC 5246 section 5).
fn repeated(digest: digests::Kind, secret: &[u8], seed: &[u8], size: usize) -> Vec<u8> {
    let mut front = Secret(seed.to_vec());
    counted(size, |_| {
        front = Secret(code(digest, secret, &[&front.0]));
        code(digest, secret, &[&front.0, seed])
    })
}
/// PBKDF2 (RFC 8018 section 5.2) with a digest that has no quick way.
fn stretched(digest: digests::Kind, pass: &[u8], salt: &[u8], rounds: u32, size: usize) -> Vec<u8> {
    counted(size, |count| {
        let mut last = code(digest, pass, &[salt, &count]);
        let mut sum = last.clone();
        for _ in 1..rounds {
            last = code(digest, pass, &[&last]);
            sum.iter_mut().zip(&last).for_each(|(a, b)| *a ^= b);
        }
        sum
    })
}
/// n-fold (RFC 3961 section 5.1): the copies of a text, each 13 bits further than the one before,
/// added up in ones' complement.
fn folded(text: &[u8], size: usize) -> Vec<u8> {
    let bits = 8 * text.len();
    let mut total = bits;
    while !total.is_multiple_of(8 * size) {
        total += bits;
    }
    let bit = |at: usize| {
        let (copy, place) = (at / bits, at % bits);
        let from = (place + bits - 13 * copy % bits) % bits;
        text[from / 8] >> (7 - from % 8) & 1
    };
    let mut sum = vec![0u32; size];
    for at in 0..total {
        sum[at / 8 % size] += u32::from(bit(at)) << (7 - at % 8);
    }
    // What is carried out of the front comes back at the end.
    loop {
        let mut carry = 0;
        for own in sum.iter_mut().rev() {
            *own += carry;
            carry = *own >> 8;
            *own &= 255;
        }
        if carry == 0 {
            break;
        }
        sum[size - 1] += carry;
    }
    sum.into_iter().map(|own| own as u8).collect()
}
/// The object identifiers of what wraps keys, for X9.42 (RFC 3370 section 4.3.1 and RFC 3565
/// section 2.3.2).
fn wrapping(name: &str) -> Option<&'static [u8]> {
    Some(match &name.to_ascii_lowercase()[..] {
        "id-smime-alg-cms3deswrap" => b"\x06\x0b\x2a\x86\x48\x86\xf7\x0d\x01\x09\x10\x03\x06",
        "id-aes128-wrap" | "aes-128-wrap" | "aes128-wrap" => {
            b"\x06\x09\x60\x86\x48\x01\x65\x03\x04\x01\x05"
        }
        "id-aes192-wrap" | "aes-192-wrap" | "aes192-wrap" => {
            b"\x06\x09\x60\x86\x48\x01\x65\x03\x04\x01\x19"
        }
        "id-aes256-wrap" | "aes-256-wrap" | "aes256-wrap" => {
            b"\x06\x09\x60\x86\x48\x01\x65\x03\x04\x01\x2d"
        }
        _ => return None,
    })
}
/// More bytes than anyone takes.
pub const MOST: i64 = 1 << 30;

pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[OPTIONS, SOURCES];
    let own = match Args::read("kdf", tables, Rest::None, usize::MAX, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Make a key: HKDF, TLS1-PRF, TLS13-KDF, PBKDF2, SCRYPT, ARGON2ID, \
                         ARGON2I, ARGON2D, SSKDF,\nX963KDF, X942KDF-ASN1, X942KDF-CONCAT, \
                         SSHKDF, KBKDF, KRB5KDF, or PKCS12KDF. Everyone on the\nmachine can see a \
                         secret among the arguments.";
            return super::help("kdf [OPTION]... NAME", about, tables);
        }
    };
    let [name] = &own.rest[..] else {
        return Err(own.usage());
    };
    let name = name.to_string_lossy();
    let Some(kind) = Kind::named(&name)? else {
        let usage = own.usage();
        return fail(format!("Invalid KDF name {name}\n{}", usage.text));
    };
    let mut told = Told::new(kind);
    for (option, text) in &own.given {
        let text = text.to_string_lossy();
        let text = match *option {
            "kdfopt" => text,
            "digest" | "cipher" | "mac" => format!("{option}:{text}").into(),
            _ => continue,
        };
        // The value can be the secret, so the message has only the name.
        let word = text.split(':').next().unwrap_or_default();
        told.take(&text).map_err(|bad| {
            fault(match bad {
                Bad::Name => format!("Parameter unknown '{word}'"),
                Bad::Form => format!("Parameter error '{word}'"),
                Bad::Value => format!("KDF parameter error: {word}"),
            })
        })?;
    }
    let size = own.number("keylen").unwrap_or_default();
    if !(1..=MOST).contains(&size) {
        return fail("Invalid derived key length.");
    }
    let Some(key) = told.make(size as usize) else {
        return fail(format!(
            "The key cannot be derived: {} needs other or more options",
            name.to_ascii_uppercase()
        ));
    };
    let mut out = Out::open("kdf", own.value("out"))?;
    if own.has("binary") {
        out.secret(&key.0);
    } else {
        let digits = Secret(text::capitals(&key.0, ":").into_bytes());
        out.secret(&digits.0);
        out.line("\n");
    }
    out.close()
}

#[test]
fn folds_of_rfc_3961() {
    // Appendix A.1.
    for (text, want) in [
        ("012345", "be072631276b1955"),
        ("password", "78a07b6caf85fa"),
        ("Rough Consensus, and Running Code", "bb6ed30870b7f0e0"),
        ("password", "59e4a8ca7c0385c3c37b3f6d2000247cb6e6bd5b3e"),
        ("kerberos", "6b65726265726f737b9b5b2b93132b93"),
    ] {
        let own = folded(text.as_bytes(), want.len() / 2);
        assert_eq!(Some(own), generate::hex(want), "{text}");
    }
}
/// Damaged and random options end in a message or in a key, without much time or memory.
#[test]
fn any_options() {
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = move |most: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % most as u64) as usize
    };
    let names = "HKDF TLS1-PRF TLS13-KDF PBKDF2 SCRYPT ARGON2ID SSKDF X963KDF X942KDF-ASN1 SSHKDF \
                 KBKDF KRB5KDF PKCS12KDF";
    let values = [
        "",
        "0",
        "1",
        "8",
        "16",
        "a",
        "abcdefgh",
        "0123456789abcdef",
        "sha256",
        "sha3-256",
        "sha512",
        "HMAC",
        "CMAC",
        "KMAC256",
        "aes-128-cbc",
        "aes-256-cbc",
        "EXTRACT_ONLY",
        "EXPAND_ONLY",
        "feedback",
        "id-aes128-wrap",
        "A",
        "é",
        "18446744073709551615",
    ];
    let mut made = 0;
    for name in names.split(' ').cycle().take(26_000) {
        let kind = Kind::named(name).ok().flatten().unwrap();
        let mut told = Told::new(kind);
        // Its usual cost is a gibibyte.
        told.counts.push(("n", 16));
        for (option, _) in kind.options() {
            let hex = if next(4) == 0 { "hex" } else { "" };
            let _ = told.take(&format!("{hex}{option}:{}", values[next(values.len())]));
        }
        made += usize::from(told.make(1 + next(100)).is_some());
    }
    assert!(made > 1000, "{made}");
}
