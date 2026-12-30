//! `openssl dgst` (openssl-dgst(1ssl)), and the digests as commands of their own: digests, HMACs,
//! and signatures of files.
use super::{
    args::{Any, Args, Asked, Count, Flag, Form, Missing, Rest, Row, SOURCES},
    digests, enc, fail, fault,
    files::{self, Out},
    keys::{self, Secret},
    pkeyutl::{self, How, Kind},
    Result,
};
use bu_cipher::private::Private;
use bu_hash::Digest;
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
};

const OPTIONS: &[Row] = &[
    ("list", Flag, "list the digests"),
    ("c", Flag, "a colon between any two bytes"),
    (
        "r",
        Flag,
        "the form of coreutils: the digest, and the name behind it",
    ),
    (
        "hex",
        Flag,
        "hexadecimal digits, which a signature has only with this",
    ),
    ("binary", Flag, "the bytes as they are"),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    ("xoflen", Count, "the bytes of the digest of SHAKE"),
    ("sign", Any("FILE"), "sign with this private key"),
    (
        "verify",
        Any("FILE"),
        "check the signature with this public key",
    ),
    ("prverify", Any("FILE"), "check it with this private key"),
    ("signature", Any("FILE"), "the signature to check"),
    (
        "sigopt",
        Any("NAME:VALUE"),
        "rsa_padding_mode or rsa_pss_saltlen",
    ),
    (
        "keyform",
        Form,
        "the format of the key: PEM, DER, or P12; any of them without this",
    ),
    (
        "passin",
        Any("SOURCE"),
        "where the password of the key comes from",
    ),
    (
        "hmac",
        Any("KEY"),
        "make an HMAC with this key, for everyone on the machine to see",
    ),
    ("mac", Any("NAME"), "make an HMAC, whose key -macopt has"),
    ("macopt", Any("NAME:VALUE"), "key:TEXT or hexkey:DIGITS"),
    ("d", Missing, ""),
    ("debug", Missing, ""),
    ("engine_impl", Missing, ""),
    ("fips-fingerprint", Missing, ""),
];
/// How much is read at once.
const PIECE: usize = 1 << 17;

pub fn main(args: &[OsString]) -> Result<()> {
    run("dgst", None, args)
}
/// A digest as the name of the command.
pub fn named(name: &str, args: &[OsString]) -> Result<()> {
    let kind = digests::chosen(&[name.into()])?;
    run(kind.map_or("dgst", |own| own.name), kind, args)
}

/// What the bytes of a file go through: a digest, or HMAC (RFC 2104) with one.
struct Engine {
    digest: Box<dyn Digest>,
    /// The outer key.
    outer: Option<(digests::Kind, Secret)>,
}
impl Engine {
    fn start(kind: digests::Kind, size: usize, key: Option<&Secret>) -> Self {
        let mut digest = kind.start(size);
        let outer = key.map(|key| {
            let mut own = Secret(vec![0; kind.block]);
            if key.0.len() > kind.block {
                let short = Secret(kind.of(&[&key.0]));
                own.0[..short.0.len()].copy_from_slice(&short.0);
            } else {
                own.0[..key.0.len()].copy_from_slice(&key.0);
            }
            own.0.iter_mut().for_each(|b| *b ^= 0x36);
            digest.update(&own.0);
            own.0.iter_mut().for_each(|b| *b ^= 0x36 ^ 0x5c);
            (kind, own)
        });
        Self { digest, outer }
    }
    fn end(self) -> Vec<u8> {
        let own = self.digest.finish();
        match self.outer {
            Some((kind, key)) => kind.of(&[&key.0, &own]),
            None => own,
        }
    }
}

/// What is done with a digest.
enum Task {
    Show,
    Sign(Private, Kind, How),
    /// With the public key and the signature.
    Check(Vec<u8>, Kind, How, Vec<u8>),
}

fn run(command: &'static str, named: Option<digests::Kind>, args: &[OsString]) -> Result<()> {
    let tables = &[OPTIONS, SOURCES];
    let own = match Args::read(command, tables, Rest::Digest, usize::MAX, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Show the digests of files, make their HMACs, or sign one. The name of a \
                         digest, such as -sha512, chooses it.";
            return super::help(&format!("{command} [OPTION]... [FILE]..."), about, tables);
        }
    };
    if own.has("list") {
        let mut names: Vec<_> = digests::ALL
            .iter()
            .map(|own| own.name.to_string())
            .collect();
        names.extend(["ssl3-md5", "ssl3-sha1"].map(String::from));
        names.sort();
        let mut out = Out::standard();
        out.line("Supported digests:");
        out.add(enc::columns(&names));
        return out.close();
    }
    if let [first, second, ..] = &own.others[..] {
        let text = format!("Multiple digest or unknown options: -{first} and -{second}");
        return Err(own.wrong(&text));
    }
    let chosen = digests::chosen(&own.others)?.or(named);
    let keys = ["sign", "verify", "prverify", "hmac", "mac"];
    if keys.iter().filter(|name| own.has(name)).count() > 1 {
        let both = own.has("hmac") || own.has("mac");
        return fail(match both {
            true => "MAC and signing key cannot both be specified",
            false => "Only one of -sign, -verify, and -prverify can stand there",
        });
    }
    let signs = own.has("sign") || own.has("verify") || own.has("prverify");
    if signs && own.rest.len() > 1 {
        return fail("dgst: Can only sign or verify one file.");
    }
    let checks = own.has("verify") || own.has("prverify");
    if checks && !own.has("signature") {
        return fail("No signature to verify: use the -signature option");
    }
    let mac = mac_key(&own)?;
    let task = task(&own, chosen)?;
    let binary = own.has("binary") || matches!(task, Task::Sign(..)) && !own.has("hex");
    // Of the two forms the last one stands.
    let mut forms = own.given.iter().rev().map(|own| own.0);
    let form = forms
        .find(|own| ["c", "r"].contains(own))
        .filter(|_| !binary);
    let kind = chosen.unwrap_or(digests::SHA256);
    let mut size = kind.bits / 8;
    match own.number("xoflen") {
        Some(_) if !kind.is_long() => return fail("Length can only be specified for XOF"),
        Some(own) => size = usize::try_from(own).unwrap_or(usize::MAX).min(1 << 26),
        None if kind.is_long() => {
            return fail(format!(
                "The digest {} needs its length: use -xoflen",
                kind.name
            ));
        }
        None => {}
    }
    if mac.is_some() && kind.is_long() || own.has("mac") && chosen.is_none() {
        return fail("Error setting context");
    }
    // A digest that nobody named has its short name.
    let shown = if chosen.is_none() && !signs {
        "SHA256"
    } else {
        kind.shown
    };
    let prefix = match &task {
        Task::Sign(_, Kind::Rsa(_), _) => format!("RSA-{shown}"),
        Task::Sign(_, Kind::Curve, _) => format!("EC-{shown}"),
        Task::Sign(..) => "ED25519".into(),
        _ if mac.is_some() => format!("HMAC-{shown}"),
        _ => shown.to_string(),
    };
    let mut out = Out::open("", own.value("out"), false)?;
    let paths: Vec<_> = match &own.rest[..] {
        [] => vec![None],
        own => own
            .iter()
            .map(|own| Some(&own[..]).filter(|own| *own != "-"))
            .collect(),
    };
    let whole = match &task {
        Task::Sign(_, Kind::Edwards(_), _) | Task::Check(_, Kind::Edwards(_), ..) => true,
        _ => false,
    };
    let mut status = 0;
    for path in paths {
        let result = match whole {
            true => files::read(path),
            false => digest(path, Engine::start(kind, size, mac.as_ref())),
        };
        let raw = match result {
            Ok(own) => own,
            Err(e) => {
                let name = path.map_or("stdin".into(), OsStr::to_string_lossy);
                bu_sys::eprintln!(
                    "{}",
                    match e.kind() {
                        std::io::ErrorKind::IsADirectory => format!("Read error in {name}"),
                        _ => format!("{name}: {}", bu_diag::file_error(&e)),
                    }
                );
                status = 1;
                continue;
            }
        };
        let raw = match &task {
            Task::Show => raw,
            Task::Sign(key, kind, how) => {
                let signature = pkeyutl::sign(key, how.algorithm(kind), how, &raw, kind)?;
                signature.ok_or_else(|| fault("Error signing data"))?
            }
            Task::Check(info, kind, how, signature) => {
                let good = pkeyutl::check(info, how.algorithm(kind), how, &raw, signature);
                out.line(if good {
                    "Verified OK"
                } else {
                    "Verification failure"
                });
                status = u8::from(!good);
                continue;
            }
        };
        if binary {
            out.add(raw);
            continue;
        }
        let digits: Vec<String> = raw.iter().map(|b| format!("{b:02x}")).collect();
        let digits = digits.join(if form == Some("c") { ":" } else { "" });
        let name = path.map_or(&b"stdin"[..], OsStrExt::as_bytes);
        if form == Some("r") {
            // A name of more than one line begins its own with a backslash, as in sha256sum.
            let escaped = name.contains(&b'\n');
            let name = match escaped {
                true => name
                    .split(|b| *b == b'\n')
                    .collect::<Vec<_>>()
                    .join(&b"\\n"[..]),
                false => name.to_vec(),
            };
            out.add(if escaped { "\\" } else { "" });
            out.add(format!("{digits} *"));
            out.line(name);
        } else {
            let edwards = matches!(task, Task::Sign(_, Kind::Edwards(_), _));
            out.add(match path {
                Some(_) => &prefix[..],
                None if edwards => "",
                None => shown,
            });
            out.add("(");
            out.add(name);
            out.line(format!(")= {digits}"));
        }
    }
    out.close()?;
    match status {
        0 => Ok(()),
        _ => fail(""),
    }
}

/// The digest of a file, or its HMAC.
fn digest(path: Option<&OsStr>, mut own: Engine) -> std::io::Result<Vec<u8>> {
    let mut from = files::source(path)?;
    let mut piece = vec![0; PIECE];
    loop {
        match from.read(&mut piece) {
            Ok(0) => return Ok(own.end()),
            Ok(n) => own.digest.update(&piece[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// The key of -hmac, or of -mac and -macopt.
fn mac_key(own: &Args) -> Result<Option<Secret>> {
    if let Some(key) = own.value("hmac") {
        return Ok(Some(Secret(key.as_bytes().to_vec())));
    }
    let Some(name) = own.text("mac") else {
        return Ok(None);
    };
    match &name.to_ascii_lowercase()[..] {
        "hmac" => {}
        "cmac" | "gmac" | "kmac-128" | "kmac-256" | "kmac128" | "kmac256" | "poly1305"
        | "siphash" | "blake2bmac" | "blake2smac" => {
            return fail(format!("The MAC {name} is not built"));
        }
        _ => return fail(format!("Error initializing {name} context")),
    }
    let mut key = None;
    for text in own.all("macopt") {
        // The value can be the key, so the message has only the name.
        let word = text.split(':').next().unwrap_or_default();
        let bad = || fault(format!("MAC parameter error \"{word}\""));
        let value = text.strip_prefix("hexkey:").map(|own| {
            let digits = own.as_bytes();
            let pairs = digits.chunks_exact(2);
            let whole = pairs.remainder().is_empty() && !digits.is_empty();
            let byte = |own: &[u8]| {
                let digit = |b: u8| char::from(b).to_digit(16);
                Some((digit(own[0])? << 4 | digit(own[1])?) as u8)
            };
            pairs
                .map(byte)
                .collect::<Option<Vec<u8>>>()
                .filter(|_| whole)
        });
        key = Some(Secret(match (value, text.strip_prefix("key:")) {
            (Some(own), _) => own.ok_or_else(bad)?,
            (_, Some(own)) => own.as_bytes().to_vec(),
            _ => return Err(bad()),
        }));
    }
    match key {
        Some(own) => Ok(Some(own)),
        None => fail("dgst: Error generating HMAC key"),
    }
}

fn task(own: &Args, chosen: Option<digests::Kind>) -> Result<Task> {
    let password = files::passwords(own.text("passin").as_deref(), None);
    let [password, _] =
        password.map_err(|own| fault(own.text.replace("getting passwords", "getting password")))?;
    let form = own.told_form("keyform");
    let (key, info) = if let Some(path) = own.value("verify") {
        let what = "private key of public key";
        (
            None,
            keys::public(Some(path), form, password.as_ref(), what)?,
        )
    } else if let Some(path) = own.value("sign").or(own.value("prverify")) {
        let key = keys::private(Some(path), form, password.as_ref(), "private key")?;
        let info = key.public();
        (Some(key), info)
    } else {
        return Ok(Task::Show);
    };
    let Some(kind) = Kind::of(&info) else {
        return fail("Error setting context");
    };
    let digest = match kind {
        Kind::Exchange => return fail("Error setting context"),
        Kind::Edwards(_) if chosen.is_some() => return fail("Error setting context"),
        Kind::Edwards(_) => None,
        _ => chosen.or(Some(digests::SHA256)),
    };
    let bad = |text: &str| fault(format!("Signature parameter error \"{text}\""));
    let how = How::read(
        &own.all("sigopt"),
        bad,
        matches!(kind, Kind::Rsa(_)),
        digest,
    )?;
    if let (Some(key), true) = (key, own.has("sign")) {
        return Ok(Task::Sign(key, kind, how));
    }
    let path = own.value("signature").unwrap_or_default();
    let signature = files::read(Some(path)).or_else(|_| {
        fail(format!(
            "Error opening signature file {}",
            path.to_string_lossy()
        ))
    })?;
    Ok(Task::Check(info, kind, how, signature))
}

#[test]
fn hmac_of_long_and_short_keys() {
    // RFC 4231, the test cases 1 and 6.
    let hmac = |key: Vec<u8>, text: &[u8]| {
        let mut own = Engine::start(digests::SHA256, 32, Some(&Secret(key)));
        own.digest.update(text);
        own.end()
    };
    let one = hmac(vec![0x0b; 20], b"Hi There");
    assert_eq!(one[..8], [0xb0, 0x34, 0x4c, 0x61, 0xd8, 0xdb, 0x38, 0x53]);
    let text = b"Test Using Larger Than Block-Size Key - Hash Key First";
    let six = hmac(vec![0xaa; 131], text);
    assert_eq!(six[..8], [0x60, 0xe4, 0x31, 0x59, 0x1e, 0xe0, 0xb6, 0x7f]);
}
