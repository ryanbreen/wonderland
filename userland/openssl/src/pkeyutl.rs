//! `openssl pkeyutl` (openssl-pkeyutl(1ssl)): signatures of digests and of whole files.
use super::{
    args::{Any, Args, Asked, Flag, Form, Missing, Rest, Row, SOURCES},
    asn1parse, digests, fail, fault,
    files::{self, Out},
    keys::{self, Public},
    text, Result,
};
use bu_cipher::{
    field,
    private::Private,
    signature::{filled, Algorithm, Salt},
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
        "the digest to make of it, which is SHA-256 without this",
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
        "digest, rsa_padding_mode, or rsa_pss_saltlen",
    ),
    (
        "derive",
        Flag,
        "write what the key and that of -peerkey have in common",
    ),
    ("peerkey", Any("FILE"), "the public key of the other one"),
    ("peerform", Form, "the format of that"),
    ("rev", Flag, "turn the input around"),
    ("hexdump", Flag, "write the result as hexadecimal digits"),
    ("asn1parse", Flag, "show the ASN.1 of the result"),
    ("encrypt", Missing, ""),
    ("decrypt", Missing, ""),
    ("encap", Missing, ""),
    ("decap", Missing, ""),
    ("kdf", Missing, ""),
    ("kdflen", Missing, ""),
    ("kemop", Missing, ""),
    ("secret", Missing, ""),
    ("pkeyopt_passin", Missing, ""),
    ("config", Missing, ""),
];
/// More bytes than any digest has are none.
const LONGEST: usize = 64;

/// How an RSA key signs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Padding {
    Usual,
    Pss,
}
pub struct How {
    padding: Padding,
    salt: Length,
    digest: Option<digests::Kind>,
}
/// The salt of RSASSA-PSS.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Length {
    /// As long as the digest to sign, and any to check.
    Unsaid,
    Digest,
    Most,
    Auto,
    Of(usize),
}
impl How {
    /// Read `options`, and tell of a bad one with `bad`. A digest that is known before stands.
    pub fn read(
        options: &[Cow<str>],
        bad: impl Fn(&str) -> super::Fault,
        is_rsa: bool,
        digest: Option<digests::Kind>,
    ) -> Result<Self> {
        let mut how = Self {
            padding: Padding::Usual,
            salt: Length::Unsaid,
            digest,
        };
        for text in options {
            let bad = || Err(bad(text));
            let Some((name, value)) = text.split_once(':') else {
                return bad();
            };
            match (name, value) {
                ("digest", _) if digest.is_none() => match digests::named(value) {
                    Some(own) => how.digest = Some(own),
                    None => return bad(),
                },
                ("rsa_padding_mode", "pkcs1") if is_rsa => how.padding = Padding::Usual,
                ("rsa_padding_mode", "pss") if is_rsa => how.padding = Padding::Pss,
                ("rsa_padding_mode", "none" | "oaep" | "x931") if is_rsa => {
                    return fail(format!("The padding {value} is not built"));
                }
                ("rsa_pss_saltlen", _) if how.padding == Padding::Pss => {
                    how.salt = match value {
                        "digest" | "-1" => Length::Digest,
                        "auto" | "-2" => Length::Auto,
                        "max" | "-3" => Length::Most,
                        "auto-digestmax" | "-4" => Length::Unsaid,
                        own => match own.parse() {
                            Ok(own) => Length::Of(own),
                            Err(_) => return bad(),
                        },
                    };
                }
                ("rsa_mgf1_md", _) if how.padding == Padding::Pss => {
                    let same = digests::named(value).map(|own| own.name);
                    if same != Some(how.digest.unwrap_or(digests::SHA1).name) {
                        return fail("Another digest for the mask is not built");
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
    /// Without a digest RSASSA-PSS takes SHA-1.
    pub fn algorithm(&self, own: &Kind) -> Option<Algorithm> {
        match (own, self.padding) {
            (Kind::Edwards(name), _) => Some(Algorithm::Edwards(*name)),
            (Kind::Curve, _) => Some(Algorithm::Ec(self.digest.map_or(256, |own| own.bits))),
            (Kind::Rsa(_), Padding::Pss) => {
                Some(Algorithm::Pss(self.digest.unwrap_or(digests::SHA1).bits))
            }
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
    Curve,
    Edwards(bu_cipher::edwards::Name),
    Dsa,
    /// One that signs nothing.
    Exchange,
}
impl Kind {
    pub fn of(info: &[u8]) -> Option<Self> {
        Some(match Public::read(info)? {
            Public::Rsa(n, ..) => Self::Rsa(keys::bits(n)),
            Public::Curve(..) => Self::Curve,
            Public::Edwards(name, _) => Self::Edwards(name),
            Public::Field(own, _) if own.kind == field::Kind::Dsa => Self::Dsa,
            Public::Exchange(_) | Public::Longer(_) | Public::Field(..) => Self::Exchange,
        })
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
    let (checks, takes_out) = (own.has("verify"), own.has("verifyrecover"));
    let derives = own.has("derive");
    let signs = !checks && !takes_out;
    let Some(path) = own.value("inkey") else {
        return Err(own.wrong("no private key given (-inkey parameter)."));
    };
    let stuck = |own: super::Fault| fault(format!("{}\npkeyutl: Error loading key", own.text));
    let password = files::passwords(own.text("passin").as_deref(), None).map_err(|own| {
        stuck(fault(
            own.text.replace("getting passwords", "getting password"),
        ))
    });
    let [password, _] = password?;
    let (form, path) = (own.told_form("keyform"), Some(path));
    let is_public = own.has("pubin") || own.has("certin");
    if is_public && signs {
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
    if let (Some(key), true) = (&private, derives) {
        return derive(&own, key, &kind);
    }
    let is_rsa = matches!(kind, Kind::Rsa(_));
    if takes_out && !is_rsa {
        return fail("pkeyutl: -verifyrecover can be used only with RSA");
    }
    if matches!(kind, Kind::Exchange) {
        return fail("pkeyutl: Error initializing context");
    }
    // The curves of RFC 8032 hash the whole text by themselves.
    let whole = matches!(kind, Kind::Edwards(_));
    if whole && own.has("digest") {
        return fail("pkeyutl: -digest (prehash) is not supported with ED25519");
    }
    let raw_in = (own.has("rawin") || own.has("digest")) && !takes_out;
    if raw_in && own.has("rev") {
        return Err(own.wrong("-rev cannot be used with raw input"));
    }
    let digest = match own.text("digest").map(|own| digests::named(&own)) {
        _ if !raw_in || whole => None,
        None => Some(digests::SHA256),
        Some(None) => return fail("pkeyutl: Error initializing context"),
        Some(own) => own,
    };
    let bad = |text: &str| fault(format!("pkeyutl: Can't set parameter \"{text}\":"));
    let how = How::read(&own.all("pkeyopt"), bad, is_rsa, digest)?;
    let signature = match (checks, own.value("sigfile")) {
        (true, None) => return fail("pkeyutl: No signature file specified for verify"),
        (false, Some(_)) => return fail("pkeyutl: Signature file specified for non verify"),
        (_, None) => Vec::new(),
        (_, Some(path)) => files::read(Some(path)).or_else(|_| {
            fail(format!(
                "Can't open signature file {}",
                path.to_string_lossy()
            ))
        })?,
    };
    let path = own.value("in");
    let mut input = files::read(path).or_else(|e| {
        let (name, why) = (keys::shown(path), bu_diag::file_error(&e));
        fail(format!("Can't open \"{name}\" for reading, {why}"))
    })?;
    if own.has("rev") {
        input.reverse();
    }
    if let (true, Some(digest)) = (raw_in && !whole, how.digest) {
        input = digest.of(&[&input]);
    }
    if !whole && !takes_out && input.len() > LONGEST {
        let size = input.len();
        let text = "Error: The non-raw input data length";
        return fail(format!(
            "{text} {size} is too long - max supported hashed size is {LONGEST}"
        ));
    }
    let failed = || fault("Public Key operation error");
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
        (Some(key), false) => sign(key, algorithm, &how, &input, &kind)?.ok_or_else(failed)?,
        _ => recovered(&info, how.digest, &input).ok_or_else(failed)?,
    };
    write(&own, &result, false)
}
fn write(own: &Args, result: &[u8], is_secret: bool) -> Result<()> {
    let mut out = Out::open("pkeyutl", own.value("out"))?;
    if own.has("asn1parse") {
        match asn1parse::listed(result, true) {
            Some(own) => out.add(own),
            None => return fail("The result is no ASN.1"),
        }
        return out.close();
    }
    let result = match own.has("hexdump") {
        true => keys::secret(text::dump(result, 16, 0).into_bytes()),
        false => keys::secret(result.to_vec()),
    };
    match is_secret {
        true => out.secret(&result.0),
        false => out.add(&result.0),
    }
    out.close()
}
/// Write what a key and the public one of someone else have in common.
fn derive(own: &Args, key: &Private, kind: &Kind) -> Result<()> {
    if !matches!(kind, Kind::Curve | Kind::Exchange) {
        return fail("pkeyutl: Error initializing context");
    }
    let path = own.value("peerkey");
    let Some(name) = path.map(|own| own.to_string_lossy()) else {
        return Err(own.wrong("missing -peerkey option for -derive operation."));
    };
    let bad = "pkeyutl: Error setting up peer key";
    let form = own.told_form("peerform");
    let peer = keys::public(path, form, None, "private key of peer key");
    let peer = peer.or_else(|own| {
        let text = own.text;
        fail(format!("{text}\nError reading peer key {name}\n{bad}"))
    })?;
    if let Some(text) = own.all("pkeyopt").first() {
        return fail(format!("pkeyutl: Can't set parameter \"{text}\":"));
    }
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
    kind: &Kind,
) -> Result<Option<Vec<u8>>> {
    if let Some(algorithm @ Algorithm::Edwards(_)) = algorithm {
        return keys::sign(key, algorithm, input).map(Some);
    }
    if how.size().is_some_and(|own| own != input.len()) {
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
    let salt = match (kind, how.salt) {
        (Kind::Rsa(bits), Length::Most | Length::Auto) => {
            let taken = how.size().unwrap_or_default() + 2;
            Some((bits - 1).div_ceil(8).saturating_sub(taken))
        }
        (_, Length::Of(own)) => Some(own),
        _ => None,
    };
    key.sign_digest(algorithm, input, salt)
        .map_err(|_| super::make::no_random())
}
pub fn check(
    info: &[u8],
    algorithm: Option<Algorithm>,
    how: &How,
    input: &[u8],
    signature: &[u8],
) -> bool {
    let Some(key) = key(info) else {
        return false;
    };
    let Some(algorithm) = algorithm else {
        return recovered(info, None, signature).is_some_and(|own| own == input);
    };
    if matches!(algorithm, Algorithm::Edwards(_)) {
        return key.made(algorithm, input, signature);
    }
    if how.size().is_some_and(|own| own != input.len()) {
        return false;
    }
    let salt = match how.salt {
        Length::Unsaid | Length::Auto => Salt::Any,
        Length::Digest => Salt::Of(how.size().unwrap_or_default()),
        Length::Most => {
            let bits = match Public::read(info) {
                Some(Public::Rsa(n, ..)) => keys::bits(n),
                _ => return false,
            };
            let taken = how.size().unwrap_or_default() + 2;
            Salt::Of((bits - 1).div_ceil(8).saturating_sub(taken))
        }
        Length::Of(own) => Salt::Of(own),
    };
    key.made_digest(algorithm, input, signature, salt)
}
/// What an RSA signature signs, without its padding, and without the name of the digest when that
/// is told.
fn recovered(info: &[u8], digest: Option<digests::Kind>, signature: &[u8]) -> Option<Vec<u8>> {
    let whole = key(info)?.recovered(signature)?;
    let rest = whole.strip_prefix(&[0, 1])?;
    let fill = rest.iter().take_while(|b| **b == 255).count();
    let own = rest[fill..].strip_prefix(&[0]).filter(|_| fill >= 8)?;
    let Some(kind) = digest else {
        return Some(own.to_vec());
    };
    let value = own.get(own.len().checked_sub(kind.bits / 8)?..)?;
    let want = bu_cipher::signature::pkcs1(kind.bits, value, whole.len());
    (want == whole).then(|| value.to_vec())
}
