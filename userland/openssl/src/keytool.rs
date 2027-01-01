//! `openssl rsa`, `ec`, `pkey`, `pkcs8`, and `ecparam`: keys and curves between their forms.
use super::{
    args::{Any, Args, Asked, Count, Flag, Form, Format, Missing, Rest, Row, SOURCES},
    fail, fault,
    files::{self, Out},
    keygen::Plan,
    keys::{self, Public, Save},
    Result,
};
use bu_cipher::{
    der::{self, Der},
    ec,
    fresh::{self, Rsa},
    locked::{self, Cipher},
    pem,
    private::Private,
};
use bu_sys::accounts::session::Secret;
use std::ffi::{OsStr, OsString};

/// The options that the commands for keys have in common.
pub const COMMON: &[Row] = &[
    (
        "in",
        Any("FILE"),
        "read the key from this file, and not from standard input",
    ),
    (
        "inform",
        Form,
        "the format of that: PEM, DER, or P12; any of them without this",
    ),
    (
        "passin",
        Any("SOURCE"),
        "where the password of the input comes from",
    ),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    ("outform", Form, "the format to write: PEM or DER"),
    (
        "passout",
        Any("SOURCE"),
        "where the password of the output comes from",
    ),
    ("pubin", Flag, "the input is a public key"),
    ("pubout", Flag, "write the public key"),
    ("noout", Flag, "write no key"),
    ("text", Flag, "show the numbers of the key"),
];
const CHECK: &[Row] = &[(
    "check",
    Flag,
    "check that the numbers of a private key belong together",
)];
const RSA: &[Row] = &[
    ("modulus", Flag, "show the modulus in hexadecimal digits"),
    (
        "RSAPublicKey_in",
        Flag,
        "the input is a public key in the form of RSA alone",
    ),
    (
        "RSAPublicKey_out",
        Flag,
        "write the public key in that form",
    ),
    (
        "traditional",
        Flag,
        "write a private key in the form of RSA alone, and not PKCS #8",
    ),
    ("pvk-strong", Missing, ""),
    ("pvk-weak", Missing, ""),
    ("pvk-none", Missing, ""),
];
const EC: &[Row] = &[
    ("param_out", Flag, "write the name of the curve and no key"),
    (
        "no_public",
        Flag,
        "leave the public point out of a private key",
    ),
    (
        "conv_form",
        Any("FORM"),
        "how a public point is written: compressed or uncompressed",
    ),
    (
        "param_enc",
        Any("HOW"),
        "how the curve is written, which has to be named_curve",
    ),
];
const PKEY: &[Row] = &[
    ("text_pub", Flag, "show the numbers of the public key alone"),
    ("pubcheck", Flag, "check the public key"),
    (
        "traditional",
        Flag,
        "write a private key in the form of its own kind, and not PKCS #8",
    ),
    (
        "ec_conv_form",
        Any("FORM"),
        "how a public point is written: compressed or uncompressed",
    ),
    (
        "ec_param_enc",
        Any("HOW"),
        "how the curve is written, which has to be named_curve",
    ),
    ("encopt", Missing, ""),
];

fn der_out(own: &Args) -> Result<bool> {
    match own.form("outform") {
        Format::Pem => Ok(false),
        Format::Der => Ok(true),
        _ => fail("bad output format specified for outfile"),
    }
}
/// A choice between words that an option has.
fn word(own: &Args, option: &'static str, words: &[&str]) -> Result<Option<String>> {
    let Some(value) = own.text(option) else {
        return Ok(None);
    };
    match words.contains(&&value[..]) {
        true => Ok(Some(value.into_owned())),
        false => {
            let list = words.join("\n\t");
            Err(own.wrong(&format!("Value must be one of:\n\t{list}")))
        }
    }
}
/// Whether points are to be compressed, or None to leave them as they are.
fn compressed(own: &Args, option: &'static str) -> Result<Option<bool>> {
    let word = word(own, option, &["uncompressed", "compressed", "hybrid"])?;
    match word.as_deref() {
        Some("hybrid") => fail("The hybrid form of a point is not built"),
        own => Ok(own.map(|own| own == "compressed")),
    }
}
fn named_curve(own: &Args, option: &'static str) -> Result<()> {
    match word(own, option, &["named_curve", "explicit"])?.as_deref() {
        Some("explicit") => fail("A curve that is written as numbers is not built"),
        _ => Ok(()),
    }
}
/// A key of either kind.
pub enum Key {
    Private(Private),
    Public(Vec<u8>),
}
impl Key {
    /// The first one in a file, as the commands for one kind of key name it.
    pub fn read(
        is_public: bool,
        path: Option<&OsStr>,
        form: Option<Format>,
        password: Option<&Secret>,
    ) -> Result<Self> {
        match is_public {
            true => {
                let own = keys::public(path, form, password, "private key of public key");
                own.map(Self::Public)
            }
            false => keys::private(path, form, password, "private key").map(Self::Private),
        }
    }
    /// The public half, with its point as an option says.
    pub fn info(&self, short: Option<bool>) -> Vec<u8> {
        let info = match self {
            Self::Private(own) => own.public(),
            Self::Public(own) => own.clone(),
        };
        match short {
            Some(short) => keys::formed(&info, short),
            None => info,
        }
    }
    pub fn show(&self, out: &mut Out, short: Option<bool>) -> Result<()> {
        match self {
            Self::Private(own) => out.secret(&keys::text(own, short == Some(true))?.0),
            Self::Public(_) => out.add(public_text(&self.info(short))),
        }
        Ok(())
    }
}
/// The text of a public key that was read before.
fn public_text(info: &[u8]) -> String {
    Public::read(info).map_or(String::new(), |own| own.text())
}
fn is_sound(key: &Private) -> bool {
    match key {
        Private::Rsa(own) | Private::Pss(own, _) => Rsa::is_sound_file(own),
        Private::Curve(_, own) => own.is_matched(),
        Private::Field(own) => own.group.flaw().is_none(),
        Private::Quantum(own) => own.is_good(),
        // The public half of the others comes from the private one here, so it fits.
        _ => true,
    }
}

pub fn rsa(args: &[OsString]) -> Result<()> {
    let tables = &[COMMON, CHECK, RSA, SOURCES];
    let own = match Args::read("rsa", tables, Rest::Cipher, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Show an RSA key, or write it in another form. The name of a cipher, such \
                         as\n-aes256, locks the output with a password.";
            return super::help("rsa [OPTION]...", about, tables);
        }
    };
    let [first, second] = files::passwords(
        own.text("passin").as_deref(),
        own.text("passout").as_deref(),
    )?;
    let is_public = own.has("pubin") || own.has("RSAPublicKey_in");
    let cipher = keys::cipher(&own.others)?;
    if is_public && own.has("check") {
        return fail("Only private keys can be checked");
    }
    let (path, form) = (own.value("in"), own.told_form("inform"));
    let key = Key::read(is_public, path, form, first.as_ref())?;
    let info = key.info(None);
    let kind = match Public::read(&info) {
        Some(Public::Rsa(..)) => "RSA",
        Some(Public::Pss(..)) => "RSA-PSS",
        _ => return fail("Not an RSA key"),
    };
    let gives_public = own.has("pubout") || own.has("RSAPublicKey_out") || is_public;
    let mut out = Out::open("", own.value("out"))?;
    if own.has("text") {
        key.show(&mut out, None)?;
    }
    if own.has("modulus") {
        out.line(keys::modulus(&info));
    }
    if let (true, Key::Private(key)) = (own.has("check"), &key) {
        out.line(if is_sound(key) {
            "RSA key ok"
        } else {
            "RSA key not ok"
        });
    }
    if own.has("noout") {
        return out.close();
    }
    out.finished()?;
    bu_sys::eprintln!("writing RSA key");
    let der = der_out(&own)?;
    match key {
        Key::Private(key) if !gives_public => {
            let mut save = Save {
                der,
                older: own.has("traditional"),
                cipher,
                password: second,
            };
            out.secret(&save.with_prompt(&key, Some("Enter pass phrase:"))?.0);
        }
        _ if own.has("RSAPublicKey_out") => {
            let mut inside = Der::sequence(&info).unwrap_or(Der(&[]));
            inside.seq();
            let raw = inside.aligned_bits().unwrap_or_default();
            keys::put(&mut out, der, &format!("{kind} PUBLIC KEY"), raw);
        }
        _ => keys::put(&mut out, der, "PUBLIC KEY", &info),
    }
    out.close()
}

/// ECPrivateKey (RFC 5915 section 3) without its public point.
fn without_point(raw: &[u8]) -> Option<Vec<u8>> {
    let mut own = Der::sequence(raw)?;
    let parts = [own.element(2)?.0, own.element(4)?.0, own.element(0xa0)?.0];
    Some(der::sequence(&parts))
}
pub fn ec(args: &[OsString]) -> Result<()> {
    let tables = &[COMMON, CHECK, EC, SOURCES];
    let own = match Args::read("ec", tables, Rest::Cipher, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Show a key on an elliptic curve, or write it in another form. The name \
                         of a cipher,\nsuch as -aes256, locks the output with a password.";
            return super::help("ec [OPTION]...", about, tables);
        }
    };
    let short = compressed(&own, "conv_form")?;
    named_curve(&own, "param_enc")?;
    let [first, second] = files::passwords(
        own.text("passin").as_deref(),
        own.text("passout").as_deref(),
    )?;
    let cipher = keys::cipher(&own.others)?;
    bu_sys::eprintln!("read EC key");
    let (path, form) = (own.value("in"), own.told_form("inform"));
    let key = Key::read(own.has("pubin"), path, form, first.as_ref());
    let key = key.or_else(|e| fail(format!("{}\nunable to load Key", e.text)))?;
    let gives_public = own.has("pubout") || own.has("pubin");
    let verdict = match &key {
        Key::Private(key) if !is_sound(key) => "EC Key Invalid!",
        _ => "EC Key valid.",
    };
    let mut out = Out::open("", own.value("out"))?;
    if own.has("noout") {
        if own.has("text") {
            key.show(&mut out, short)?;
        }
        if own.has("check") {
            bu_sys::eprintln!("{verdict}");
        }
        return out.close();
    }
    if own.has("check") {
        bu_sys::eprintln!("{verdict}");
    }
    bu_sys::eprintln!("writing EC key");
    if own.has("text") {
        key.show(&mut out, short)?;
    }
    let der = der_out(&own)?;
    let info = key.info(short);
    match key {
        _ if own.has("param_out") => match Public::read(&info) {
            Some(Public::Curve(name, _)) => {
                keys::put(
                    &mut out,
                    der,
                    keys::curve_label(name),
                    &der::value(6, name.oid()),
                );
            }
            _ => return fail("unable to write EC key"),
        },
        Key::Private(key) if !gives_public => {
            if short == Some(true) {
                return fail("A private key with a compressed point is not built");
            }
            let mut save = Save {
                der,
                older: true,
                cipher,
                password: second,
            };
            if own.has("no_public") {
                let Some((label, raw)) = key.older() else {
                    return fail("unable to write EC key");
                };
                let raw = Secret(raw);
                if cipher.is_some() {
                    return fail("A locked key without its point is not built");
                }
                let bare = Secret(without_point(&raw.0).unwrap_or_default());
                keys::put(&mut out, der, label, &bare.0);
                return out.close();
            }
            let raw = save.bytes(&key).or_else(|e| match &e.text[..] {
                "unable to write key" => fail("unable to write EC key"),
                _ => Err(e),
            })?;
            out.secret(&raw.0);
        }
        _ => keys::put(&mut out, der, "PUBLIC KEY", &info),
    }
    out.close()
}

pub fn pkey(args: &[OsString]) -> Result<()> {
    let tables = &[COMMON, CHECK, PKEY, SOURCES];
    let own = match Args::read("pkey", tables, Rest::Cipher, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Show a key of any kind, or write it in another form. The name of a \
                         cipher, such as\n-aes256, locks the output with a password.";
            return super::help("pkey [OPTION]...", about, tables);
        }
    };
    if own.has("text") && own.has("text_pub") {
        bu_sys::eprintln!("Warning: The -text option is ignored with -text_pub");
    }
    let short = compressed(&own, "ec_conv_form")?;
    named_curve(&own, "ec_param_enc")?;
    if matches!(
        own.told_form("outform"),
        Some(Format::Package | Format::Other)
    ) {
        let bad = own.text("outform").unwrap_or_default().into_owned();
        let text = format!("Bad format \"{bad}\"; must be one of:  pem der");
        let more = format!("Invalid format \"{bad}\" for option -outform");
        return Err(own.wrong(&format!("{text}\npkey: {more}")));
    }
    let [first, second] = files::passwords(
        own.text("passin").as_deref(),
        own.text("passout").as_deref(),
    )?;
    let cipher = keys::cipher(&own.others)?;
    let (path, form) = (own.value("in"), own.told_form("inform"));
    let key = match own.has("pubin") {
        true => Key::Public(keys::public(
            path,
            form,
            first.as_ref(),
            "private key of Public Key",
        )?),
        false => Key::Private(keys::private(
            path,
            form,
            first.as_ref(),
            "private key of key",
        )?),
    };
    let gives_public = own.has("pubout") || own.has("pubin");
    let shows = own.has("text") && !own.has("text_pub");
    let info = key.info(short);
    let der = der_out(&own)?;
    if der && cipher.is_some() {
        return fail("Error: Cipher options are supported only for PEM output");
    }
    if der && own.has("traditional") {
        bu_sys::eprintln!("Warning: The -traditional is ignored since there is no PEM output");
    }
    let mut out = Out::open("", own.value("out"))?;
    let sound = match &key {
        Key::Private(key) if own.has("check") => is_sound(key),
        _ if !own.has("check") && !own.has("pubcheck") => true,
        _ => match Public::read(&info) {
            Some(Public::Field(group, y)) => group.holds(&y),
            Some(Public::Rsa(n, e) | Public::Pss(n, e, _)) => fresh::is_public_key(n, e),
            own => own.is_some(),
        },
    };
    if own.has("check") || own.has("pubcheck") {
        if !sound {
            out.line("Key is invalid");
            out.close()?;
            return fail("");
        }
        out.line("Key is valid");
    }
    if !own.has("noout") {
        match &key {
            Key::Private(key) if !gives_public => {
                let mut save = Save {
                    der,
                    older: if der {
                        keys::has_older(key)
                    } else if matches!(key, Private::Pss(..)) && own.has("traditional") {
                        return fail("unable to write key");
                    } else {
                        own.has("traditional")
                    },
                    cipher,
                    password: second,
                };
                let raw = save.bytes(key).or_else(|e| match &e.text[..] {
                    "unable to write key" => fail("This kind of key has no form of its own"),
                    _ => Err(e),
                })?;
                out.secret(&raw.0);
            }
            _ => keys::put(&mut out, der, "PUBLIC KEY", &info),
        }
    }
    if own.has("text_pub") || shows && gives_public {
        out.add(public_text(&info));
    } else if shows {
        key.show(&mut out, short)?;
    }
    out.close()
}

const PKCS8: &[Row] = &[
    (
        "in",
        Any("FILE"),
        "read the key from this file, and not from standard input",
    ),
    ("inform", Form, "the format of that: PEM or DER"),
    (
        "passin",
        Any("SOURCE"),
        "where the password of the input comes from",
    ),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    ("outform", Form, "the format to write: PEM or DER"),
    (
        "passout",
        Any("SOURCE"),
        "where the password of the output comes from",
    ),
    ("topk8", Flag, "write PKCS #8, and do not read it"),
    ("nocrypt", Flag, "the PKCS #8 file has no password"),
    (
        "traditional",
        Flag,
        "write the form of the kind of the key, and not PKCS #8",
    ),
    (
        "v2",
        Any("CIPHER"),
        "lock it with this cipher, which is aes-256-cbc without this",
    ),
    (
        "v2prf",
        Any("NAME"),
        "the hash for the password, which has to be hmacWithSHA256",
    ),
    (
        "iter",
        Count,
        "how often to hash the password, 2048 times without this",
    ),
    ("noiter", Flag, "hash the password once"),
    ("saltlen", Missing, ""),
    ("v1", Missing, ""),
    ("scrypt", Missing, ""),
    ("scrypt_N", Missing, ""),
    ("scrypt_r", Missing, ""),
    ("scrypt_p", Missing, ""),
];
pub fn pkcs8(args: &[OsString]) -> Result<()> {
    let tables = &[PKCS8, SOURCES];
    let own = match Args::read("pkcs8", tables, Rest::None, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Bring a private key into PKCS #8 or out of it, with a password or \
                         without one.";
            return super::help("pkcs8 [OPTION]...", about, tables);
        }
    };
    let cipher = match own.text("v2") {
        None => Cipher::Aes(32),
        Some(name) if super::ciphers::is(&name) => {
            keys::cipher(&[name.into_owned()])?.unwrap_or(Cipher::Aes(32))
        }
        Some(name) => return Err(own.wrong(&format!("Unknown option or cipher: {name}"))),
    };
    if let Some(name) = own.text("v2prf") {
        let known = [
            "hmacWithSHA1",
            "hmacWithSHA224",
            "hmacWithSHA384",
            "hmacWithSHA512",
        ];
        match &name[..] {
            "hmacWithSHA256" => {}
            name if known.contains(&name) => {
                return fail(format!("Hashing a password with {name} is not built"))
            }
            name => return Err(own.wrong(&format!("Unknown PRF algorithm {name}"))),
        }
    }
    let rounds = match own.number("iter") {
        _ if own.last(&["iter", "noiter"]) == Some("noiter") => 1,
        None => keys::ROUNDS,
        Some(own) => match u32::try_from(own) {
            Ok(own) if own <= 10_000_000 => own,
            _ => return fail("pkcs8: At most 10000000 rounds are built"),
        },
    };
    let [first, second] = files::passwords(
        own.text("passin").as_deref(),
        own.text("passout").as_deref(),
    )?;
    let labels: &[&[u8]] = match own.has("nocrypt") {
        true => &[b"PRIVATE KEY"],
        false => &[b"ENCRYPTED PRIVATE KEY"],
    };
    let path = own.value("in");
    let form = own.told_form("inform");
    let unopened = |e: std::io::Error| {
        let (name, why) = (keys::shown(path), bu_diag::file_error(&e));
        fault(format!("Can't open \"{name}\" for reading, {why}"))
    };
    if own.has("topk8") {
        let key = keys::first_private(path, form, first.as_ref()).map_err(unopened)?;
        let der = der_out(&own)?;
        let mut out = Out::open("pkcs8", own.value("out"))?;
        let Some(key) = key? else {
            return fail(format!(
                "Could not find private key of key from {}",
                keys::shown(path)
            ));
        };
        let info = Secret(key.info().unwrap_or_default());
        if own.has("nocrypt") {
            keys::put(&mut out, der, "PRIVATE KEY", &info.0);
            return out.close();
        }
        let password = match second {
            Some(own) => own,
            None => files::ask("Enter Encryption Password:", true)?,
        };
        let sealed = locked::seal_with(&info.0, &password.0, rounds, cipher);
        let Ok((how, data)) = sealed else {
            return fail("The system gives no random numbers");
        };
        let sealed = der::sequence(&[&how, &der::value(4, &data)]);
        keys::put(&mut out, der, "ENCRYPTED PRIVATE KEY", &sealed);
        return out.close();
    }
    let is_der = form != Some(Format::Pem);
    let raw = files::first(path, is_der, |own| keys::has(own, labels));
    let raw = Secret(raw.map_err(unopened)?);
    let der = der_out(&own)?;
    let mut out = Out::open("pkcs8", own.value("out"))?;
    let form = own.form("inform");
    let block = keys::blocks(&raw.0, Some(form), labels).into_iter().next();
    let Some(block) = block.map(Secret) else {
        return fail("Error reading key");
    };
    let info = if own.has("nocrypt") {
        block
    } else {
        let password = match first {
            Some(own) => own,
            None => files::ask("Enter Password:", false)?,
        };
        let open = locked::Opener::new(&password.0).key(&block.0);
        match open {
            Ok(own) => Secret(own),
            Err(locked::Shut::Broken) => return fail("Error reading key"),
            Err(_) => return fail("Error decrypting key"),
        }
    };
    let Some(key) = Private::der(&info.0) else {
        return fail("Error converting key");
    };
    let mut save = Save {
        der,
        older: own.has("traditional") && !matches!(key, Private::Pss(..)),
        ..Save::default()
    };
    // DER has always had the form of the kind here (openssl-pkcs8(1ssl), -traditional).
    save.older |= der && keys::has_older(&key);
    out.secret(&save.bytes(&key)?.0);
    out.close()
}

const ECPARAM: &[Row] = &[
    (
        "name",
        Any("CURVE"),
        "take this curve, such as prime256v1, P-256, or secp384r1",
    ),
    ("list_curves", Flag, "list the curves"),
    ("genkey", Flag, "make a private key on the curve too"),
    (
        "in",
        Any("FILE"),
        "read the curve from this file, and not from standard input",
    ),
    ("inform", Form, "the format of that: PEM or DER"),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    ("outform", Form, "the format to write: PEM or DER"),
    ("noout", Flag, "do not write the curve"),
    ("text", Flag, "show the names of the curve"),
    (
        "check",
        Flag,
        "check the curve, which is always one that is known here",
    ),
    ("check_named", Flag, "the same"),
    (
        "conv_form",
        Any("FORM"),
        "how a public point is written, which has to be uncompressed",
    ),
    (
        "param_enc",
        Any("HOW"),
        "how the curve is written, which has to be named_curve",
    ),
    (
        "no_seed",
        Flag,
        "leave the seed out, which a named curve does not have",
    ),
];
/// The curve in a file.
pub fn curve_of(path: Option<&OsStr>) -> Result<ec::Name> {
    const LABELS: &[&[u8]] = &[b"EC PARAMETERS", b"SM2 PARAMETERS"];
    let raw = files::first(path, true, |own| keys::has(own, LABELS)).ok();
    let oid = |raw: &[u8]| Der(raw).oid().and_then(ec::Name::of);
    let own = raw.and_then(|raw| match raw.first() {
        Some(6) => oid(&raw),
        _ => {
            let mut own = pem::blocks(&raw).into_iter();
            let own = own.find(|own| LABELS.contains(&own.0));
            oid(&own?.1?)
        }
    });
    match own {
        Some(own) => Ok(own),
        None => fail(format!(
            "Error reading parameter file {}",
            keys::shown(path)
        )),
    }
}
/// The names of a curve, as text.
pub fn parameters(name: ec::Name) -> String {
    let mut out = match name {
        ec::Name::Sm2 => String::new(),
        _ => format!("EC-Parameters: ({} bit)\n", keys::curve(name).2),
    };
    keys::named_curve(&mut out, name);
    out
}
pub fn ecparam(args: &[OsString]) -> Result<()> {
    let tables = &[ECPARAM, SOURCES];
    let own = match Args::read("ecparam", tables, Rest::None, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Name an elliptic curve in a file, and make a key on it.";
            return super::help("ecparam [OPTION]...", about, tables);
        }
    };
    named_curve(&own, "param_enc")?;
    let short = compressed(&own, "conv_form")?;
    let der = der_out(&own)?;
    if own.has("list_curves") {
        let mut out = Out::open("", own.value("out"))?;
        for name in keys::CURVES {
            let who = match keys::curve(name) {
                ("prime256v1", ..) => "X9.62/SECG",
                (_, Some(_), _) => "NIST/SECG",
                ("SM2", ..) => "SM2",
                _ => "RFC 5639",
            };
            let (name, _, bits) = keys::curve(name);
            out.line(format!(
                "  {name:<10}: {who} curve over a {bits} bit prime field"
            ));
        }
        return out.close();
    }
    let curve = match own.text("name") {
        Some(name) => match keys::curve_named(&name) {
            Some(own) => own,
            None => return fail("unable to generate key"),
        },
        None => match curve_of(own.value("in")) {
            Ok(own) => own,
            Err(_) => {
                let name = own
                    .value("in")
                    .map_or("<NULL>".into(), |own| own.to_string_lossy());
                return fail(format!("Unable to load parameters from {name}"));
            }
        },
    };
    let mut out = Out::open("", own.value("out"))?;
    if own.has("text") {
        out.add(parameters(curve));
    }
    if own.has("check") || own.has("check_named") {
        bu_sys::eprintln!("checking elliptic curve parameters: ok");
    }
    // A key in DER stands alone.
    if !(own.has("noout") || der && own.has("genkey")) {
        keys::put(
            &mut out,
            der,
            keys::curve_label(curve),
            &der::value(6, curve.oid()),
        );
    }
    if own.has("genkey") {
        if short == Some(true) {
            return fail("A private key with a compressed point is not built");
        }
        let key = Plan::Curve(Some(curve)).make("ecparam")?;
        let mut save = Save {
            der,
            older: curve != ec::Name::Sm2,
            ..Save::default()
        };
        out.secret(&save.bytes(&key)?.0);
    }
    out.close()
}
