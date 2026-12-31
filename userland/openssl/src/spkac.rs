//! `openssl spkac` (openssl-spkac(1ssl)): a public key with a word to answer, signed with its
//! private key, as browsers once sent it.
use super::{
    args::{Any, Args, Asked, Flag, Form, Rest, Row, SOURCES},
    config::Config,
    digests, fail,
    files::{self, Out},
    keys,
    make::How,
    names::{self, Name, Strings},
    text, Result,
};
use bu_cipher::{
    der::{sequence, value, Der},
    pem,
};
use bu_tls::x509::{self, Signed};
use std::{
    ffi::{OsStr, OsString},
    path::Path,
};

const OPTIONS: &[Row] = &[
    (
        "in",
        Any("FILE"),
        "read from this file, and not from standard input",
    ),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    (
        "key",
        Any("FILE"),
        "make one with the private key in this file",
    ),
    ("keyform", Form, "the format of that: PEM, DER, or P12"),
    (
        "passin",
        Any("SOURCE"),
        "where the password of the key comes from",
    ),
    ("challenge", Any("TEXT"), "the word that it answers"),
    (
        "digest",
        Any("DIGEST"),
        "sign with this digest, and not with MD5",
    ),
    ("spkac", Any("NAME"), "its name in the file, which is SPKAC"),
    ("spksect", Any("SECTION"), "the section with that name"),
    ("noout", Flag, "do not show it"),
    ("pubkey", Flag, "write its public key"),
    (
        "verify",
        Flag,
        "check that the private key of that has signed it",
    ),
];

/// The parts of one (the specification of the KEYGEN element).
pub struct Own<'a> {
    pub signed: Signed<'a>,
    pub info: &'a [u8],
    challenge: &'a [u8],
}
impl<'a> Own<'a> {
    pub fn read(raw: &'a [u8]) -> Option<Self> {
        let (signed, _) = Signed::read(raw)?;
        let mut text = Der::sequence(signed.text)?;
        let (info, _) = text.element(48)?;
        let challenge = text.read(22)?;
        text.end()?;
        Some(Self {
            signed,
            info,
            challenge,
        })
    }
}
/// The bytes behind a name in a file of settings.
pub fn bytes(text: &str) -> Option<Vec<u8>> {
    let own: String = text.split_whitespace().collect();
    pem::decode(own.as_bytes())
}

pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[OPTIONS, SOURCES];
    let own = match Args::read("spkac", tables, Rest::None, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Make, show, and check a signed public key with a challenge (SPKAC).";
            return super::help("spkac [OPTION]...", about, tables);
        }
    };
    let name = own.text("spkac").unwrap_or("SPKAC".into());
    if let Some(path) = own.value("key") {
        let digest = match own.text("digest") {
            Some(name) => match digests::named(&name) {
                Some(own) => own,
                None => {
                    return fail(format!("spkac: Unknown option or message digest: {name}"));
                }
            },
            None => digests::MD5,
        };
        let [password, _] = files::passwords(own.text("passin").as_deref(), None)?;
        let form = own.told_form("keyform");
        let key = keys::private(Some(path), form, password.as_ref(), "private key")?;
        let challenge = own.text("challenge").unwrap_or_default();
        if !challenge.is_ascii() {
            return fail("spkac: A challenge has letters of ASCII alone");
        }
        let text = sequence(&[&key.public(), &value(22, challenge.as_bytes())]);
        let raw = How {
            digest: Some(digest),
            ..How::default()
        }
        .sign(&key, text)?;
        let whole = pem::encode("X", &raw);
        let body: String = whole.lines().filter(|own| !own.starts_with('-')).collect();
        let mut out = Out::open("", own.value("out"))?;
        out.line(format!("SPKAC={body}"));
        return out.close();
    }
    let config = read(own.value("in"))?;
    let section = own.text("spksect").unwrap_or("default".into());
    let Some(text) = config.get(&section, &name) else {
        return fail(format!("Can't find SPKAC called \"{name}\""));
    };
    let raw = bytes(&text).unwrap_or_default();
    let Some(asked) = Own::read(&raw) else {
        return fail("Error loading SPKAC");
    };
    let mut good = true;
    if own.has("verify") {
        good = asked.signed.made_by(asked.info) == Some(true);
        bu_sys::eprintln!("Signature {}", if good { "OK" } else { "Failure" });
    }
    let mut out = Out::open("", own.value("out"))?;
    if !own.has("noout") {
        out.add("Netscape SPKI:\n");
        out.add(text::public(asked.info, 2, 4));
        if !asked.challenge.is_empty() {
            let shown = String::from_utf8_lossy(&bu_tls::printable(asked.challenge)).into_owned();
            out.line(format!("  Challenge String: {shown}"));
        }
        let name = { asked.signed.algorithm }.oid();
        let name = name.map_or("NULL".into(), x509::long);
        out.line(format!("  Signature Algorithm: {name}"));
        out.add(text::rows(asked.signed.signature, 18, 6));
    }
    if own.has("pubkey") {
        keys::put(&mut out, false, "PUBLIC KEY", asked.info);
    }
    out.close()?;
    if good {
        return Ok(());
    }
    fail("")
}
fn read(path: Option<&OsStr>) -> Result<Config> {
    match path {
        Some(path) => Config::read(Path::new(path)),
        None => {
            let raw = files::read(None).or_else(|e| fail(bu_diag::file_error(&e).to_string()))?;
            Config::parse(&String::from_utf8_lossy(&raw))
        }
    }
}

/// The subject and the key that a file for `openssl ca -spkac` asks for.
pub fn asked(path: &OsStr, utf8: bool) -> Result<(Vec<u8>, Vec<u8>)> {
    let config = Config::read(Path::new(path))?;
    let shown = path.to_string_lossy();
    let mut subject = Name::default();
    let mut found = None;
    for (name, text) in config.all("default").unwrap_or_default() {
        let (field, joined) = names::field(name);
        if field == "SPKAC" {
            found = Some(text);
        } else if let Some(oid) = x509::named(field) {
            if !subject.add(&oid, &names::text(text, utf8), Strings::Utf8, joined) {
                return fail(format!("{shown}: This is no value for {field}"));
            }
        }
    }
    let Some(text) = found else {
        return fail(format!("Netscape SPKAC structure not found in {shown}"));
    };
    let raw = bytes(text).unwrap_or_default();
    let Some(own) = Own::read(&raw) else {
        return fail("unable to load Netscape SPKAC structure");
    };
    bu_sys::eprintln!("Check that the SPKAC request matches the signature");
    match own.signed.made_by(own.info) {
        Some(true) => bu_sys::eprintln!("Signature ok"),
        _ => return fail("signature verification failed on SPKAC public key"),
    }
    Ok((subject.der(), own.info.to_vec()))
}
