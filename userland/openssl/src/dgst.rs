//! `openssl dgst` (openssl-dgst(1ssl)), and the digests as commands of their own: digests, HMACs,
//! and signatures of files.
use super::{
    args::{Any, Args, Asked, Count, Flag, Form, Missing, Rest, Row, SOURCES},
    digests, enc, fail, fault,
    files::{self, Out},
    keys::{self, Secret},
    mac,
    pkeyutl::{self, How, Kind},
    pss, Result,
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
        "rsa_padding_mode, rsa_pss_saltlen, distid for SM2, or one of ML-DSA and SLH-DSA",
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
    (
        "mac",
        Any("NAME"),
        "make an HMAC, or CMAC, Poly1305, or SipHash; -macopt has the key",
    ),
    (
        "macopt",
        Any("NAME:VALUE"),
        "key:TEXT, hexkey:DIGITS, or cipher:NAME",
    ),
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
pub struct Engine {
    digest: Box<dyn Digest>,
    /// The outer key.
    outer: Option<(digests::Kind, Secret)>,
}
impl Engine {
    pub fn start(kind: digests::Kind, size: usize, key: Option<&Secret>) -> Self {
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
}
impl Digest for Engine {
    fn update(&mut self, data: &[u8]) {
        self.digest.update(data);
    }
    fn finish(self: Box<Self>) -> Vec<u8> {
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
        names.extend(["ripemd", "rmd160", "ssl3-md5", "ssl3-sha1"].map(String::from));
        names.sort();
        let mut out = Out::standard();
        out.line("Supported digests:");
        out.add(enc::columns(&names));
        return out.close();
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
    let mac = code(&own, chosen)?;
    let task = task(&own, chosen)?;
    let binary = match own.last(&["binary", "hex"]) {
        Some(own) => own == "binary",
        None => matches!(task, Task::Sign(..)),
    };
    let form = own.last(&["c", "r"]).filter(|_| !binary);
    let told = match &task {
        Task::Sign(_, _, how) | Task::Check(_, _, how, _) => how.digest,
        Task::Show => None,
    };
    let kind = chosen.or(told).unwrap_or(digests::SHA256);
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
    let start = || match &mac {
        None => Some(Box::new(Engine::start(kind, size, None)) as Box<dyn Digest>),
        Some((sort, told)) => told.start(*sort),
    };
    if start().is_none() {
        return fail("Error setting context");
    }
    // A digest that nobody named has its short name.
    let shown = if chosen.is_none() && !signs {
        "SHA256"
    } else {
        kind.shown
    };
    // What a signature with SM2 hashes ahead of the file.
    let front = match &task {
        Task::Sign(_, _, how) | Task::Check(_, _, how, _) => how.front.clone(),
        Task::Show => None,
    };
    let whole = match &task {
        Task::Sign(_, kind, _) | Task::Check(_, kind, ..) => kind.is_whole(),
        Task::Show => false,
    };
    let prefix = match &task {
        Task::Sign(key, ..) => {
            let name = keys::kind_name(&key.public());
            if whole {
                name.to_string()
            } else {
                format!("{name}-{shown}")
            }
        }
        _ => match &mac {
            Some((mac::Kind::Hmac, _)) => format!("HMAC-{shown}"),
            Some((sort, _)) => {
                let name = format!("{sort:?}").to_uppercase();
                match chosen {
                    Some(_) => format!("{name}-{shown}"),
                    None => name,
                }
            }
            None => shown.to_string(),
        },
    };
    let mut out = Out::open("", own.value("out"))?;
    let paths: Vec<_> = match &own.rest[..] {
        [] => vec![None],
        own => own
            .iter()
            .map(|own| Some(&own[..]).filter(|own| *own != "-"))
            .collect(),
    };
    let (mut missed, mut wrong) = (false, false);
    for path in paths {
        let result = match whole {
            true => files::read(path),
            false => {
                let mut own = start().expect("it began before");
                front.iter().for_each(|front| own.update(front));
                digest(path, own)
            }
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
                missed = true;
                continue;
            }
        };
        let raw = match &task {
            Task::Show => raw,
            Task::Sign(key, kind, how) => {
                let signature = pkeyutl::sign(key, how.algorithm(kind), how, &raw)?;
                signature.ok_or_else(|| fault("Error signing data"))?
            }
            Task::Check(info, kind, how, signature) => {
                let good = pkeyutl::check(info, how.algorithm(kind), how, &raw, signature);
                out.line(if good {
                    "Verified OK"
                } else {
                    "Verification failure"
                });
                wrong = !good;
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
            out.add(match path {
                Some(_) => &prefix[..],
                None if whole => "",
                None => shown,
            });
            out.add("(");
            out.add(name);
            out.line(format!(")= {digits}"));
        }
    }
    // A file with some of the digests is none that was asked for, but a wrong signature is an
    // answer.
    out.finished()?;
    if missed {
        return fail("");
    }
    out.close()?;
    match wrong {
        true => fail(""),
        false => Ok(()),
    }
}

/// The digest of a file, or its HMAC.
pub fn digest(path: Option<&OsStr>, mut own: Box<dyn Digest>) -> std::io::Result<Vec<u8>> {
    let mut from = files::source(path)?;
    let mut piece = vec![0; PIECE];
    loop {
        match from.read(&mut piece) {
            Ok(0) => return Ok(own.finish()),
            Ok(n) => own.update(&piece[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// The code that -hmac, or -mac and -macopt, ask for.
fn code(own: &Args, chosen: Option<digests::Kind>) -> Result<Option<(mac::Kind, mac::Told)>> {
    let mut told = mac::Told::default();
    if let Some(key) = own.value("hmac") {
        told.digest = chosen.or(Some(digests::SHA256));
        told.key = Some(Secret(key.as_bytes().to_vec()));
        return Ok(Some((mac::Kind::Hmac, told)));
    }
    let Some(name) = own.text("mac") else {
        return Ok(None);
    };
    use mac::Kind::{Cmac, Hmac, Poly1305, SipHash};
    let sort = mac::Kind::named(&name)?;
    let Some(sort) = sort.filter(|own| [Cmac, Hmac, Poly1305, SipHash].contains(own)) else {
        return fail(format!("Error initializing {name} context"));
    };
    told.digest = chosen;
    for text in own.all("macopt") {
        // The value can be the key, so the message has only the name.
        let word = text.split(':').next().unwrap_or_default();
        let known = ["key", "hexkey"].contains(&word) || sort == Cmac && word == "cipher";
        if !known || told.take(sort, &text).is_err() {
            return fail(format!("MAC parameter error \"{word}\""));
        }
    }
    match told.key {
        Some(_) => Ok(Some((sort, told))),
        None => fail(format!(
            "dgst: Error generating {} key",
            name.to_uppercase()
        )),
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
        _ if kind.is_whole() && chosen.is_some() => return fail("Error setting context"),
        _ if kind.is_whole() => None,
        Kind::Pss(_, only) if chosen.is_none() => Some(pss::digest(only)?),
        Kind::Sm2(_) => chosen.or(Some(digests::SM3)),
        _ => chosen.or(Some(digests::SHA256)),
    };
    if digest.is_some_and(|own| !kind.allows(own)) {
        return fail("Error setting context");
    }
    let bad = |text: &str| fault(format!("Signature parameter error \"{text}\""));
    let how = How::read(&own.all("sigopt"), bad, &kind, digest, own.has("sign"))?;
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
        own.update(text);
        Box::new(own).finish()
    };
    let one = hmac(vec![0x0b; 20], b"Hi There");
    assert_eq!(one[..8], [0xb0, 0x34, 0x4c, 0x61, 0xd8, 0xdb, 0x38, 0x53]);
    let text = b"Test Using Larger Than Block-Size Key - Hash Key First";
    let six = hmac(vec![0xaa; 131], text);
    assert_eq!(six[..8], [0x60, 0xe4, 0x31, 0x59, 0x1e, 0xe0, 0xb6, 0x7f]);
}
