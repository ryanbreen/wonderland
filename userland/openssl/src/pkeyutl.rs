//! `openssl pkeyutl` (openssl-pkeyutl(1ssl)): signatures of digests and of whole files, encryption
//! with RSA, and secrets that two keys share.
use super::{
    args::{Any, Args, Asked, Count, Flag, Form, Missing, Rest, Row, SOURCES},
    asn1parse, digests, fail, fault,
    files::{self, Out, Outs},
    generate, kdf,
    keys::{self, Public, Secret},
    pss::{self, Length, Wish},
    text, Result,
};
use bu_cipher::{
    ec, field, kem, mlkem,
    private::Private,
    pss::Terms,
    quantum::{self, Set},
    rsa::{self, Oaep},
    signature::{filled, Algorithm, Salt},
    sm2,
};
use bu_tls::x509::key;
use std::{borrow::Cow, ffi::OsString};

const OPTIONS: &[Row] = &[
    (
        "sign",
        Flag,
        "sign the input, as it is done without any of these",
    ),
    ("verify", Flag, "check the signature of the input"),
    (
        "verifyrecover",
        Flag,
        "take out what an RSA signature signs",
    ),
    ("in", Any("FILE"), "read this file, and not standard input"),
    (
        "rawin",
        Flag,
        "the input is no digest, but what one is made of",
    ),
    (
        "digest",
        Any("DIGEST"),
        "the digest to make of it, which is SHA-256 without this, and SM3 for SM2",
    ),
    ("sigfile", Any("FILE"), "the signature to check"),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    ("inkey", Any("FILE"), "the key"),
    (
        "keyform",
        Form,
        "the format of that: PEM, DER, or P12; any of them without this",
    ),
    (
        "passin",
        Any("SOURCE"),
        "where the password of the key comes from",
    ),
    ("pubin", Flag, "the key is a public one"),
    ("certin", Flag, "the key is that of a certificate"),
    (
        "pkeyopt",
        Any("NAME:VALUE"),
        "what the operation takes: openssl(1) has the names",
    ),
    (
        "pkeyopt_passin",
        Any("NAME[:SOURCE]"),
        "the same with a value from where a password comes from",
    ),
    (
        "encrypt",
        Flag,
        "encrypt the input with the public part of a key for RSA or SM2",
    ),
    ("decrypt", Flag, "decrypt it with the private key"),
    (
        "derive",
        Flag,
        "write what the key and that of -peerkey have in common",
    ),
    ("peerkey", Any("FILE"), "the public key of the other one"),
    ("peerform", Form, "the format of that"),
    (
        "encap",
        Flag,
        "make a secret for the owner of the key, and write what only that key opens",
    ),
    ("decap", Flag, "find that secret with the private key"),
    ("secret", Any("FILE"), "write the secret to this file"),
    (
        "kemop",
        Any("NAME"),
        "RSASVE for an RSA key and DHKEM for one of a curve, as without this",
    ),
    (
        "kdf",
        Any("NAME"),
        "make a key without -inkey: HKDF, TLS1-PRF, or scrypt",
    ),
    ("kdflen", Count, "how many bytes that has"),
    ("rev", Flag, "turn the input around"),
    ("hexdump", Flag, "write the result as hexadecimal digits"),
    ("asn1parse", Flag, "show the ASN.1 of the result"),
    ("config", Missing, ""),
];
const OLDER: &[Row] = &[
    ("sign", Flag, "sign the input with a private key"),
    (
        "verify",
        Flag,
        "take out what a signature signs, as it is done without any of these",
    ),
    ("encrypt", Flag, "encrypt the input with a public key"),
    ("decrypt", Flag, "decrypt it with a private key"),
    ("in", Any("FILE"), "read this file, and not standard input"),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    ("inkey", Any("FILE"), "the key"),
    (
        "keyform",
        Form,
        "the format of that: PEM, DER, or P12; any of them without this",
    ),
    (
        "passin",
        Any("SOURCE"),
        "where the password of the key comes from",
    ),
    ("pubin", Flag, "the key is a public one"),
    ("certin", Flag, "the key is that of a certificate"),
    ("pkcs", Flag, "pad as PKCS #1 v1.5 does, as without this"),
    ("oaep", Flag, "pad as PKCS #1 OAEP does, to encrypt"),
    ("raw", Flag, "do not pad: the input is as long as the key"),
    ("x931", Missing, ""),
    ("rev", Flag, "turn the input around"),
    ("hexdump", Flag, "write the result as hexadecimal digits"),
    ("asn1parse", Flag, "show the ASN.1 of the result"),
];
/// `openssl rsautl` (openssl-rsautl(1ssl)), which came before pkeyutl.
pub fn rsautl(args: &[OsString]) -> Result<()> {
    let tables = &[OLDER, SOURCES];
    let own = match Args::read("rsautl", tables, Rest::None, 0, args)? {
        Asked::Run(own) => {
            bu_sys::eprintln!(
                "The command rsautl was deprecated in version 3.0. Use 'pkeyutl' instead."
            );
            own
        }
        Asked::Help => {
            let about = "Sign, check, encrypt, or decrypt a small file with an RSA key. pkeyutl \
                         does the same, and\nmore.";
            return super::help("rsautl [OPTION]...", about, tables);
        }
    };
    let operation = own.last(&["sign", "verify", "encrypt", "decrypt"]);
    let operation = operation.unwrap_or("verify");
    let mode = match own.last(&["pkcs", "oaep", "raw"]) {
        Some("oaep") => "oaep",
        Some("raw") => "none",
        _ => "pkcs1",
    };
    let Some(path) = own.value("inkey") else {
        return fail("rsautl: The option -inkey has to name the key");
    };
    let [password, _] = files::passwords(own.text("passin").as_deref(), None)?;
    let (form, path) = (own.told_form("keyform"), Some(path));
    let mut private = None;
    let info = if own.has("certin") {
        let raw = keys::certificate(path, form, password.as_ref(), "certificate")?;
        bu_tls::x509::View::read(&raw)
            .map(|own| own.info.to_vec())
            .unwrap_or_default()
    } else if own.has("pubin") {
        keys::public(path, form, password.as_ref(), "private key of public key")?
    } else {
        let key = keys::private(path, form, password.as_ref(), "private key")?;
        private.insert(key).public()
    };
    if private.is_none() && ["sign", "decrypt"].contains(&operation) {
        return fail("A private key is needed for this operation");
    }
    let wrong = || fault("RSA operation error");
    let Some(kind @ Kind::Rsa(_)) = Kind::of(&info) else {
        return Err(wrong());
    };
    let options = Options {
        all: vec![format!("rsa_padding_mode:{mode}").into()],
        hidden: Vec::new(),
    };
    if operation.ends_with("crypt") {
        let opens = operation == "decrypt";
        return crypt(&own, &options, &info, private.as_ref(), opens).map_err(|own| {
            match own.text == failed().text {
                true => wrong(),
                false => own,
            }
        });
    }
    if mode == "oaep" {
        return fail("RSA operation error\nrsautl: OAEP is there to encrypt, and signs nothing");
    }
    let signs = operation == "sign";
    let how = How::read(&options.all, |text| options.bad(text), &kind, None, signs)?;
    let input = input(&own)?;
    let result = match (&private, operation, mode) {
        (Some(Private::Rsa(key)), "sign", "none") => {
            let fits = input.len() == key.bits().div_ceil(8);
            let own = fits.then(|| key.raw(&input)).flatten();
            bu_cipher::clear_stack();
            own
        }
        (Some(key), "sign", _) => sign(key, None, &how, &input)?,
        _ => recovered(&info, &how, &input),
    };
    write(&own, &result.ok_or_else(wrong)?, false)
}
/// More bytes than any digest has are none.
const LONGEST: usize = 64;

/// How an RSA key signs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Padding {
    Usual,
    Pss,
    None,
}
pub struct How {
    padding: Padding,
    /// The salt and the mask of RSASSA-PSS.
    wish: Wish,
    pub digest: Option<digests::Kind>,
    quantum: quantum::How,
    /// What a signature with SM2 hashes ahead of the message.
    pub front: Option<Vec<u8>>,
}
impl How {
    /// Read `options`, and tell of a bad one with `bad`. A digest that is known before stands.
    /// `signs` is false for a check.
    pub fn read(
        options: &[Cow<str>],
        bad: impl Fn(&str) -> super::Fault,
        kind: &Kind,
        digest: Option<digests::Kind>,
        signs: bool,
    ) -> Result<Self> {
        let mut how = Self {
            padding: match kind {
                Kind::Pss(..) => Padding::Pss,
                _ => Padding::Usual,
            },
            wish: Wish::default(),
            digest,
            quantum: quantum::How::default(),
            front: None,
        };
        if let (None, Kind::Pss(_, only @ Some(_))) = (digest, kind) {
            how.digest = Some(pss::digest(*only)?);
        }
        if let Kind::Sm2(point) = kind {
            how.sm2(point, options, &bad)?;
            return Ok(how);
        }
        let is_rsa = matches!(kind, Kind::Rsa(_));
        for text in options {
            let bad = || Err(bad(text));
            let Some((name, value)) = text.split_once(':') else {
                return bad();
            };
            if let Kind::Quantum(set) = kind {
                if how.against(*set, name, value).is_none() {
                    return bad();
                }
                continue;
            }
            match (name, value) {
                ("digest", _) if digest.is_none() => {
                    match digests::named(value).filter(|own| kind.allows(*own)) {
                        Some(own) => how.digest = Some(own),
                        None => return bad(),
                    }
                }
                ("rsa_padding_mode", "pkcs1") if is_rsa => how.padding = Padding::Usual,
                ("rsa_padding_mode", "pss") if how.padding == Padding::Pss || is_rsa => {
                    how.padding = Padding::Pss;
                }
                ("rsa_padding_mode", "none") if is_rsa => how.padding = Padding::None,
                ("rsa_padding_mode", "oaep" | "x931") if is_rsa => {
                    return fail(format!("The padding {value} is not built"));
                }
                ("rsa_pss_saltlen" | "rsa_mgf1_md", _) if how.padding == Padding::Pss => {
                    let taken = how.wish.take(name, value).is_some();
                    let fits = match kind {
                        Kind::Pss(_, Some(only)) => how.wish.fits(*only, signs),
                        _ => true,
                    };
                    if !taken || !fits {
                        return bad();
                    }
                }
                _ => return bad(),
            }
        }
        if how.digest.is_some_and(|own| !own.is_signed()) {
            return fail("A signature with this digest is not built");
        }
        Ok(how)
    }
    /// The options for a key for SM2. Only a message, and no digest, goes with an identifier.
    fn sm2(
        &mut self,
        point: &[u8],
        options: &[Cow<str>],
        bad: &impl Fn(&str) -> super::Fault,
    ) -> Result<()> {
        let mut id = Vec::new();
        for text in options {
            let own = text.split_once(':');
            let is_sm3 = own.is_some_and(|(name, value)| {
                name == "digest" && digests::named(value) == Some(digests::SM3)
            });
            if is_sm3 {
                continue;
            }
            let own = own.filter(|_| self.digest.is_some());
            let own = own.and_then(|(name, value)| super::make::identifier(name, value));
            id = own.ok_or_else(|| bad(text))?;
        }
        if self.digest.is_some() {
            let long = || fault("The identifier of a signer has at most 8190 bytes");
            self.front = Some(sm2::front(&id, point).ok_or_else(long)?);
        }
        self.digest = Some(digests::SM3);
        Ok(())
    }
    /// Take an option for a key against quantum computers.
    fn against(&mut self, set: Set, name: &str, value: &str) -> Option<()> {
        let raw = match name.starts_with("hex") {
            true => generate::hex(value)?,
            false => value.as_bytes().to_vec(),
        };
        let flag = || match value {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        };
        match name {
            "context-string" | "hexcontext-string" if raw.len() < 256 => {
                self.quantum.context = raw;
            }
            "message-encoding" => self.quantum.plain = !flag()?,
            "deterministic" => self.quantum.settled = flag()?,
            "mu" if matches!(set, Set::Lattice(_)) => self.quantum.short = flag()?,
            "test-entropy" | "hextest-entropy" if raw.len() == set.noise() => {
                self.quantum.chosen = Some(raw);
            }
            _ => return None,
        }
        Some(())
    }
    /// Without a digest RSASSA-PSS takes SHA-1. None for what has no digest, and when there is no
    /// room for the salt.
    pub fn algorithm(&self, own: &Kind) -> Option<Algorithm> {
        match (own, self.padding) {
            (Kind::Edwards(name), _) => Some(Algorithm::Edwards(*name)),
            (Kind::Quantum(set), _) => Some(Algorithm::Quantum(*set)),
            (Kind::Sm2(_), _) => Some(Algorithm::Sm2),
            (Kind::Curve, _) => Some(Algorithm::Ec(self.digest.map_or(256, |own| own.bits))),
            (Kind::Rsa(size), Padding::Pss) => {
                let digest = self.digest.unwrap_or(digests::SHA1);
                let own = self.wish.terms(digest.bits, *size, None);
                own.map(Algorithm::Pss)
            }
            (Kind::Pss(size, only), _) => {
                let own = self.wish.terms(self.digest?.bits, *size, *only);
                own.map(Algorithm::Pss)
            }
            (Kind::Rsa(_), Padding::None) => None,
            (Kind::Rsa(_), _) => self.digest.map(|own| Algorithm::Pkcs1(own.bits)),
            (Kind::Dsa, _) => Some(Algorithm::Dsa(self.digest.map_or(256, |own| own.bits))),
            (Kind::Exchange, _) => None,
        }
    }
    /// The size that the input has to have.
    fn size(&self) -> Option<usize> {
        let pss = (self.padding == Padding::Pss).then_some(digests::SHA1);
        self.digest.or(pss).map(|own| own.bits / 8)
    }
}
pub enum Kind {
    /// With the bits of its modulus.
    Rsa(usize),
    /// The same for RSASSA-PSS alone, and what it may sign.
    Pss(usize, Option<Terms>),
    Curve,
    /// One for SM2, with its public point.
    Sm2(Vec<u8>),
    Edwards(bu_cipher::edwards::Name),
    Dsa,
    /// One against quantum computers that signs.
    Quantum(Set),
    /// One that signs nothing.
    Exchange,
}
impl Kind {
    pub fn of(info: &[u8]) -> Option<Self> {
        Some(match Public::read(info)? {
            Public::Rsa(n, _) => Self::Rsa(keys::bits(n)),
            Public::Pss(n, _, only) => Self::Pss(keys::bits(n), only),
            Public::Curve(name @ ec::Name::Sm2, point) => {
                Self::Sm2(name.whole(point).unwrap_or_else(|| point.to_vec()))
            }
            Public::Curve(..) => Self::Curve,
            Public::Edwards(name, _) => Self::Edwards(name),
            Public::Field(own, _) if own.kind == field::Kind::Dsa => Self::Dsa,
            Public::Quantum(set, _) if set.signs() => Self::Quantum(set),
            Public::Exchange(_) | Public::Longer(_) | Public::Field(..) | Public::Quantum(..) => {
                Self::Exchange
            }
        })
    }
    /// Whether a key signs with this digest.
    pub fn allows(&self, digest: digests::Kind) -> bool {
        match self {
            Self::Pss(size, Some(only)) => {
                let fits = Wish::default().terms(digest.bits, *size, Some(*only));
                digest.is_signed() && fits.is_some()
            }
            Self::Sm2(_) => digest == digests::SM3,
            _ => true,
        }
    }
    /// Whether it signs whole messages, and hashes them by itself.
    pub fn is_whole(&self) -> bool {
        matches!(self, Self::Edwards(_) | Self::Quantum(_))
    }
}

pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[OPTIONS, SOURCES];
    let own = match Args::read("pkeyutl", tables, Rest::None, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Make or check the signature of a digest, or of a file with -rawin, or \
                         find what two\nkeys have in common.";
            return super::help("pkeyutl [OPTION]...", about, tables);
        }
    };
    let operations = [
        "sign",
        "verify",
        "verifyrecover",
        "encrypt",
        "decrypt",
        "derive",
        "encap",
        "decap",
    ];
    let operation = own.last(&operations).unwrap_or("sign");
    let options = Options::read(&own)?;
    if own.has("kdf") {
        return made(&own, &options);
    }
    let (checks, takes_out) = (operation == "verify", operation == "verifyrecover");
    let signs = operation == "sign";
    let Some(path) = own.value("inkey") else {
        return Err(own.wrong("no private key given (-inkey parameter)."));
    };
    if (own.has("rawin") || own.has("digest")) && !signs && !checks {
        return Err(own.wrong("-digest and -rawin can only be used with -sign or -verify"));
    }
    let stuck = |own: super::Fault| fault(format!("{}\npkeyutl: Error loading key", own.text));
    let password = files::passwords(own.text("passin").as_deref(), None).map_err(|own| {
        stuck(fault(
            own.text.replace("getting passwords", "getting password"),
        ))
    });
    let [password, _] = password?;
    let (form, path) = (own.told_form("keyform"), Some(path));
    let is_public = own.has("pubin") || own.has("certin");
    if is_public && ["sign", "decrypt", "derive", "decap"].contains(&operation) {
        return Err(stuck(fault("A private key is needed for this operation")));
    }
    let (mut private, info) = (
        None,
        if own.has("certin") {
            let raw = keys::certificate(path, form, password.as_ref(), "certificate");
            let raw = raw.map_err(stuck)?;
            bu_tls::x509::View::read(&raw)
                .map(|own| own.info.to_vec())
                .unwrap_or_default()
        } else if is_public {
            keys::public(path, form, password.as_ref(), "public key").map_err(stuck)?
        } else {
            Vec::new()
        },
    );
    let info = if is_public {
        info
    } else {
        let key = keys::private(path, form, password.as_ref(), "private key");
        let key = key.map_err(stuck)?;
        let info = key.public();
        private = Some(key);
        info
    };
    let Some(kind) = Kind::of(&info) else {
        return fail("pkeyutl: Error loading key");
    };
    match (operation, &private) {
        ("derive", Some(key)) => return derive(&own, &options, key, &kind),
        ("encap", _) => return encap(&own, &options, &info),
        ("decap", Some(key)) => return decap(&own, &options, key),
        _ => {}
    }
    if operation.ends_with("crypt") {
        return crypt(
            &own,
            &options,
            &info,
            private.as_ref(),
            operation == "decrypt",
        );
    }
    let is_rsa = matches!(kind, Kind::Rsa(_));
    if takes_out && !is_rsa {
        return fail("pkeyutl: -verifyrecover can be used only with RSA");
    }
    if matches!(kind, Kind::Exchange) {
        return fail(UNFIT);
    }
    let whole = kind.is_whole();
    if whole && own.has("digest") {
        let name = keys::kind_name(&info);
        return fail(format!(
            "pkeyutl: -digest (prehash) is not supported with {name}"
        ));
    }
    let raw_in = whole || own.has("rawin") || own.has("digest");
    if raw_in && own.has("rev") {
        return Err(own.wrong("-rev cannot be used with raw input"));
    }
    let digest = match own.text("digest").map(|own| digests::named(&own)) {
        _ if !raw_in || whole => None,
        None => Some(match kind {
            Kind::Pss(_, only) => pss::digest(only)?,
            Kind::Sm2(_) => digests::SM3,
            _ => digests::SHA256,
        }),
        Some(own) => match own.filter(|own| kind.allows(*own)) {
            None => return fail(UNFIT),
            own => own,
        },
    };
    let how = How::read(&options.all, |text| options.bad(text), &kind, digest, signs)?;
    let signature = match (checks, own.value("sigfile")) {
        (true, None) => return fail("pkeyutl: No signature file specified for verify"),
        (false, Some(_)) => return fail(NO_SIGNATURE),
        (_, None) => Vec::new(),
        (_, Some(path)) => files::read(Some(path)).or_else(|_| {
            fail(format!(
                "Can't open signature file {}",
                path.to_string_lossy()
            ))
        })?,
    };
    let mut input = input(&own)?;
    if let (true, Some(digest)) = (raw_in && !whole, how.digest) {
        input = digest.of(&[how.front.as_deref().unwrap_or_default(), &input]);
    }
    if !whole && !takes_out && input.len() > LONGEST {
        let size = input.len();
        let text = "Error: The non-raw input data length";
        return fail(format!(
            "{text} {size} is too long - max supported hashed size is {LONGEST}"
        ));
    }
    let algorithm = how.algorithm(&kind);
    if checks {
        let good = check(&info, algorithm, &how, &input, &signature);
        let mut out = Out::open("pkeyutl", own.value("out"))?;
        out.line(match good {
            true => "Signature Verified Successfully",
            false => "Signature Verification Failure",
        });
        out.close()?;
        return if good { Ok(()) } else { fail("") };
    }
    let result = match (&private, takes_out) {
        (Some(key), false) => sign(key, algorithm, &how, &input)?.ok_or_else(failed)?,
        _ => recovered(&info, &how, &input).ok_or_else(failed)?,
    };
    write(&own, &result, false)
}
const UNFIT: &str = "pkeyutl: Error initializing context";
const NO_SIGNATURE: &str = "pkeyutl: Signature file specified for non verify";
fn failed() -> super::Fault {
    fault("Public Key operation error")
}
/// The values of -pkeyopt and -pkeyopt_passin, in their order.
struct Options<'a> {
    all: Vec<Cow<'a, str>>,
    /// Those that no message shows whole.
    hidden: Vec<String>,
}
impl Drop for Options<'_> {
    fn drop(&mut self) {
        for own in std::mem::take(&mut self.hidden) {
            drop(Secret(own.into_bytes()));
        }
    }
}
impl<'a> Options<'a> {
    fn read(own: &'a Args) -> Result<Self> {
        let (mut all, mut hidden) = (Vec::new(), Vec::new());
        for (name, value) in &own.given {
            let value = value.to_string_lossy();
            match *name {
                "pkeyopt" => all.push(value),
                "pkeyopt_passin" => {
                    let secret = match value.split_once(':') {
                        Some((_, source)) => {
                            files::passwords(Some(source), None).map_err(|own| {
                                let word = value.split(':').next().unwrap_or_default();
                                fault(format!("{}\nfailed to get '{word}'", own.text))
                            })?[0]
                                .take()
                        }
                        None => Some(files::ask(&format!("Enter {value}: "), false)?),
                    };
                    let word = value.split(':').next().unwrap_or_default();
                    let secret = secret.unwrap_or(Secret(Vec::new()));
                    let whole = format!("{word}:{}", String::from_utf8_lossy(&secret.0));
                    hidden.push(whole.clone());
                    all.push(whole.into());
                }
                _ => {}
            }
        }
        Ok(Self { all, hidden })
    }
    fn bad(&self, text: &str) -> super::Fault {
        let (name, _) = text.split_once(':').unwrap_or((text, ""));
        let secret = ["key", "secret", "pass", "ikme"].iter();
        let is_hidden = self.hidden.iter().any(|own| own == text);
        let shown = match is_hidden || secret.into_iter().any(|own| name.ends_with(own)) {
            true => name,
            false => text,
        };
        fault(format!("pkeyutl: Can't set parameter \"{shown}\":"))
    }
    /// The first one, which an operation without options does not take.
    fn none(&self) -> Result<()> {
        match self.all.first() {
            Some(text) => Err(self.bad(text)),
            None => Ok(()),
        }
    }
}
fn input(own: &Args) -> Result<Vec<u8>> {
    let path = own.value("in");
    let mut input = files::read(path).or_else(|e| {
        let (name, why) = (keys::shown(path), bu_diag::file_error(&e));
        fail(format!("Can't open \"{name}\" for reading, {why}"))
    })?;
    if own.has("rev") {
        input.reverse();
    }
    Ok(input)
}
/// A key from a secret or a password, without a key of two parts.
fn made(own: &Args, options: &Options) -> Result<()> {
    let name = own.text("kdf").unwrap_or_default();
    let Some(size) = own.number("kdflen") else {
        return Err(own.wrong("no KDF length given (-kdflen parameter)."));
    };
    let known = ["hkdf", "tls1-prf", "scrypt", "id-scrypt"];
    let kind = match known.contains(&&name.to_ascii_lowercase()[..]) {
        true => kdf::Kind::named(&name)?,
        false => None,
    };
    let Some(kind) = kind else {
        return fail(format!("The given KDF \"{name}\" is unknown.\n{UNFIT}"));
    };
    let mut told = kdf::Told::new(kind);
    for text in &options.all {
        let Some((word, value)) = text.split_once(':') else {
            return Err(options.bad(text));
        };
        let word = match word {
            "md" => "digest",
            "N" => "n",
            "max_mem_bytes" => "maxmem_bytes",
            own => own,
        };
        let whole = Secret(format!("{word}:{value}").into_bytes());
        let taken = told.take(std::str::from_utf8(&whole.0).unwrap_or_default());
        taken.map_err(|_| options.bad(text))?;
    }
    let size = usize::try_from(size).ok().filter(|own| *own > 0);
    let size = size.filter(|own| *own as i64 <= kdf::MOST);
    match size.and_then(|size| told.make(size)) {
        Some(key) => write(own, &key.0, true),
        None => fail("Key derivation failed"),
    }
}

/// How RSA encrypts.
struct Sealing {
    padding: Option<Hashes>,
    /// Without any padding.
    bare: bool,
    /// One for signatures, which nothing is encrypted with.
    unfit: bool,
    label: Vec<u8>,
    /// Whether a wrong padding gives a text that means nothing, and no error.
    quiet: bool,
}
/// The digest of RSAES-OAEP, and the one for its mask.
type Hashes = [usize; 2];
impl Sealing {
    fn read(options: &Options) -> Result<Self> {
        let mut own = Self {
            padding: None,
            bare: false,
            unfit: false,
            label: Vec::new(),
            quiet: true,
        };
        let (mut digest, mut mask) = (None, None);
        for text in &options.all {
            let bad = || Err(options.bad(text));
            let Some((name, value)) = text.split_once(':') else {
                return bad();
            };
            let known = || match digests::named(value) {
                None => Err(options.bad(text)),
                Some(own) if !own.is_signed() => {
                    fail(format!("Encryption with the digest {value} is not built"))
                }
                Some(own) => Ok(Some(own.bits)),
            };
            match (name, value) {
                ("rsa_padding_mode", "pkcs1" | "oaep" | "none" | "pss" | "x931") => {
                    own.padding = (value == "oaep").then_some([160; 2]);
                    own.bare = value == "none";
                    own.unfit = ["pss", "x931"].contains(&value);
                }
                ("rsa_oaep_md", _) => digest = known()?,
                ("rsa_mgf1_md", _) => mask = known()?,
                ("digest", _) if digests::named(value).is_some() => {}
                ("rsa_oaep_label", _) => match generate::hex(value) {
                    Some(label) => own.label = label,
                    None => return bad(),
                },
                ("rsa_pkcs1_implicit_rejection", "0" | "1") => own.quiet = value == "1",
                _ => return bad(),
            }
        }
        if let Some(own) = &mut own.padding {
            let first = digest.unwrap_or(own[0]);
            *own = [first, mask.unwrap_or(first)];
        }
        Ok(own)
    }
}
fn crypt(
    own: &Args,
    options: &Options,
    info: &[u8],
    private: Option<&Private>,
    opens: bool,
) -> Result<()> {
    let (n, e) = match Public::read(info) {
        Some(Public::Rsa(n, e)) => (n, e),
        Some(Public::Curve(name @ ec::Name::Sm2, point)) => {
            let point = name.whole(point).unwrap_or_else(|| point.to_vec());
            return crypt_sm2(own, options, &point, private.filter(|_| opens));
        }
        _ => return fail(UNFIT),
    };
    let how = Sealing::read(options)?;
    if own.has("sigfile") {
        return fail(NO_SIGNATURE);
    }
    let input = Secret(input(own)?);
    if how.unfit {
        return Err(failed());
    }
    let oaep = |[hash, mask]: Hashes| Oaep {
        hash,
        mask,
        label: &how.label,
    };
    let result = if let (true, Some(Private::Rsa(key))) = (opens, private) {
        let own = match how.padding {
            Some(own) => key.open_oaep(&input.0, oaep(own)),
            None if how.bare => key.raw(&input.0),
            None if how.quiet => key.decrypt_quietly(&input.0),
            None => key.decrypt(&input.0),
        };
        bu_cipher::clear_stack();
        own
    } else {
        let [n, e] = [n, e].map(|own| {
            let zeros = own.iter().take_while(|b| **b == 0).count();
            &own[zeros..]
        });
        let own = match how.padding {
            Some(own) => rsa::seal_oaep(n, e, &input.0, oaep(own)),
            None if how.bare => Ok(rsa::seal_raw(n, e, &input.0)),
            None => rsa::seal(n, e, &input.0),
        };
        own.map_err(|_| super::make::no_random())?
    };
    let result = Secret(result.ok_or_else(failed)?);
    write(own, &result.0, false)
}
/// Encrypt with SM2, or decrypt with the private key.
fn crypt_sm2(own: &Args, options: &Options, point: &[u8], private: Option<&Private>) -> Result<()> {
    let mut digest = digests::SM3;
    for text in &options.all {
        let named = text.strip_prefix("digest:").and_then(digests::named);
        digest = named
            .filter(|own| !own.is_long())
            .ok_or_else(|| options.bad(text))?;
    }
    if own.has("sigfile") {
        return fail(NO_SIGNATURE);
    }
    let input = Secret(input(own)?);
    let hash = |parts: &[&[u8]]| digest.of(parts);
    let result = match private {
        Some(Private::Curve(ec::Name::Sm2, key)) => sm2::open(&**key, &input.0, &hash),
        _ => sm2::seal(point, &input.0, &hash).map_err(|_| super::make::no_random())?,
    };
    bu_cipher::clear_stack();
    let result = Secret(result.ok_or_else(failed)?);
    write(own, &result.0, false)
}
/// The way that -kemop names, if the key has it.
fn fits_key(own: &Args, info: &[u8]) -> bool {
    let name = own.text("kemop");
    let is = |usual: &str| {
        name.as_deref()
            .is_none_or(|own| own.eq_ignore_ascii_case(usual))
    };
    match Public::read(info) {
        Some(Public::Rsa(..)) => is("RSASVE"),
        Some(Public::Quantum(Set::Kem(_), _)) => true,
        Some(Public::Curve(curve, _)) => kem::Group::Curve(curve).is_known() && is("DHKEM"),
        Some(Public::Exchange(_) | Public::Longer(_)) => is("DHKEM"),
        _ => false,
    }
}
/// Make a secret for the owner of a public key.
fn encap(own: &Args, options: &Options, info: &[u8]) -> Result<()> {
    let Some(path) = own.value("secret") else {
        return fail("KEM-based shared-secret derivation requires the '-secret <file>' option");
    };
    let Some(key) = Public::read(info).filter(|_| fits_key(own, info)) else {
        return fail(UNFIT);
    };
    let mut chosen = None;
    for text in &options.all {
        let value = match (&key, text.split_once(':')) {
            (Public::Rsa(..), _) => None,
            (_, Some(("ikme", own))) => Some(own.as_bytes().to_vec()),
            (_, Some(("hexikme", own))) => generate::hex(own),
            _ => None,
        };
        let is_kem = matches!(key, Public::Quantum(..));
        let value = value.filter(|own| !is_kem || own.len() == 32);
        chosen = Some(value.ok_or_else(|| options.bad(text))?);
    }
    let pair = |group: kem::Group, public: &[u8]| {
        // With too few bytes the secret would be no secret.
        if chosen.as_ref().is_some_and(|own| own.len() < group.size()) {
            return Ok(None);
        }
        group.encap(public, chosen.as_deref())
    };
    let result = match key {
        Public::Rsa(n, e) => {
            let [n, e] = [n, e].map(|own| {
                let zeros = own.iter().take_while(|b| **b == 0).count();
                &own[zeros..]
            });
            rsa::encap(n, e)
        }
        Public::Quantum(Set::Kem(rank), public) => {
            let seed = match &chosen {
                None => bu_cipher::random::<32>().map(Some),
                Some(own) => Ok(own[..].try_into().ok()),
            };
            seed.map(|seed| {
                let mut seed = seed?;
                let own = mlkem::seal(rank, public, &seed);
                bu_sys::wipe(&mut seed);
                bu_cipher::clear_stack();
                own.map(|own| [own.1, own.0.to_vec()])
            })
        }
        Public::Curve(curve, point) => {
            let whole = curve.whole(point);
            pair(kem::Group::Curve(curve), whole.as_deref().unwrap_or(point))
        }
        Public::Exchange(point) => pair(kem::Group::X25519, point),
        Public::Longer(point) => pair(kem::Group::X448, point),
        _ => return fail(UNFIT),
    };
    let result = result.map_err(|_| super::make::no_random())?;
    let [sealed, secret] = result.ok_or_else(failed)?;
    let secret = Secret(secret);
    let mut outs = Outs::default();
    let first = outs.open("pkeyutl", own.value("out"))?;
    let second = outs.open("pkeyutl", Some(path))?;
    outs[first].add(shown(own, &sealed)?.0.as_slice());
    outs[second].secret(&secret.0);
    outs.close()
}
/// Find it again.
fn decap(own: &Args, options: &Options, key: &Private) -> Result<()> {
    if own.has("out") && own.has("secret") {
        return fail(
            "pkeyutl: Decapsulation produces only a shared secret and no output. The '-out' \
             option is not applicable.",
        );
    }
    if !fits_key(own, &key.public()) {
        return fail(UNFIT);
    }
    options.none()?;
    let input = input(own)?;
    let secret = match key {
        Private::Rsa(key) => key.decap(&input),
        Private::Quantum(quantum::Own::Kem(key)) => key.open(&input).map(|own| own.to_vec()),
        _ => kem::decap(key, &input),
    };
    bu_cipher::clear_stack();
    let secret = Secret(secret.ok_or_else(failed)?);
    let mut out = Out::open("pkeyutl", own.value("secret").or(own.value("out")))?;
    out.secret(&shown(own, &secret.0)?.0);
    out.close()
}
/// The result as the options want it.
fn shown(own: &Args, result: &[u8]) -> Result<Secret> {
    if own.has("asn1parse") {
        return match asn1parse::listed(result, true) {
            Some(own) => Ok(Secret(own.into())),
            None => fail("The result is no ASN.1"),
        };
    }
    Ok(Secret(match own.has("hexdump") {
        true => text::dump(result, 16, 0).into_bytes(),
        false => result.to_vec(),
    }))
}
fn write(own: &Args, result: &[u8], is_secret: bool) -> Result<()> {
    let mut out = Out::open("pkeyutl", own.value("out"))?;
    let result = shown(own, result)?;
    match is_secret {
        true => out.secret(&result.0),
        false => out.add(&result.0),
    }
    out.close()
}
/// Write what a key and the public one of someone else have in common.
fn derive(own: &Args, options: &Options, key: &Private, kind: &Kind) -> Result<()> {
    let path = own.value("peerkey");
    let Some(name) = path.map(|own| own.to_string_lossy()) else {
        return Err(own.wrong("missing -peerkey option for -derive operation."));
    };
    let is_kem = matches!(key, Private::Quantum(_));
    if is_kem || !matches!(kind, Kind::Curve | Kind::Exchange) {
        return fail(UNFIT);
    }
    let bad = "pkeyutl: Error setting up peer key";
    let form = own.told_form("peerform");
    let peer = keys::public(path, form, None, "private key of peer key");
    let peer = peer.or_else(|own| {
        let text = own.text;
        fail(format!("{text}\nError reading peer key {name}\n{bad}"))
    })?;
    options.none()?;
    let [mine, other] = [&key.public(), &peer].map(|own| keys::kind_name(own));
    if mine != other {
        return fail(format!(
            "Type of peer public key: {other} does not match type of private key: {mine}\n{bad}"
        ));
    }
    match keys::shared(key, &peer) {
        Some(result) => write(own, &result.0, true),
        None => fail(bad),
    }
}
pub fn sign(
    key: &Private,
    algorithm: Option<Algorithm>,
    how: &How,
    input: &[u8],
) -> Result<Option<Vec<u8>>> {
    if let Some(algorithm @ Algorithm::Edwards(_)) = algorithm {
        return keys::sign(key, algorithm, input).map(Some);
    }
    if let Private::Quantum(own) = key {
        let own = own.sign(input, &how.quantum);
        return own.map_err(|_| super::make::no_random());
    }
    if how.padding == Padding::None || how.size().is_some_and(|own| own != input.len()) {
        // The bytes of a digest are never as many as those of an RSA key.
        return Ok(None);
    }
    if algorithm.is_none() && how.padding == Padding::Pss {
        return Ok(None);
    }
    let Some(algorithm) = algorithm else {
        // Without a digest the bytes stand in the padding as they are.
        let Private::Rsa(own) = key else {
            return Ok(None);
        };
        let size = own.bits().div_ceil(8);
        let signature = (input.len() + 11 <= size).then(|| own.sign(&filled(input, size)));
        bu_cipher::clear_stack();
        return Ok(signature);
    };
    key.sign_digest(algorithm, input)
        .map_err(|_| super::make::no_random())
}
pub fn check(
    info: &[u8],
    algorithm: Option<Algorithm>,
    how: &How,
    input: &[u8],
    signature: &[u8],
) -> bool {
    if let Some(Public::Quantum(set, public)) = Public::read(info) {
        return quantum::verify(set, public, input, signature, &how.quantum);
    }
    let info = &keys::formed(info, false);
    let Some(key) = key(info) else {
        return false;
    };
    let Some(algorithm) = algorithm else {
        let usual = how.padding != Padding::Pss;
        return usual && recovered(info, how, signature).is_some_and(|own| own == input);
    };
    if matches!(algorithm, Algorithm::Edwards(_)) {
        return key.made(algorithm, input, signature);
    }
    if how.size().is_some_and(|own| own != input.len()) {
        return false;
    }
    let Algorithm::Pss(terms) = algorithm else {
        return key.made_digest(algorithm, input, signature, Salt::ANY);
    };
    let only = match Kind::of(info) {
        Some(Kind::Pss(_, only)) => only,
        _ => None,
    };
    let salt = match (how.wish.salt, only) {
        (Length::Auto | Length::Short, Some(only)) => Salt::From(only.salt),
        (Length::Unsaid | Length::Auto | Length::Short, None) => Salt::ANY,
        _ => Salt::Of(terms.salt),
    };
    key.made_digest(algorithm, input, signature, salt)
}
/// What an RSA signature signs, without its padding, and without the name of the digest when that
/// is told.
fn recovered(info: &[u8], how: &How, signature: &[u8]) -> Option<Vec<u8>> {
    let whole = key(info)?.recovered(signature)?;
    if how.padding == Padding::None {
        return Some(whole);
    }
    let rest = whole.strip_prefix(&[0, 1])?;
    let fill = rest.iter().take_while(|b| **b == 255).count();
    let own = rest[fill..].strip_prefix(&[0]).filter(|_| fill >= 8)?;
    let Some(kind) = how.digest else {
        return Some(own.to_vec());
    };
    let value = own.get(own.len().checked_sub(kind.bits / 8)?..)?;
    let want = bu_cipher::signature::pkcs1(kind.bits, value, whole.len());
    (want == whole).then(|| value.to_vec())
}
