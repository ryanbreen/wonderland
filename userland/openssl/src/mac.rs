//! `openssl mac` (openssl-mac(1ssl)): codes that tell whether a file is the one that somebody with
//! the same key had. dgst makes some of them too.
use super::{
    args::{Any, Args, Asked, Flag, Rest, Row, SOURCES},
    ciphers,
    dgst::Engine,
    digests, fail, fault,
    files::Out,
    keys::Secret,
    Result,
};
use bu_cipher::{
    aes::Aes,
    gcm::Gcm,
    modes::{Mode, Run, Suite},
    poly1305::Poly1305,
};
use bu_hash::{Digest, Shake};
use std::ffi::OsString;

const OPTIONS: &[Row] = &[
    ("in", Any("FILE"), "read this file, and not standard input"),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    ("binary", Flag, "write the bytes as they are, and no digits"),
    (
        "cipher",
        Any("CIPHER"),
        "the cipher: one in CBC mode for CMAC, and one in GCM for GMAC",
    ),
    ("digest", Any("DIGEST"), "the digest for HMAC"),
    (
        "macopt",
        Any("NAME:VALUE"),
        "key, hexkey, iv, hexiv, size, custom, xof, c-rounds, d-rounds, digest, or cipher",
    ),
];

/// CMAC (SP 800-38B section 6.2).
pub struct Cmac {
    run: Run,
    /// The two keys for the last block.
    keys: [Vec<u8>; 2],
    held: Vec<u8>,
}
impl Drop for Cmac {
    fn drop(&mut self) {
        self.keys.iter_mut().for_each(|own| bu_sys::wipe(own));
        bu_sys::wipe(&mut self.held);
    }
}
impl Cmac {
    /// None for a cipher in another mode than CBC, and for a key of another size.
    pub fn new(suite: Suite, key: &[u8]) -> Option<Self> {
        let Suite::Blocks(block, Mode::Cbc) = suite else {
            return None;
        };
        let size = suite.block();
        let mut first = vec![0; size];
        Run::new(Suite::Blocks(block, Mode::Ecb), key, &[], true)?.run(&mut first);
        // x times a block as an element of the field (section 6.1).
        let double = |own: &[u8]| {
            let mut next: Vec<u8> = (0..size)
                .map(|i| own[i] << 1 | own.get(i + 1).map_or(0, |b| b >> 7))
                .collect();
            let over = (own[0] >> 7).wrapping_neg();
            next[size - 1] ^= over & if size == 16 { 0x87 } else { 0x1b };
            next
        };
        let one = double(&first);
        let two = double(&one);
        bu_sys::wipe(&mut first);
        Some(Self {
            run: Run::new(suite, key, &vec![0; size], true)?,
            keys: [one, two],
            held: Vec::new(),
        })
    }
}
impl Digest for Cmac {
    fn update(&mut self, data: &[u8]) {
        self.held.extend(data);
        // The last block waits, and the pieces of a cipher are multiples of 64 bytes.
        let whole = self.held.len().saturating_sub(1) / 64 * 64;
        self.run.run(&mut self.held[..whole]);
        self.held.drain(..whole);
    }
    fn finish(mut self: Box<Self>) -> Vec<u8> {
        let size = self.keys[0].len();
        let whole = !self.held.is_empty() && self.held.len().is_multiple_of(size);
        if !whole {
            self.held.push(0x80);
            let full = self.held.len().next_multiple_of(size);
            self.held.resize(full, 0);
        }
        let last = self.held.len() - size;
        let key = &self.keys[usize::from(!whole)];
        for (b, k) in self.held[last..].iter_mut().zip(key) {
            *b ^= k;
        }
        self.run.run(&mut self.held);
        self.held[last..].to_vec()
    }
}

/// Poly1305 (RFC 8439 section 2.5) of a text in pieces.
struct Poly {
    own: Poly1305,
    held: Vec<u8>,
}
impl Digest for Poly {
    fn update(&mut self, data: &[u8]) {
        self.held.extend(data);
        let whole = self.held.len() / 16 * 16;
        self.own.last(&self.held[..whole]);
        self.held.drain(..whole);
    }
    fn finish(mut self: Box<Self>) -> Vec<u8> {
        self.own.last(&self.held);
        self.own.finish().to_vec()
    }
}

/// KMAC (SP 800-185 section 4), and the bytes of the code.
struct Kmac {
    own: Shake,
    size: usize,
    /// Whether the code is the beginning of a longer one (section 4.3.1).
    any: bool,
}
impl Digest for Kmac {
    fn update(&mut self, data: &[u8]) {
        self.own.update(data);
    }
    fn finish(mut self: Box<Self>) -> Vec<u8> {
        self.own.end(if self.any { 0 } else { self.size });
        let mut out = vec![0; self.size];
        self.own.read(&mut out);
        out
    }
}

/// SipHash (Aumasson and Bernstein, 2012, section 2), whose codes of 16 bytes openssl has too.
struct Sip {
    v: [u64; 4],
    held: Vec<u8>,
    /// The bytes of the text, as far as they count.
    count: u8,
    rounds: [u32; 2],
    long: bool,
}
impl Sip {
    fn new(key: &[u8], rounds: [u32; 2], long: bool) -> Option<Self> {
        let (halves, []) = key.as_chunks::<8>() else {
            return None;
        };
        let &[first, second] = halves else {
            return None;
        };
        let (k0, k1) = (u64::from_le_bytes(first), u64::from_le_bytes(second));
        Some(Self {
            v: [
                k0 ^ 0x736f_6d65_7073_6575,
                k1 ^ 0x646f_7261_6e64_6f6d ^ if long { 0xee } else { 0 },
                k0 ^ 0x6c79_6765_6e65_7261,
                k1 ^ 0x7465_6462_7974_6573,
            ],
            held: Vec::new(),
            count: 0,
            rounds,
            long,
        })
    }
    fn round(&mut self, times: u32) {
        let [mut a, mut b, mut c, mut d] = self.v;
        for _ in 0..times {
            a = a.wrapping_add(b);
            c = c.wrapping_add(d);
            b = b.rotate_left(13) ^ a;
            d = d.rotate_left(16) ^ c;
            a = a.rotate_left(32);
            c = c.wrapping_add(b);
            a = a.wrapping_add(d);
            b = b.rotate_left(17) ^ c;
            d = d.rotate_left(21) ^ a;
            c = c.rotate_left(32);
        }
        self.v = [a, b, c, d];
    }
    fn word(&mut self, word: [u8; 8]) {
        let word = u64::from_le_bytes(word);
        self.v[3] ^= word;
        self.round(self.rounds[0]);
        self.v[0] ^= word;
    }
    fn half(&mut self) -> [u8; 8] {
        self.round(self.rounds[1]);
        self.v.iter().fold(0, |sum, own| sum ^ own).to_le_bytes()
    }
}
impl Digest for Sip {
    fn update(&mut self, data: &[u8]) {
        self.count = self.count.wrapping_add(data.len() as u8);
        let mut held = std::mem::take(&mut self.held);
        held.extend(data);
        let (words, rest) = held.as_chunks::<8>();
        words.iter().for_each(|own| self.word(*own));
        self.held = rest.to_vec();
    }
    fn finish(mut self: Box<Self>) -> Vec<u8> {
        let mut last = [0; 8];
        last[..self.held.len()].copy_from_slice(&self.held);
        last[7] = self.count;
        self.word(last);
        self.v[2] ^= if self.long { 0xee } else { 0xff };
        let mut out = self.half().to_vec();
        if self.long {
            self.v[1] ^= 0xdd;
            out.extend(self.half());
        }
        out
    }
}

/// GMAC (SP 800-38D section 6.4), which takes the text as a whole.
struct Gmac {
    own: Gcm,
    vector: Vec<u8>,
    held: Vec<u8>,
}
impl Digest for Gmac {
    fn update(&mut self, data: &[u8]) {
        self.held.extend(data);
    }
    fn finish(self: Box<Self>) -> Vec<u8> {
        self.own.code(&self.vector, &self.held).to_vec()
    }
}

/// The kinds of codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Hmac,
    Cmac,
    Gmac,
    Kmac(usize),
    Poly1305,
    SipHash,
}
impl Kind {
    /// The kind of a name in any case. An error for one that is missing here.
    pub fn named(name: &str) -> Result<Option<Self>> {
        Ok(Some(match &name.to_ascii_lowercase()[..] {
            "hmac" => Self::Hmac,
            "cmac" => Self::Cmac,
            "gmac" => Self::Gmac,
            "kmac-128" | "kmac128" => Self::Kmac(128),
            "kmac-256" | "kmac256" => Self::Kmac(256),
            "poly1305" => Self::Poly1305,
            "siphash" => Self::SipHash,
            "blake2bmac" | "blake2smac" => {
                return fail(format!("The MAC {name} is not built"));
            }
            _ => return Ok(None),
        }))
    }
    /// The options besides key and hexkey.
    fn knows(self, name: &str) -> bool {
        let own: &[&str] = match self {
            Self::Hmac => &["digest"],
            Self::Cmac => &["cipher"],
            Self::Gmac => &["cipher", "iv", "hexiv"],
            Self::Kmac(_) => &["size", "custom", "hexcustom", "xof"],
            Self::Poly1305 => &[],
            Self::SipHash => &["size", "c-rounds", "d-rounds"],
        };
        own.contains(&name)
    }
}
/// What the options tell of a code.
#[derive(Default)]
pub struct Told {
    pub digest: Option<digests::Kind>,
    pub cipher: Option<String>,
    pub key: Option<Secret>,
    vector: Option<Vec<u8>>,
    custom: Vec<u8>,
    size: Option<u32>,
    any: bool,
    rounds: [Option<u32>; 2],
}
/// Why an option is none.
pub enum Bad {
    Name,
    Value,
}
impl Told {
    /// A key, and the digest for HMAC.
    pub fn with(key: &[u8], digest: Option<digests::Kind>) -> Self {
        Self {
            key: Some(Secret(key.to_vec())),
            digest,
            ..Self::default()
        }
    }
    /// Take one option.
    pub fn take(&mut self, kind: Kind, text: &str) -> std::result::Result<(), Bad> {
        let (name, value) = text.split_once(':').ok_or(Bad::Value)?;
        if !["key", "hexkey"].contains(&name) && !kind.knows(name) {
            return Err(Bad::Name);
        }
        let raw = match name.starts_with("hex") {
            true => super::generate::hex(value).ok_or(Bad::Value)?,
            false => value.as_bytes().to_vec(),
        };
        let number = || value.parse::<u32>().map_err(|_| Bad::Value);
        match name {
            "key" | "hexkey" => self.key = Some(Secret(raw)),
            "iv" | "hexiv" => self.vector = Some(raw),
            "custom" | "hexcustom" => self.custom = raw,
            "size" => self.size = Some(number()?),
            "xof" => self.any = number()? != 0,
            "c-rounds" => self.rounds[0] = Some(number()?),
            "d-rounds" => self.rounds[1] = Some(number()?),
            "digest" => self.digest = Some(digests::named(value).ok_or(Bad::Value)?),
            _ => self.cipher = Some(value.into()),
        }
        Ok(())
    }
    /// Take each of the options of a command.
    pub fn take_all(&mut self, kind: Kind, own: &Args) -> Result<()> {
        for (option, value) in &own.given {
            let value = value.to_string_lossy();
            let text = match *option {
                "macopt" => value.into_owned(),
                "cipher" | "digest" if kind.knows(option) => format!("{option}:{value}"),
                _ => continue,
            };
            self.take(kind, &text).map_err(|why| {
                // The value can be the key, so the message has only the name.
                let word = text.split(':').next().unwrap_or_default();
                fault(match why {
                    Bad::Name => format!("Parameter unknown '{word}'"),
                    Bad::Value if word == "digest" => "MAC parameter error".into(),
                    Bad::Value => format!("Parameter error '{word}'"),
                })
            })?;
        }
        Ok(())
    }
    pub fn has_key(&self) -> bool {
        self.key.is_some()
    }
    /// Begin a code. None if something is missing, or does not fit.
    pub fn start(&self, kind: Kind) -> Option<Box<dyn Digest>> {
        let secret = self.key.as_ref()?;
        let key = &secret.0[..];
        Some(match kind {
            Kind::Hmac => {
                let digest = self.digest.filter(|own| !own.is_long())?;
                Box::new(Engine::start(digest, 0, Some(secret)))
            }
            Kind::Cmac => {
                let (suite, _) = ciphers::named(self.cipher.as_deref()?)?;
                Box::new(Cmac::new(suite, key)?)
            }
            Kind::Gmac => {
                let size = gcm(self.cipher.as_deref()?)?;
                if key.len() != size {
                    return None;
                }
                Box::new(Gmac {
                    own: Gcm::new(Aes::new(key)),
                    vector: self.vector.clone().filter(|own| !own.is_empty())?,
                    held: Vec::new(),
                })
            }
            Kind::Kmac(bits) => {
                let sizes = (4..=512).contains(&key.len()) && self.custom.len() <= 512;
                let size = self.size.map_or(bits / 4, |own| own as usize);
                if !sizes || size > 1 << 21 {
                    return None;
                }
                Box::new(Kmac {
                    own: Shake::keyed(bits, key, &self.custom),
                    size,
                    any: self.any,
                })
            }
            Kind::Poly1305 => Box::new(Poly {
                own: Poly1305::new(key.try_into().ok()?),
                held: Vec::new(),
            }),
            Kind::SipHash => {
                let long = match self.size {
                    None | Some(0 | 16) => true,
                    Some(8) => false,
                    Some(_) => return None,
                };
                let round = |i: usize, usual| match self.rounds[i] {
                    None | Some(0) => usual,
                    Some(own) => own,
                };
                Box::new(Sip::new(key, [round(0, 2), round(1, 4)], long)?)
            }
        })
    }
}
/// The bytes of the key of a cipher in GCM.
pub fn gcm(name: &str) -> Option<usize> {
    let name = name.to_ascii_lowercase();
    let own = name.strip_prefix("id-").unwrap_or(&name);
    let own = own.strip_suffix("-gcm").or(own.strip_suffix("-GCM"))?;
    Some(match own {
        "aes-128" | "aes128" => 16,
        "aes-192" | "aes192" => 24,
        "aes-256" | "aes256" => 32,
        _ => return None,
    })
}

pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[OPTIONS, SOURCES];
    let own = match Args::read("mac", tables, Rest::None, usize::MAX, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Make the code of a file with a key: HMAC, CMAC, GMAC, KMAC128, KMAC256, \
                         Poly1305, or SipHash. Everyone on the machine can see the key among the \
                         arguments.";
            return super::help("mac [OPTION]... NAME", about, tables);
        }
    };
    let Some(name) = own.rest.first() else {
        return Err(own.wrong("Missing argument: MAC name"));
    };
    if let Some(extra) = own.rest.get(1) {
        let extra = extra.to_string_lossy();
        return Err(own.wrong(&format!("Extra argument after MAC name: \"{extra}\"")));
    }
    let name = name.to_string_lossy();
    let Some(kind) = Kind::named(&name)? else {
        let usage = own.usage();
        return fail(format!("Invalid MAC name {name}\n{}", usage.text));
    };
    let mut told = Told::default();
    told.take_all(kind, &own)?;
    if !told.has_key() {
        return fail("The code needs a key: use -macopt key:TEXT or hexkey:DIGITS");
    }
    if kind == Kind::Gmac && told.vector.is_none() {
        return fail(
            "GMAC needs a value of its own for each text: use -macopt iv:TEXT or hexiv:DIGITS",
        );
    }
    let Some(engine) = told.start(kind) else {
        return fail("MAC parameter error");
    };
    let path = own.value("in").filter(|own| *own != "-");
    let raw = super::dgst::digest(path, engine).map_err(|e| {
        let what = bu_diag::file_error(&e);
        fault(match path {
            Some(own) => format!(
                "Can't open \"{}\" for reading, {what}",
                own.to_string_lossy()
            ),
            None => format!("stdin: {what}"),
        })
    })?;
    let mut out = Out::open("mac", own.value("out"))?;
    if own.has("binary") {
        out.add(raw);
        return out.close();
    }
    out.add(super::text::capitals(&raw, ""));
    // A file has the digits alone.
    if own.value("out").is_none() {
        out.line("");
    }
    out.close()
}

/// The examples of RFC 4493 section 4 for AES-128, and the one of the paper on SipHash
/// (appendix A).
#[test]
fn published_codes() {
    use bu_cipher::modes::Block::Aes;
    let hex = |text: &str| super::generate::hex(text).unwrap();
    let key = hex("2b7e151628aed2a6abf7158809cf4f3c");
    let text = hex(
        "6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e5130c81c46a35ce411e5fbc1191a0a52eff69f2445df4f9b17ad2b417be66c3710",
    );
    for (size, want) in [
        (0, "bb1d6929e95937287fa37d129b756746"),
        (16, "070a16b46b4d4144f79bdd9dd04a287c"),
        (40, "dfa66747de9ae63030ca32611497c827"),
        (64, "51f0bebf7e3b9d92fc49741779363cfe"),
    ] {
        for step in [1, 7, 64] {
            let mut own = Cmac::new(Suite::Blocks(Aes(16), Mode::Cbc), &key).unwrap();
            text[..size].chunks(step).for_each(|part| own.update(part));
            assert_eq!(Box::new(own).finish(), hex(want), "{size} {step}");
        }
    }
    let key: Vec<u8> = (0..16).collect();
    let text: Vec<u8> = (0..15).collect();
    let mut own = Sip::new(&key, [2, 4], false).unwrap();
    text.chunks(4).for_each(|part| own.update(part));
    let want = 0xa129_ca61_49be_45e5_u64.to_le_bytes();
    assert_eq!(Box::new(own).finish(), want);
}
