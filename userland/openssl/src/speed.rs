//! `openssl speed` (openssl-speed(1ssl)): how much each of the algorithms does in a second.
use super::{
    args::{Any, Args, Asked, Count, Flag, Missing, Number, Rest, Row, Title, SOURCES},
    ciphers, digests, fail, fault,
    files::Out,
    keygen::Plan,
    keys::{self, CURVES},
    mac::{self, Told},
    params::Parameters,
    Result,
};
use bu_cipher::{
    aes::Aes,
    ccm::Ccm,
    chacha, ec, edwards,
    field::{self, Group},
    gcm::Gcm,
    mlkem,
    modes::{Run, Suite},
    private::Private,
    quantum::Set,
    random, rsa,
    signature::{Algorithm, Key, Salt},
};
use bu_tls::x509::key;
use std::{
    ffi::OsString,
    fmt::Write as _,
    io::{BufRead as _, BufReader, Read as _},
    process::{Child, Command, Stdio},
    rc::Rc,
    time::{Duration, Instant},
};

const OPTIONS: &[Row] = &[
    ("", Title, "What to time"),
    (
        "evp",
        Any("NAME"),
        "this cipher or digest, whether or not it has a name below",
    ),
    ("hmac", Any("DIGEST"), "HMAC with this digest"),
    ("cmac", Any("CIPHER"), "CMAC with this cipher"),
    ("decrypt", Flag, "decrypt with the cipher of -evp"),
    (
        "aead",
        Flag,
        "short sizes, and 13 bytes beside the text, for the cipher of -evp",
    ),
    (
        "kem-algorithms",
        Flag,
        "all that hand a secret to the owner of a key",
    ),
    ("signature-algorithms", Flag, "all signatures"),
    ("", Title, "How"),
    (
        "elapsed",
        Flag,
        "count all of the time, and not that of the processor alone",
    ),
    ("seconds", Count, "how long each of them runs"),
    ("bytes", Count, "one size of the text, and not six"),
    (
        "misalign",
        Number,
        "begin the text so many bytes behind a round address",
    ),
    ("multi", Count, "run so many processes at once"),
    (
        "testmode",
        Flag,
        "run each of them once, and tell of no time",
    ),
    ("mlock", Flag, "keep the memory out of the swap space"),
    ("mr", Flag, "write lines for programs"),
    (
        "async_jobs",
        Count,
        "taken, and without effect: nothing here runs beside the processor",
    ),
    ("mb", Missing, ""),
    ("primes", Missing, ""),
    ("config", Missing, ""),
];
const SIZES: [usize; 6] = [16, 64, 256, 1024, 8192, 16384];
const SEALED_SIZES: [usize; 6] = [2, 31, 136, 1024, 8192, 16384];

/// What is done to a text.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Work {
    Digest(digests::Kind),
    Hmac(digests::Kind),
    Cipher(Suite, bool),
    /// A cipher that seals: AES of so many bytes in GCM or CCM, or ChaCha20 with Poly1305. Then
    /// whether it opens, and whether there is more beside the text.
    Sealed(Seal, bool, bool),
    Ghash,
    Rand,
    Kmac(usize),
    Cmac(Suite),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seal {
    Gcm(usize),
    Ccm(usize),
    ChaCha20,
}
/// One of these with its name, and the number that lines for programs have for it.
#[derive(Clone, Debug)]
struct Bulk {
    place: usize,
    name: String,
    work: Work,
}
/// The names that can be told, and those that stand for more than one.
fn bulks() -> Vec<Bulk> {
    let digest = |name| Work::Digest(digests::named(name).expect("a name of the table"));
    let cipher = |name| {
        let (suite, _) = ciphers::named(name).expect("a name of the table");
        suite
    };
    let mut own = vec![
        (3, "md5", digest("md5")),
        (4, "sha1", digest("sha1")),
        (5, "rmd160", digest("ripemd160")),
        (6, "sha256", digest("sha256")),
        (7, "sha512", digest("sha512")),
        (9, "hmac(sha256)", Work::Hmac(digests::SHA256)),
        (11, "des-ede3", Work::Cipher(cipher("des-ede3-cbc"), false)),
    ];
    for (place, name) in [
        (19, "aes-128-cbc"),
        (20, "aes-192-cbc"),
        (21, "aes-256-cbc"),
        (22, "camellia-128-cbc"),
        (23, "camellia-192-cbc"),
        (24, "camellia-256-cbc"),
    ] {
        own.push((place, name, Work::Cipher(cipher(name), false)));
    }
    own.extend([
        (26, "ghash", Work::Ghash),
        (27, "rand", Work::Rand),
        (29, "kmac128", Work::Kmac(128)),
        (30, "kmac256", Work::Kmac(256)),
    ]);
    let own = own.into_iter();
    own.map(|(place, name, work)| Bulk {
        place,
        name: name.into(),
        work,
    })
    .collect()
}
/// The rows that a word stands for.
fn group(word: &str) -> &'static [&'static str] {
    match word {
        "sha" => &["sha1", "sha256", "sha512"],
        "ripemd" | "ripemd160" => &["rmd160"],
        "des" => &["des-ede3"],
        "aes" => &["aes-128-cbc", "aes-192-cbc", "aes-256-cbc"],
        "camellia" => &["camellia-128-cbc", "camellia-192-cbc", "camellia-256-cbc"],
        "hmac" => &["hmac(sha256)"],
        "kmac" => &["kmac128", "kmac256"],
        _ => &[],
    }
}
type Act = Box<dyn FnMut(&mut [u8])>;
impl Work {
    /// What one turn does. The keys are made before.
    fn act(&self, size: usize) -> Result<Act> {
        let key = |size: usize| (0..size as u8).collect::<Vec<u8>>();
        let broken = || fault("The cipher does not begin");
        Ok(match *self {
            Self::Digest(kind) => {
                let long = if kind.name == "shake128" { 32 } else { 64 };
                Box::new(move |text| {
                    let mut own = kind.start(long);
                    own.update(text);
                    own.finish();
                })
            }
            Self::Hmac(kind) => {
                let told = Told::with(&key(16), Some(kind));
                mac_of(told, mac::Kind::Hmac)
            }
            Self::Kmac(bits) => mac_of(Told::with(&key(16), None), mac::Kind::Kmac(bits)),
            Self::Cmac(suite) => {
                let key = key(suite.key());
                mac::Cmac::new(suite, &key).ok_or_else(broken)?;
                Box::new(move |text| {
                    use bu_hash::Digest as _;
                    if let Some(mut own) = mac::Cmac::new(suite, &key) {
                        own.update(text);
                        Box::new(own).finish();
                    }
                })
            }
            Self::Cipher(suite, opens) => {
                let run = Run::new(suite, &key(suite.key()), &key(suite.iv()), !opens);
                let mut run = run.ok_or_else(broken)?;
                Box::new(move |text| run.run(text))
            }
            Self::Sealed(seal, opens, more) => {
                let about: &'static [u8] = if more { &[7; 13] } else { &[] };
                let mut work = seal.work();
                if !opens {
                    return Ok(Box::new(move |text| {
                        work(about, text, None);
                    }));
                }
                let mut sealed = vec![0; size];
                let tag = work(about, &mut sealed, None).unwrap_or_default();
                Box::new(move |text| {
                    text.copy_from_slice(&sealed);
                    work(about, text, Some(tag));
                })
            }
            Self::Ghash => {
                let own = Gcm::new(Aes::new(&key(16)));
                Box::new(move |text| {
                    std::hint::black_box(own.seal(&[1; 12], text, &mut []));
                })
            }
            Self::Rand => Box::new(|text| {
                fill(text);
            }),
        })
    }
}
/// Random bytes. The system gives some of a long row alone.
fn fill(text: &mut [u8]) -> bool {
    let mut parts = text.chunks_mut(256);
    parts.all(|own| bu_sys::random_bytes(own).is_ok_and(|size| size == own.len()))
}
fn mac_of(told: Told, kind: mac::Kind) -> Act {
    Box::new(move |text| {
        if let Some(mut own) = told.start(kind) {
            own.update(text);
            own.finish();
        }
    })
}
/// Seals a text and gives its tag, or opens one that has this tag.
type Sealing = Box<dyn FnMut(&[u8], &mut [u8], Option<[u8; 16]>) -> Option<[u8; 16]>>;
impl Seal {
    fn named(name: &str) -> Option<(Self, String)> {
        let name = name.to_ascii_lowercase();
        if name == "chacha20-poly1305" {
            return Some((Self::ChaCha20, "ChaCha20-Poly1305".into()));
        }
        let own = name.strip_prefix("id-").unwrap_or(&name);
        let gcm = mac::gcm(own).map(Self::Gcm);
        let ccm = || {
            let own = own.strip_suffix("-ccm")?;
            mac::gcm(&format!("{own}-gcm")).map(Self::Ccm)
        };
        Some((gcm.or_else(ccm)?, own.to_uppercase()))
    }
    fn work(self) -> Sealing {
        let key: [u8; 32] = std::array::from_fn(|i| i as u8);
        let nonce = [3; 12];
        match self {
            Self::Gcm(size) => {
                let own = Gcm::new(Aes::new(&key[..size]));
                Box::new(move |about, text, tag| match tag {
                    None => Some(own.seal(&nonce, about, text)),
                    Some(tag) => own.open(&nonce, about, text, &tag).then_some(tag),
                })
            }
            Self::Ccm(size) => {
                let own = Ccm::new(Aes::new(&key[..size]), 16);
                Box::new(move |about, text, tag| match tag {
                    None => own.seal(&nonce, about, text)[..].try_into().ok(),
                    Some(tag) => own.open(&nonce, about, text, &tag).then_some(tag),
                })
            }
            Self::ChaCha20 => Box::new(move |about, text, tag| match tag {
                None => Some(chacha::seal(&key, &nonce, about, text)),
                Some(tag) => chacha::open(&key, &nonce, about, text, &tag).then_some(tag),
            }),
        }
    }
}

/// The tables of keys, in their order, with the number that lines for programs have for each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Table {
    Rsa,
    Dsa,
    Ecdsa,
    Ecdh,
    Edwards,
    Ffdh,
    Kem,
    Signature,
    Sm2,
}
use Table::{Dsa, Ecdh, Ecdsa, Edwards, Ffdh, Kem, Rsa, Signature, Sm2};
const TABLES: [Table; 9] = [Rsa, Dsa, Ecdsa, Ecdh, Edwards, Sm2, Ffdh, Kem, Signature];
impl Table {
    /// The word for all of its rows.
    fn word(self) -> &'static str {
        match self {
            Rsa => "rsa",
            Dsa => "dsa",
            Ecdsa => "ecdsa",
            Ecdh => "ecdh",
            Edwards => "eddsa",
            Sm2 => "sm2",
            Ffdh => "ffdh",
            Kem | Signature => "",
        }
    }
    fn place(self) -> usize {
        match self {
            Rsa => 2,
            Dsa => 3,
            Ecdsa => 4,
            Ecdh => 5,
            Edwards => 6,
            Sm2 => 7,
            Ffdh => 8,
            Kem => 9,
            Signature => 10,
        }
    }
    /// The turns that are timed: the number of each in lines for programs, how it is told before
    /// it begins, and how after it.
    fn turns(self) -> &'static [(usize, &'static str, &'static str)] {
        match self {
            Rsa => &[
                (1, "private:rsa sign", "private RSA sign"),
                (2, "public:rsa verify", "public RSA verify"),
                (3, "public:rsa encrypt", "public RSA encrypt"),
                (4, "private:rsa decrypt", "private RSA decrypt"),
            ],
            Dsa => &[(5, "sign:dsa", "DSA sign"), (6, "verify:dsa", "DSA verify")],
            Ecdsa => &[
                (7, "sign:ecdsa", "ECDSA sign"),
                (8, "verify:ecdsa", "ECDSA verify"),
            ],
            Ecdh => &[(9, ":ecdh", "ECDH")],
            Edwards => &[(10, "sign", "sign"), (11, "verify", "verify")],
            Sm2 => &[(12, "sign", "sign"), (13, "verify", "verify")],
            Ffdh => &[(14, ":ffdh", "FFDH")],
            Kem => &[
                (15, "keygen", "KEM keygen"),
                (16, "encaps", "KEM encaps"),
                (17, "decaps", "KEM decaps"),
            ],
            Signature => &[
                (18, "keygen", "signature keygen"),
                (19, "signs", "signature sign"),
                (20, "verify", "signature verify"),
            ],
        }
    }
    /// The words above its columns.
    fn heading(self) -> String {
        let (indent, words) = match self {
            Rsa => (
                19,
                "sign    verify    encrypt   decrypt   sign/s verify/s  encr./s  decr./s",
            ),
            Dsa => (18, "sign    verify    sign/s verify/s"),
            Ecdsa | Edwards | Sm2 => (30, "sign    verify    sign/s verify/s"),
            Ecdh => (30, "op      op/s"),
            Ffdh => (23, "op     op/s"),
            Kem => (
                31,
                "keygen    encaps    decaps keygens/s  encaps/s  decaps/s",
            ),
            Signature => (
                31,
                "keygen     signs    verify keygens/s    sign/s  verify/s",
            ),
        };
        " ".repeat(indent) + words
    }
}
/// What a row of these tables is about.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Sort {
    Rsa(usize),
    Dsa(usize),
    Curve(ec::Name),
    X25519,
    X448,
    Edwards(edwards::Name),
    Ffdh(usize),
    Quantum(Set),
}
#[derive(Clone, Debug)]
struct Keyed {
    table: Table,
    place: usize,
    /// How it is chosen.
    word: String,
    bits: usize,
    shown: &'static str,
    sort: Sort,
}
/// The keys that a run without names has to make take no longer than its turns up to this size.
const USUAL: usize = 4096;
fn keyed() -> Vec<Keyed> {
    let mut own = Vec::new();
    let mut add = |table, place, word: String, bits, shown, sort| {
        own.push(Keyed {
            table,
            place,
            word,
            bits,
            shown,
            sort,
        });
    };
    const RSA: [(usize, usize); 5] = [(1, 1024), (2, 2048), (3, 3072), (4, 4096), (5, 7680)];
    for (place, bits) in RSA {
        add(Rsa, place, format!("rsa{bits}"), bits, "", Sort::Rsa(bits));
    }
    for (place, bits) in [(0, 1024), (1, 2048)] {
        add(Dsa, place, format!("dsa{bits}"), bits, "", Sort::Dsa(bits));
    }
    let curves = [
        (3, "p256", "nistp256", ec::Name::P256),
        (4, "p384", "nistp384", ec::Name::P384),
        (5, "p521", "nistp521", ec::Name::P521),
        (16, "brp256r1", "brainpoolP256r1", ec::Name::Brainpool256),
        (18, "brp384r1", "brainpoolP384r1", ec::Name::Brainpool384),
        (20, "brp512r1", "brainpoolP512r1", ec::Name::Brainpool512),
    ];
    // That of SM2 has a table of its own.
    debug_assert_eq!(curves.len() + 1, CURVES.len());
    for (table, first) in [(Ecdsa, "ecdsa"), (Ecdh, "ecdh")] {
        for (place, word, shown, name) in curves {
            let (_, _, bits) = keys::curve(name);
            let word = format!("{first}{word}");
            add(table, place, word, bits, shown, Sort::Curve(name));
        }
    }
    add(Ecdh, 22, "ecdhx25519".into(), 253, "X25519", Sort::X25519);
    add(Ecdh, 23, "ecdhx448".into(), 448, "X448", Sort::X448);
    for (place, word, bits, shown, name) in [
        (0, "ed25519", 253, "Ed25519", edwards::Name::Ed25519),
        (1, "ed448", 456, "Ed448", edwards::Name::Ed448),
    ] {
        let sort = Sort::Edwards(name);
        add(Edwards, place, word.into(), bits, shown, sort);
    }
    let sort = Sort::Curve(ec::Name::Sm2);
    add(Sm2, 0, "curveSM2".into(), 256, "CurveSM2", sort);
    for (place, bits) in [2048, 3072, 4096, 6144, 8192].into_iter().enumerate() {
        let word = format!("ffdh{bits}");
        add(Ffdh, place, word, bits, "", Sort::Ffdh(bits));
    }
    for (place, bits) in RSA {
        add(Kem, place, format!("rsa{bits}"), bits, "", Sort::Rsa(bits));
    }
    for (place, rank) in [(12, 2), (13, 3), (14, 4)] {
        let word = format!("ML-KEM-{}", rank * 256);
        let sort = Sort::Quantum(Set::Kem(rank));
        add(Kem, place, word, rank * 256, "", sort);
    }
    for (place, bits) in RSA {
        let word = format!("rsa{bits}");
        add(Signature, place, word, bits, "", Sort::Rsa(bits));
    }
    for (place, bits) in [(7, 1024), (8, 2048)] {
        let word = format!("dsa{bits}");
        add(Signature, place, word, bits, "", Sort::Dsa(bits));
    }
    for (place, set) in (9..).zip(Set::all().filter(|own| own.signs())) {
        let (word, bits) = (set.name().to_string(), 8 * set.public());
        add(Signature, place, word, bits, "", Sort::Quantum(set));
    }
    own
}
type Turn = Box<dyn FnMut() -> bool>;
impl Keyed {
    fn plan(&self) -> Result<Plan> {
        Ok(match self.sort {
            Sort::Rsa(bits) => Plan::Rsa {
                alone: None,
                bits,
                exponent: 65537,
            },
            Sort::Dsa(bits) => Plan::of(Parameters::Field(dsa_group(bits)?)),
            Sort::Curve(name) => Plan::Curve(Some(name)),
            Sort::X25519 => Plan::Exchange,
            Sort::X448 => Plan::Longer,
            Sort::Edwards(name) => Plan::Edwards(name),
            Sort::Ffdh(bits) => {
                let own = Group::named(field::Kind::Exchange, &format!("ffdhe{bits}"));
                let own = own.ok_or_else(|| fault("There is no such group"))?;
                Plan::of(Parameters::Field(own))
            }
            Sort::Quantum(set) => Plan::Quantum(set, None),
        })
    }
    /// What each turn of the table does with one key.
    fn turns(&self) -> Result<Vec<Turn>> {
        if let Sort::Quantum(Set::Kem(rank)) = self.sort {
            let stuck = |_| fault("The system gives no random numbers");
            let seed = random::<64>().map_err(stuck)?;
            let own = mlkem::Private::new(rank, &seed);
            let public = own.public().to_vec();
            let (secret, sealed) =
                mlkem::seal(rank, &public, &[5; 32]).ok_or_else(|| fault("The key is no good"))?;
            return Ok(vec![
                Box::new(move || {
                    let seed = random::<64>();
                    seed.is_ok_and(|own| !mlkem::Private::new(rank, &own).public().is_empty())
                }),
                Box::new(move || {
                    random::<32>().is_ok_and(|own| mlkem::seal(rank, &public, &own).is_some())
                }),
                Box::new(move || own.open(&sealed) == Some(secret)),
            ]);
        }
        let plan = self.plan()?;
        let own = Rc::new(plan.clone().make("speed")?);
        let info = own.public();
        let mut turns: Vec<Turn> = Vec::new();
        if matches!(self.table, Kem | Signature) {
            turns.push(Box::new(move || {
                let made = plan.clone().make("speed");
                made.is_ok_and(|own| !own.public().is_empty())
            }));
        }
        let digest = [9; 32];
        let algorithm = match self.sort {
            Sort::Quantum(set) => Algorithm::Quantum(set),
            Sort::Rsa(_) => Algorithm::Pkcs1(256),
            Sort::Dsa(_) => Algorithm::Dsa(256),
            Sort::Edwards(name) => Algorithm::Edwards(name),
            Sort::Curve(ec::Name::Sm2) => Algorithm::Sm2,
            _ => Algorithm::Ec(256),
        };
        match self.table {
            Ecdh | Ffdh => {
                let other = self.plan()?.make("speed")?.public();
                turns.push(Box::new(move || keys::shared(&own, &other).is_some()));
            }
            Kem => {
                // A random number below the modulus goes through the key as it is (RFC 8017
                // section 5.1).
                let Private::Rsa(pair) = &*own else {
                    return fail("The key is no good");
                };
                let mut number = vec![0; pair.public().0.len()];
                if !fill(&mut number[1..]) {
                    return fail("The system gives no random numbers");
                }
                let raise = move |number: &[u8]| {
                    let key = key(&info)?;
                    key.recovered(number)
                };
                let sealed = raise(&number).ok_or_else(|| fault("The key is no good"))?;
                turns.push(Box::new(move || {
                    let mut other = number.clone();
                    fill(&mut other[1..]) && raise(&other).is_some()
                }));
                turns.push(Box::new(move || match &*own {
                    Private::Rsa(key) => !key.sign(&sealed).is_empty(),
                    _ => false,
                }));
            }
            _ => {
                let sign = move |own: &Private| match algorithm {
                    Algorithm::Edwards(_) | Algorithm::Quantum(_) => own.sign(algorithm, &digest),
                    _ => own.sign_digest(algorithm, &digest),
                };
                let made = sign(&own).ok().flatten();
                let made = made.ok_or_else(|| fault("The key does not sign"))?;
                let (other, public) = (own.clone(), info.clone());
                turns.push(Box::new(move || matches!(sign(&other), Ok(Some(_)))));
                turns.push(Box::new(move || {
                    let Some(key) = key(&public) else {
                        return false;
                    };
                    match algorithm {
                        Algorithm::Edwards(_) | Algorithm::Quantum(_) => {
                            key.verifies(algorithm, &digest, &made)
                        }
                        _ => key.made_digest(algorithm, &digest, &made, Salt::ANY),
                    }
                }));
                if self.table == Rsa {
                    let seal = move || match key(&info) {
                        Some(Key::Rsa(n, e)) => rsa::seal(n, e, &digest).ok().flatten(),
                        _ => None,
                    };
                    let sealed = seal().ok_or_else(|| fault("The key does not encrypt"))?;
                    turns.push(Box::new(move || seal().is_some()));
                    turns.push(Box::new(move || match &*own {
                        Private::Rsa(key) => key.decrypt(&sealed).is_some(),
                        _ => false,
                    }));
                }
            }
        }
        Ok(turns)
    }
    /// The row of a table, with how many of each turn a second has.
    fn row(&self, rates: &[f64]) -> String {
        let (bits, shown) = (self.bits, self.shown);
        let (mut out, digits) = match self.table {
            Rsa => (format!("rsa {bits:5} bits"), 6),
            Dsa => (format!("dsa {bits:4} bits"), 6),
            Ecdsa => (format!("{bits:4} bits ecdsa ({shown})"), 4),
            Ecdh => (format!("{bits:4} bits ecdh ({shown})"), 4),
            Edwards => (format!("{bits:4} bits EdDSA ({shown})"), 4),
            Sm2 => (format!("{bits:4} bits SM2 ({shown})"), 4),
            Ffdh => (format!("{bits:4} bits ffdh"), 4),
            Kem | Signature => (format!("{:>27}", self.word), 6),
        };
        for rate in rates {
            let time = 1.0 / rate;
            let _ = write!(out, " {time:8.digits$}s");
        }
        let wide = if self.table.word().is_empty() { 9 } else { 8 };
        for rate in rates {
            let _ = write!(out, " {rate:wide$.1}");
        }
        out
    }
    /// The same for a program.
    fn line(&self, rates: &[f64]) -> String {
        let mut out = format!("+F{}:{}:", self.table.place(), self.place);
        out += &match self.table {
            Kem | Signature => String::new(),
            Edwards | Sm2 => format!("{}:{}:", self.bits, self.shown),
            _ => format!("{}:", self.bits),
        };
        let mut rates: Vec<f64> = rates.to_vec();
        if matches!(self.table, Ecdh | Ffdh) {
            rates.push(1.0 / rates[0]);
        }
        let rates: Vec<String> = rates.iter().map(|own| format!("{own:.6}")).collect();
        out + &rates.join(":")
    }
}

/// How things are timed.
struct Clock {
    seconds: Option<u64>,
    elapsed: bool,
    once: bool,
    programs: bool,
}
impl Clock {
    fn seconds(&self, usual: u64) -> u64 {
        self.seconds.unwrap_or(usual)
    }
    /// How often something runs in so many seconds, and how long that took. None if it fails.
    fn time(&self, seconds: u64, mut turn: impl FnMut() -> bool) -> Option<(u64, f64)> {
        if self.once {
            return turn().then_some((1, 0.0));
        }
        let end = Duration::from_secs(seconds);
        let used = || bu_sys::shell::times().map_or(0.0, |own| own[0]);
        let (before, start) = (used(), Instant::now());
        let (mut count, mut step) = (0, 1);
        // Looking at the clock costs as much as a short turn does, so it happens seldom.
        loop {
            let began = Instant::now();
            for _ in 0..step {
                if !turn() {
                    return None;
                }
            }
            count += step;
            if start.elapsed() >= end {
                break;
            }
            if began.elapsed() < Duration::from_millis(1) {
                step *= 2;
            }
        }
        let whole = start.elapsed().as_secs_f64();
        let own = used() - before;
        let time = if self.elapsed || own <= 0.0 {
            whole
        } else {
            own
        };
        Some((count, time))
    }
    fn bulk(&self, own: &Bulk, sizes: &[usize], offset: usize) -> Result<Vec<f64>> {
        let seconds = self.seconds(3);
        let name = &own.name;
        let mut rates = Vec::new();
        for &size in sizes {
            tell(&match self.programs {
                true => format!("+DT:{name}:{seconds}:{size}\n"),
                false => format!("Doing {name} ops for {seconds}s on {size} size blocks: "),
            });
            // A cipher takes whole blocks.
            let whole = match own.work {
                Work::Cipher(suite, _) => size.next_multiple_of(suite.block()),
                _ => size,
            };
            let mut act = own.work.act(whole)?;
            let mut text = vec![0; whole + 64 + offset];
            let start = text.as_ptr().align_offset(64).min(64) + offset;
            let text = &mut text[start..start + whole];
            let turn = || {
                act(std::hint::black_box(&mut *text));
                true
            };
            let (count, time) = self.time(seconds, turn).unwrap_or_default();
            tell(&match self.programs {
                true => format!("+R:{count}:{name}:{time:.6}\n"),
                false => format!("{count} {name} ops in {time:.2}s\n"),
            });
            rates.push(count as f64 * size as f64 / time);
        }
        Ok(rates)
    }
    fn keyed(&self, own: &Keyed) -> Result<Vec<f64>> {
        let seconds = self.seconds(10);
        let mut rates = Vec::new();
        let mut acts = own.turns()?.into_iter();
        let (bits, word, shown) = (own.bits, &own.word, own.shown);
        for (number, before, after) in own.table.turns() {
            let act = acts.next().ok_or_else(|| fault("A turn is missing"))?;
            let parts = before.replace(':', " ");
            tell(&match (own.table, self.programs) {
                (Kem | Signature, true) => format!("+DTP:{word}:{before}:{seconds}\n"),
                (Kem | Signature, false) => format!("Doing {word} {before} ops for {seconds}s: "),
                (Edwards | Sm2, true) => format!("+DTP:{bits}:{before}:{shown}:{seconds}\n"),
                (Edwards | Sm2, false) => {
                    format!("Doing {bits} bits {before} {shown} ops for {seconds}s: ")
                }
                (_, true) => format!("+DTP:{bits}:{before}:{seconds}\n"),
                (_, false) => format!("Doing {bits} bits {parts} ops for {seconds}s: "),
            });
            let result = self.time(seconds, act);
            let (count, time) = result.ok_or_else(|| fault(format!("{word} failed")))?;
            tell(&match (own.table, self.programs) {
                (Kem | Signature, true) => format!("+R{number}:{count}:{word}:{time:.2}\n"),
                (Kem | Signature, false) => format!("{count} {word} {after} ops in {time:.2}s\n"),
                (Edwards | Sm2, true) => format!("+R{number}:{count}:{bits}:{shown}:{time:.2}\n"),
                (Edwards | Sm2, false) => {
                    format!("{count} {bits} bits {shown} {after} ops in {time:.2}s\n")
                }
                (_, true) => format!("+R{number}:{count}:{bits}:{time:.2}\n"),
                (Ecdh | Ffdh, false) => {
                    format!("{count} {bits}-bits {after} ops in {time:.2}s\n")
                }
                (_, false) => format!("{count} {bits} bits {after} ops in {time:.2}s\n"),
            });
            rates.push(count as f64 / time);
        }
        Ok(rates)
    }
}
fn tell(text: &str) {
    bu_sys::eprint!("{text}");
}
/// Parameters for DSA whose making is no part of what is timed. They are those of RFC 5114
/// sections 2.1 and 2.2, whose orders have as many bits as those that genpkey makes.
fn dsa_group(bits: usize) -> Result<Group> {
    let name = if bits == 1024 {
        "dh_1024_160"
    } else {
        "dh_2048_224"
    };
    let own = Group::named(field::Kind::Ordered, name);
    let mut own = own.ok_or_else(|| fault("There is no such group"))?;
    own.kind = field::Kind::Dsa;
    Ok(own)
}

/// What a run times.
struct Chosen {
    bulks: Vec<Bulk>,
    keyed: Vec<Keyed>,
}
fn chosen(own: &Args) -> Result<Chosen> {
    let (all, keys) = (bulks(), keyed());
    let mut words: Vec<String> = Vec::new();
    let mut extra: Vec<Bulk> = Vec::new();
    let (mut cmac, mut hmac) = (None, None);
    let hash = |name: &str| -> Result<digests::Kind> {
        digests::named(name).ok_or_else(|| fault(format!("speed: {name} is an unknown digest")))
    };
    if let Some(name) = own.text("hmac") {
        let kind = hash(&name)?;
        hmac = Some(Bulk {
            place: 9,
            name: format!("hmac({name})"),
            work: Work::Hmac(kind),
        });
    }
    if let Some(name) = own.text("cmac") {
        if Seal::named(&name).is_some() {
            return fail("speed: AEAD ciphers not supported");
        }
        let suite = ciphers::named(&name).map(|own| own.0);
        let suite = suite.filter(|own| own.iv() == own.block());
        let suite = suite.ok_or_else(|| fault(format!("speed: {name} is an unknown cipher")))?;
        cmac = Some(Bulk {
            place: 28,
            name: format!("cmac({name})"),
            work: Work::Cmac(suite),
        });
    }
    let opens = own.has("decrypt");
    if let Some(name) = own.text("evp") {
        let (work, name) = if let Some((seal, name)) = Seal::named(&name) {
            (Work::Sealed(seal, opens, own.has("aead")), name)
        } else if let Some((suite, name)) = ciphers::named(&name) {
            if own.has("aead") {
                return fail(format!("{name} is not an AEAD cipher"));
            }
            (Work::Cipher(suite, opens), name)
        } else if let Some(kind) = digests::named(&name) {
            (Work::Digest(kind), kind.name.into())
        } else {
            return fail(format!("speed: {name} is an unknown cipher or digest"));
        };
        extra.push(Bulk {
            place: 25,
            name,
            work,
        });
    }
    let sealed = matches!(extra.first(), Some(own) if matches!(own.work, Work::Sealed(..)));
    if own.has("aead") && !sealed {
        return fail("-aead can be used only with an AEAD cipher");
    }
    for word in &own.rest {
        let word = word.to_string_lossy();
        let known = all.iter().any(|own| own.name == word)
            || word == "cmac"
            || !group(&word).is_empty()
            || TABLES
                .iter()
                .any(|own| !word.is_empty() && own.word() == word)
            || keys.iter().any(|own| own.word == word);
        if !known {
            return fail(format!("speed: Unknown algorithm {word}"));
        }
        if word == "cmac" {
            let (suite, _) = ciphers::named("aes-128-cbc").expect("it is there");
            cmac.get_or_insert(Bulk {
                place: 28,
                name: "cmac(aes-128-cbc)".into(),
                work: Work::Cmac(suite),
            });
        }
        words.push(word.into());
    }
    let whole = words.is_empty() && extra.is_empty() && cmac.is_none() && hmac.is_none();
    let (kems, signatures) = (own.has("kem-algorithms"), own.has("signature-algorithms"));
    let whole = whole && !kems && !signatures;
    let has = |name: &str| {
        let own = |word: &String| word == name || group(word).contains(&name);
        words.iter().any(own)
    };
    let mut bulks: Vec<Bulk> = all
        .into_iter()
        .filter(|own| whole || has(&own.name))
        .collect();
    if let Some(own) = hmac {
        bulks.retain(|own| own.name != "hmac(sha256)");
        let at = bulks.iter().take_while(|own| own.place < 9).count();
        bulks.insert(at, own);
    }
    if let Some(own) = cmac {
        let at = bulks.iter().take_while(|own| own.place < 28).count();
        bulks.insert(at, own);
    }
    let at = bulks.iter().take_while(|own| own.place < 25).count();
    bulks.splice(at..at, extra);
    let mut keyed: Vec<Keyed> = keys
        .into_iter()
        .filter(|own| {
            let small = !matches!(own.sort, Sort::Rsa(bits) if bits > USUAL);
            let any = whole || kems && own.table == Kem || signatures && own.table == Signature;
            let word = |word: &String| *word == own.word || *word == own.table.word();
            any && small || words.iter().any(word)
        })
        .collect();
    if own.has("testmode") {
        // The first one of those that no name asked for shows that all is well.
        let mut seen = Vec::new();
        keyed.retain(|own| {
            let told = words.contains(&own.word);
            let first = !seen.contains(&own.table);
            seen.push(own.table);
            told || first
        });
    }
    Ok(Chosen { bulks, keyed })
}

/// The row of a table of texts.
fn bulk_row(name: &str, rates: &[f64]) -> String {
    let mut out = format!("{name:<13}");
    for rate in rates {
        out += &match *rate {
            own if own > 10_000.0 => format!(" {:11.2}k", own / 1e3),
            own => format!(" {own:11.2} "),
        };
    }
    out
}
fn bulk_heading(sizes: &[usize]) -> String {
    let sizes = sizes.iter().map(|own| format!("{own:7} bytes"));
    format!("type        {}", sizes.collect::<String>())
}

pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[OPTIONS, SOURCES];
    let own = match Args::read("speed", tables, Rest::None, usize::MAX, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Time the algorithms: all of them, or those with these names, such as \
                         sha256, aes, rsa2048, ecdsap256, or ML-KEM-768.";
            return super::help("speed [OPTION]... [NAME]...", about, tables);
        }
    };
    if own.all("evp").len() > 1 {
        return Err(own.wrong("-evp option cannot be used more than once"));
    }
    // The original counts in numbers of 32 bits.
    for name in ["seconds", "bytes", "misalign", "multi", "async_jobs"] {
        if own
            .number(name)
            .is_some_and(|own| i32::try_from(own).is_err())
        {
            let text = own.text(name).unwrap_or_default();
            return Err(own.wrong(&format!("Value \"{text}\" outside integer range")));
        }
    }
    let offset = own.number("misalign").unwrap_or(0);
    let Some(offset) = usize::try_from(offset).ok().filter(|own| *own <= 64) else {
        return Err(own.wrong("Maximum offset is 64"));
    };
    let chosen = chosen(&own)?;
    if own.has("elapsed") {
        tell("You have chosen to measure elapsed time instead of user CPU time.\n");
    }
    if own.has("mlock") {
        bu_sys::lock_memory()
            .map_err(|e| fault(format!("mlockall: {}", bu_diag::file_error(&e))))?;
    }
    let sizes: Vec<usize> = match own.number("bytes") {
        Some(size) => vec![size as usize],
        None if own.has("aead") => SEALED_SIZES.to_vec(),
        None => SIZES.to_vec(),
    };
    let clock = Clock {
        seconds: own.number("seconds").map(|own| own as u64),
        elapsed: own.has("elapsed"),
        once: own.has("testmode"),
        programs: own.has("mr"),
    };
    let several = own.number("multi").map(|own| own as usize);
    let (mut bulks, mut keyed) = (Vec::new(), Vec::new());
    let mut out = Out::standard();
    match several {
        Some(count) => {
            let all = together(args, count, &mut out)?;
            let sum = |start: &str, size: usize| {
                let mut sums = vec![0.0; size];
                for line in all.iter().filter_map(|own| own.strip_prefix(start)) {
                    let rates = line.split(':').map(|own| own.parse().unwrap_or(0.0));
                    sums.iter_mut()
                        .zip(rates)
                        .for_each(|(sum, own): (_, f64)| *sum += own);
                }
                sums
            };
            for own in &chosen.bulks {
                bulks.push(sum(&format!("+F:{}:{}:", own.place, own.name), sizes.len()));
            }
            for own in &chosen.keyed {
                let turns = own.table.turns().len();
                let start = own.line(&vec![0.0; turns]);
                let numbers = turns + usize::from(matches!(own.table, Ecdh | Ffdh));
                let end = start.rmatch_indices(':').nth(numbers - 1);
                let end = end.map_or(0, |own| own.0 + 1);
                keyed.push(sum(&start[..end], turns));
            }
        }
        None => {
            for own in &chosen.bulks {
                bulks.push(clock.bulk(own, &sizes, offset)?);
            }
            for own in &chosen.keyed {
                keyed.push(clock.keyed(own)?);
            }
        }
    }
    if clock.programs {
        if !bulks.is_empty() && several.is_none() {
            let sizes: Vec<String> = sizes.iter().map(usize::to_string).collect();
            out.line(format!("+H:{}", sizes.join(":")));
        }
        for (own, rates) in chosen.bulks.iter().zip(&bulks) {
            let rates: Vec<String> = rates.iter().map(|own| format!("{own:.2}")).collect();
            out.line(format!("+F:{}:{}:{}", own.place, own.name, rates.join(":")));
        }
        for (own, rates) in chosen.keyed.iter().zip(&keyed).filter(|_| !clock.once) {
            out.line(own.line(rates));
        }
        return out.close();
    }
    out.line(format!("version: {}", super::info::INTERFACE));
    if !bulks.is_empty() {
        // Programs look for this line.
        out.line("The 'numbers' are in 1000s of bytes per second processed.");
        out.line(bulk_heading(&sizes));
    }
    for (own, rates) in chosen.bulks.iter().zip(&bulks) {
        out.line(bulk_row(&own.name, rates));
    }
    // A table of one turn each has nothing to tell.
    if !clock.once {
        let mut last = None;
        for (own, rates) in chosen.keyed.iter().zip(&keyed) {
            if last != Some(own.table) {
                out.line(own.table.heading());
                last = Some(own.table);
            }
            out.line(own.row(rates));
        }
    }
    out.close()
}

/// Run this command in so many processes, and give the lines of all.
fn together(args: &[OsString], count: usize, out: &mut Out) -> Result<Vec<String>> {
    let stuck = |e: std::io::Error| fault(format!("speed: {}", bu_diag::file_error(&e)));
    let own = std::env::current_exe().map_err(stuck)?;
    let mut words = vec![OsString::from("speed"), "-mr".into()];
    let mut rest = args.iter();
    while let Some(word) = rest.next() {
        let text = word.to_string_lossy();
        match text.trim_start_matches('-') {
            "multi" => {
                rest.next();
            }
            own if own.starts_with("multi=") => {}
            _ => words.push(word.clone()),
        }
    }
    /// Ends the processes if one of them does not begin.
    struct All(Vec<Child>);
    impl Drop for All {
        fn drop(&mut self) {
            for own in &mut self.0 {
                let _ = own.kill();
                let _ = own.wait();
            }
        }
    }
    let mut all = All(Vec::new());
    for number in 0..count {
        let child = Command::new(&own)
            .args(&words)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(stuck)?;
        all.0.push(child);
        out.line(format!("Forked child {number}"));
    }
    let mut lines = Vec::new();
    for (number, child) in all.0.iter_mut().enumerate() {
        let Some(from) = child.stdout.take() else {
            continue;
        };
        for line in BufReader::new(from.take(1 << 20)).lines() {
            let line = line.map_err(stuck)?;
            out.line(format!("Got: {line} from {number}"));
            lines.push(line);
        }
        if !child.wait().map_err(stuck)?.success() {
            return fail(format!("speed: The process {number} failed"));
        }
    }
    Ok(lines)
}

/// Each name stands for something that begins, and the rows have the places of the original, which
/// programs cut apart.
#[test]
fn rows_and_names() {
    for own in bulks() {
        let mut text = [1; 64];
        own.work.act(64).unwrap()(&mut text);
    }
    assert_eq!(
        bulk_row("md5", &[696_287_230.0, 5.0]),
        "md5             696287.23k        5.00 "
    );
    assert_eq!(
        bulk_heading(&[16, 1024]),
        "type             16 bytes   1024 bytes"
    );
    let all = keyed();
    let find = |table, word: &str| {
        let own = all
            .iter()
            .find(|own| own.table == table && own.word == word);
        own.unwrap()
    };
    let rsa = find(Rsa, "rsa2048");
    assert_eq!(
        rsa.row(&[2090.0, 85930.0, 80324.2, 2023.0]),
        "rsa  2048 bits 0.000478s 0.000012s 0.000012s 0.000494s   2090.0  85930.0  80324.2   2023.0"
    );
    let kem = find(Kem, "ML-KEM-512");
    assert_eq!(
        kem.row(&[45191.9, 62459.6, 38140.0]),
        "                 ML-KEM-512 0.000022s 0.000016s 0.000026s   45191.9   62459.6   38140.0"
    );
    let curve = find(Ecdh, "ecdhx25519");
    assert_eq!(curve.line(&[48911.0]), "+F5:22:253:48911.000000:0.000020");
}
