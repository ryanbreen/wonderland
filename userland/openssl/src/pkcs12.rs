//! `openssl pkcs12` (openssl-pkcs12(1ssl)): a key and its certificates in one file with a
//! password (RFC 7292).
use super::{
    args::{Any, Args, Asked, Count, Flag, Missing, Rest, Row, SOURCES},
    ciphers, digests, fail, fault,
    files::{self, Out},
    keys::{self, Save, Secret},
    names, text,
    trust::{self, Trust},
    Fault, Result,
};
use bu_cipher::{
    der::{self, Der},
    locked::{Cipher, Hash},
    private::Private,
};
use bu_tls::{
    pkcs12::{self, Bag, Content, How, Mac, New, Package, Scheme, Seal},
    printable,
    x509::{explain, long, named, short, View},
    Shut,
};
use std::ffi::OsString;

const COMMON: &[Row] = &[
    ("in", Any("FILE"), "read this file, and not standard input"),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    (
        "export",
        Flag,
        "make a package; without this one is taken apart",
    ),
    (
        "passin",
        Any("SOURCE"),
        "where the password of the input comes from",
    ),
    (
        "passout",
        Any("SOURCE"),
        "where the password of the output comes from",
    ),
    (
        "password",
        Any("SOURCE"),
        "where the password of the package comes from",
    ),
    ("nokeys", Flag, "leave out the private keys"),
    ("nocerts", Flag, "leave out the certificates"),
    (
        "legacy",
        Flag,
        "take, or make, what programs of the 1990s know: SHA-1 and RC2",
    ),
    ("twopass", Missing, ""),
];
const APART: &[Row] = &[
    ("info", Flag, "tell how the package is made"),
    ("noout", Flag, "write nothing, and only check the password"),
    ("nodes", Flag, "write private keys without a password"),
    ("noenc", Flag, "the same"),
    (
        "clcerts",
        Flag,
        "only the certificates that belong to a key",
    ),
    ("cacerts", Flag, "only the others"),
    (
        "nomacver",
        Flag,
        "go on where the code of the package does not fit",
    ),
];
const TOGETHER: &[Row] = &[
    (
        "inkey",
        Any("FILE"),
        "the private key, if the input does not have it",
    ),
    ("certfile", Any("FILE"), "more certificates for the package"),
    (
        "passcerts",
        Any("SOURCE"),
        "where the password of those comes from",
    ),
    (
        "chain",
        Flag,
        "add the certificates up to an authority that is trusted",
    ),
    (
        "untrusted",
        Any("FILE"),
        "certificates that can stand in between",
    ),
    (
        "name",
        Any("TEXT"),
        "the name of the key and its certificate",
    ),
    (
        "caname",
        Any("TEXT"),
        "the name of the next one of the others",
    ),
    (
        "keypbe",
        Any("CIPHER"),
        "how the key is encrypted: a cipher, PBE-SHA1-3DES, or NONE",
    ),
    (
        "certpbe",
        Any("CIPHER"),
        "how the certificates are encrypted",
    ),
    (
        "descert",
        Flag,
        "encrypt the certificates with PBE-SHA1-3DES",
    ),
    (
        "macalg",
        Any("DIGEST"),
        "the digest of the code that protects the package",
    ),
    ("macsaltlen", Count, "the bytes of its salt"),
    ("nomac", Flag, "make no such code"),
    ("iter", Count, "the rounds of hashing for the password"),
    ("noiter", Flag, "one round for the ciphers"),
    ("nomaciter", Flag, "one round for the code"),
    ("maciter", Flag, "nothing, since there are always more"),
    ("keyex", Flag, "mark the key as one to exchange keys with"),
    ("keysig", Flag, "mark the key as one to sign with"),
    ("CSP", Missing, ""),
    ("LMK", Missing, ""),
    ("jdktrust", Missing, ""),
    ("pbmac1_pbkdf2", Missing, ""),
    ("pbmac1_pbkdf2_md", Missing, ""),
];

pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[COMMON, APART, TOGETHER, trust::STORES, SOURCES];
    let own = match Args::read("pkcs12", tables, Rest::Cipher, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Put a key and its certificates into one file with a password, or take them \
                         out.\nThe name of a cipher, such as -aes128, chooses that of the keys that \
                         are taken out.";
            return super::help("pkcs12 [OPTION]...", about, tables);
        }
    };
    let ignored = |tables: &[Row], how: &str| {
        for (option, ..) in tables
            .iter()
            .filter(|row| row.1 != Missing && own.has(row.0))
        {
            bu_sys::eprintln!("Warning: -{option} option ignored {how} -export");
        }
    };
    let schemes = [scheme(&own, "certpbe")?, scheme(&own, "keypbe")?];
    match own.has("export") {
        true => {
            ignored(APART, "with");
            if let Some(name) = own.others.last() {
                bu_sys::eprintln!("Warning: output encryption option -{name} ignored with -export");
            }
            together(&own, schemes)
        }
        false => {
            ignored(TOGETHER, "without");
            apart(&own)
        }
    }
}
/// What an option names to encrypt with. None without it, and nothing inside for NONE.
fn scheme(own: &Args, option: &str) -> Result<Option<Option<Scheme>>> {
    let Some(name) = own.text(option) else {
        return Ok(None);
    };
    let older = |own| Ok(Some(Some(Scheme::Older(own))));
    match &name[..] {
        "NONE" => return Ok(Some(None)),
        "PBE-SHA1-3DES" | "pbeWithSHA1And3-KeyTripleDES-CBC" => return older(Cipher::Des3),
        "PBE-SHA1-RC2-128" | "pbeWithSHA1And128BitRC2-CBC" if own.has("legacy") => {
            return older(Cipher::Rc2(16))
        }
        "PBE-SHA1-RC2-40" | "pbeWithSHA1And40BitRC2-CBC" if own.has("legacy") => {
            return older(Cipher::Rc2(5))
        }
        own if own.starts_with("PBE-") || own.starts_with("pbeWith") => {
            return fail(format!(
                "The way {own} to encrypt is not built, or needs -legacy"
            ));
        }
        _ => {}
    }
    if !ciphers::is(&name) {
        return Err(Fault {
            text: format!("Unknown PBE algorithm {name}\npkcs12: Use -help for summary."),
            status: 1,
        });
    }
    let cipher = ciphers::for_key(&[name.into_owned()])?;
    Ok(Some(cipher.map(Scheme::Usual)))
}
/// The password of the package and that of the other file.
fn passwords(own: &Args, option: &str, other: &str) -> Result<[Option<Secret>; 2]> {
    let first = own.text("password").or(own.text(option));
    files::passwords(first.as_deref(), own.text(other).as_deref())
}

fn apart(own: &Args) -> Result<()> {
    let path = own.value("in");
    let raw = files::read(path).or_else(|e| {
        let (name, why) = (keys::shown(path), bu_diag::file_error(&e));
        fail(format!("Can't open \"{name}\" for reading, {why}"))
    })?;
    let [given, second] = passwords(own, "passin", "passout")?;
    let cipher = ciphers::for_key(&own.others)?.unwrap_or(Cipher::Aes(32));
    if matches!(pkcs12::read(&raw, b""), Err(Shut::Broken)) {
        return fail(format!(
            "Could not find a PKCS #12 package in {}",
            keys::shown(path)
        ));
    }
    let password = match given {
        Some(own) => own,
        None => files::ask("Enter Import Password:", false)?,
    };
    let found = match pkcs12::read(&raw, &password.0) {
        Ok(found) => found,
        Err(Shut::Seal) if !own.has("nomacver") => {
            return fail("Mac verify error: invalid password?")
        }
        Err(_) => return fail("Error outputting keys and certificates"),
    };
    if own.has("info") || found.mac.is_none() {
        tell_mac(found.mac.as_ref());
    }
    let mut out = Out::open("pkcs12", own.value("out"), !own.has("nokeys"))?;
    let plain = own.has("nodes") || own.has("noenc");
    let mut save = Save {
        cipher: (!plain).then_some(cipher),
        password: second,
        ..Save::default()
    };
    show(own, &found, &mut out, &mut save)?;
    out.close()
}
fn tell_mac(mac: Option<&Mac>) {
    let Some(mac) = mac else {
        bu_sys::eprintln!("Warning: MAC is absent!");
        return;
    };
    let mut how = Der::sequence(&mac.how).unwrap_or(Der(&[]));
    let name = how.oid().map(long).unwrap_or_default();
    if name != "PBMAC1" {
        bu_sys::eprintln!("MAC: {name}, Iteration {}", mac.rounds);
        bu_sys::eprintln!("MAC length: {}, salt length: {}", mac.size, mac.salt);
        return;
    }
    let mut read = || {
        let mut kdf = how.seq()?.seq()?;
        kdf.oid()?;
        let mut costs = kdf.seq()?;
        let (salt, rounds) = (costs.read(4)?.len(), costs.number()?);
        let size = costs.number()?;
        Some((salt, rounds, size, long(costs.seq()?.oid()?)))
    };
    if let Some((salt, rounds, size, name)) = read() {
        bu_sys::eprintln!("MAC: PBMAC1 using PBKDF2, Iteration {rounds}");
        bu_sys::eprintln!("Key length: {size}, Salt length: {salt}");
        bu_sys::eprintln!("PBKDF2 PRF: {name}");
    }
}
/// How something is encrypted, in words.
fn told(how: &[u8]) -> String {
    let read = || {
        let mut own = Der::sequence(how)?;
        let kind = own.oid()?;
        let mut rest = own.seq()?;
        if short(kind) != "PBES2" {
            rest.read(4)?;
            return Some(format!("{}, Iteration {}", long(kind), rest.number()?));
        }
        let (mut kdf, mut cipher) = (rest.seq()?, rest.seq()?);
        let kdf_name = long(kdf.oid()?);
        let mut costs = kdf.seq()?;
        costs.read(4)?;
        let rounds = costs.number()?;
        if costs.peek() == Some(2) {
            costs.number()?;
        }
        let hash = costs.seq().and_then(|mut own| own.oid()).map(long);
        let hash = hash.unwrap_or("hmacWithSHA1".into());
        let cipher = short(cipher.oid()?).to_uppercase();
        Some(format!(
            "PBES2, {kdf_name}, {cipher}, Iteration {rounds}, PRF {hash}"
        ))
    };
    read().unwrap_or_default()
}
/// Whether something is encrypted with RC2, which only -legacy brings.
fn is_legacy(how: &[u8]) -> bool {
    let kind = Der::sequence(how).and_then(|mut own| own.oid());
    kind.is_some_and(|own| short(own).starts_with("PBE-SHA1-RC2"))
}
fn show(own: &Args, found: &Package, out: &mut Out, save: &mut Save) -> Result<()> {
    let tells = |text: &str, how: &[u8]| {
        if own.has("info") {
            let how = told(how);
            let between = if how.is_empty() { "" } else { ": " };
            bu_sys::eprintln!("{text}{between}{how}");
        }
    };
    let closed = |how: &[u8]| match is_legacy(how) && !own.has("legacy") {
        true => fail("Error outputting keys and certificates"),
        false => Ok(()),
    };
    for safe in &found.safes {
        match &safe.how {
            Some(how) => {
                tells("PKCS7 Encrypted data", how);
                closed(how)?;
            }
            None => tells("PKCS7 Data", &[]),
        }
        for bag in &safe.bags {
            match bag.content {
                Content::Certificate => tells("Certificate bag", &[]),
                Content::Key => tells("Key bag", &[]),
                Content::SealedKey => {
                    tells("Shrouded Keybag", &bag.how);
                    closed(&bag.how)?;
                }
                Content::Other => bu_sys::eprintln!("Warning unsupported bag type"),
            }
            if own.has("noout") {
                continue;
            }
            match bag.content {
                Content::Certificate if !own.has("nocerts") => {
                    let is_own = bag.attributes.iter().any(|own| own.0 == pkcs12::ID);
                    let skipped = is_own && own.has("cacerts") || !is_own && own.has("clcerts");
                    if !skipped {
                        certificate(out, bag);
                    }
                }
                Content::Key | Content::SealedKey if !own.has("nokeys") => key(out, bag, save)?,
                _ => {}
            }
        }
    }
    Ok(())
}
/// What stands beside a key or a certificate. Whoever made the package chose it, so it is shown
/// without control characters.
fn attributes(out: &mut Out, title: &str, all: &[(Vec<u8>, Vec<u8>)]) {
    if all.is_empty() {
        out.line(format!("{title}: <No Attributes>"));
        return;
    }
    out.line(title);
    for (kind, set) in all {
        let name = match &kind[..] {
            pkcs12::NAME | pkcs12::ID => short(kind),
            own => long(own),
        };
        let mut own = Der(set);
        let tag = own.peek();
        let value = tag.and_then(|tag| own.read(tag)).unwrap_or_default();
        let shown = match tag {
            Some(30) => printable(bu_tls::x509::text(30, value).as_bytes()),
            Some(12 | 18 | 19 | 20 | 22) => printable(value),
            Some(3 | 4) => {
                let value = if tag == Some(3) {
                    value.get(1..).unwrap_or_default()
                } else {
                    value
                };
                [text::capitals(value, " ").as_bytes(), b" "].concat()
            }
            Some(tag) => format!("<Unsupported tag {tag}>").into_bytes(),
            None => b"<No Values>".to_vec(),
        };
        out.add(format!("    {name}: "));
        out.line(shown);
    }
}
fn certificate(out: &mut Out, bag: &Bag) {
    let Some(view) = View::read(&bag.raw) else {
        bu_sys::eprintln!("Warning: a certificate of the package cannot be read");
        return;
    };
    attributes(out, "Bag Attributes", &bag.attributes);
    out.line(names::USUAL.titled("subject=", view.subject, 0));
    out.line(names::USUAL.titled("issuer=", view.issuer, 0));
    keys::put(out, false, "CERTIFICATE", &bag.raw);
}
/// What a PrivateKeyInfo has beside the key (RFC 5958 section 2).
fn beside(raw: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let read = || {
        let mut own = Der::sequence(raw)?;
        (own.read(2)?, own.seq()?, own.read(4)?);
        let mut set = Der(own.read(0xa0)?);
        let one = std::iter::from_fn(|| {
            let mut one = set.seq()?;
            Some((one.oid()?.to_vec(), one.read(49)?.to_vec()))
        });
        Some(one.collect())
    };
    read().unwrap_or_default()
}
fn key(out: &mut Out, bag: &Bag, save: &mut Save) -> Result<()> {
    let Some(key) = keys::opened(&bag.raw)? else {
        return fail("Error outputting keys and certificates");
    };
    attributes(out, "Bag Attributes", &bag.attributes);
    attributes(out, "Key Attributes", &beside(&bag.raw));
    // The password is asked for once what stands above is there to read.
    out.finished()?;
    out.add(&save.bytes(&key)?.0);
    Ok(())
}

fn together(own: &Args, [certificates, keys]: [Option<Option<Scheme>>; 2]) -> Result<()> {
    let [password, first] = passwords(own, "passout", "passin")?;
    let [third, _] = files::passwords(own.text("passcerts").as_deref(), None)?;
    let (no_key, no_certificate) = (own.has("nokeys"), own.has("nocerts"));
    if no_key && no_certificate {
        return fail("Nothing to export due to -noout or -nocerts and -nokeys");
    }
    if no_certificate && own.has("chain") {
        bu_sys::eprintln!("Warning: -chain option ignored with -nocerts");
    }
    let macs = match own.text("macalg") {
        None if own.has("legacy") => digests::SHA1,
        None => digests::SHA256,
        Some(name) => digests::named(&name)
            .ok_or_else(|| own.wrong(&format!("Unknown option or message digest: {name}")))?,
    };
    let Some(hash) = macs.hash().filter(|own| *own != Hash::Md5) else {
        return fail(format!(
            "A package with the digest {} is not built",
            macs.name
        ));
    };
    let path = own.value("in");
    // Standard input is there once, so one that has both is read once.
    let raw = match path {
        None => Some(keys::load(None, "certificates from -in file")?),
        Some(_) => None,
    };
    let key = match (no_key, own.value("inkey"), &raw) {
        (true, ..) => None,
        (_, Some(path), _) => Some(keys::private(
            Some(path),
            None,
            first.as_ref(),
            "private key from -inkey file",
        )?),
        (_, None, Some(raw)) => {
            let what = "private key from -in file";
            Some(keys::from(&raw.0, None, None, first.as_ref(), what)?)
        }
        (_, None, None) => Some(keys::private(
            path,
            None,
            first.as_ref(),
            "private key from -in file",
        )?),
    };
    let mut all: Vec<Vec<u8>> = Vec::new();
    let mut mine = None;
    if !no_certificate {
        all = match &raw {
            None => keys::certificates(path, None, first.as_ref(), "certificates from -in file")?,
            Some(raw) => {
                let own = keys::blocks(&raw.0, None, &[b"CERTIFICATE", b"X509 CERTIFICATE"]);
                let own: Vec<_> = own
                    .into_iter()
                    .filter(|own| View::read(own).is_some())
                    .collect();
                if own.is_empty() {
                    return fail("Could not find certificates from -in file from <stdin>");
                }
                own
            }
        };
        if let Some(key) = &key {
            let info = key.public();
            let at = all
                .iter()
                .position(|raw| View::read(raw).is_some_and(|own| same(own.info, &info)));
            let Some(at) = at else {
                let name = path.map_or(String::new(), |own| own.to_string_lossy().into_owned());
                return fail(format!("No cert in -in file '{name}' matches private key"));
            };
            mine = Some(all.remove(at));
        }
        let more = own.value("certfile").map(|path| {
            let what = "extra certificates from -certfile";
            keys::certificates(Some(path), None, third.as_ref(), what)
        });
        let more = more.transpose()?.unwrap_or_default();
        if own.has("chain") {
            let first = mine.as_ref().or(all.first()).cloned().unwrap_or_default();
            all.extend(chain(own, &first)?);
        }
        all.extend(more);
    }
    let password = match password {
        Some(own) => own,
        None => match files::ask("Enter Export Password:", true) {
            Ok(own) => own,
            Err(_) => return fail("Can't read Password"),
        },
    };
    let text = |own: std::borrow::Cow<str>| own.into_owned();
    let name = own.text("name").map(text);
    let id = mine.as_ref().map(|own| digests::SHA1.of(&[own]));
    let mut titles = own.all("caname").into_iter().map(text);
    let mut news = Vec::new();
    if let Some(raw) = mine {
        news.push(New {
            raw,
            name: name.clone(),
            id: id.clone(),
        });
    }
    news.extend(all.into_iter().map(|raw| New {
        raw,
        name: titles.next(),
        id: None,
    }));
    let mut privates = Vec::new();
    if let Some(key) = &key {
        privates.push(New {
            raw: marked(key, own)?,
            name,
            id,
        });
    }
    let usual = match own.has("legacy") {
        true => [Scheme::Older(Cipher::Rc2(5)), Scheme::Older(Cipher::Des3)],
        false => [Scheme::Usual(Cipher::Aes(32)); 2],
    };
    let certificates = match own.has("descert") {
        true => Some(Scheme::Older(Cipher::Des3)),
        false => certificates.unwrap_or(Some(usual[0])),
    };
    let rounds = own
        .number("iter")
        .map_or(keys::ROUNDS, |own| own.min(1 << 30) as u32);
    let one = |option| if own.has(option) { 1 } else { rounds };
    let salt = own.number("macsaltlen").unwrap_or(8);
    if salt > 64 {
        return fail("A salt of more than 64 bytes is not built");
    }
    let how = How {
        password: &password.0,
        certificates,
        keys: keys.unwrap_or(Some(usual[1])),
        rounds: one("noiter"),
        mac: (!own.has("nomac")).then_some(Seal {
            hash,
            rounds: one("nomaciter"),
            salt: salt as usize,
        }),
    };
    let raw = pkcs12::write(&news, &privates, &how).map_err(|_| super::make::no_random());
    for mut own in privates {
        bu_sys::wipe(&mut own.raw);
    }
    let mut out = Out::open("pkcs12", own.value("out"), true)?;
    out.add(raw?);
    out.close()
}
/// Whether two public keys are one, however the point of a curve is written.
fn same(one: &[u8], other: &[u8]) -> bool {
    one == other || keys::compressed(one) == keys::compressed(other)
}
/// The certificates behind the first one.
fn chain(own: &Args, first: &[u8]) -> Result<Vec<Vec<u8>>> {
    let trust = Trust::simple(own, own.value("untrusted"))?;
    let Some(answer) = trust.examine(first) else {
        return fail("");
    };
    match answer.events.iter().find(|own| own.0 != 0) {
        Some((code, _)) => fail(format!("Error getting chain: {}", explain(*code))),
        None => Ok(answer.chain.into_iter().skip(1).map(|own| own.0).collect()),
    }
}
/// The key as PrivateKeyInfo, with what it is for if an option says so. The value is a string of
/// bits as the extension of a certificate has it: the third one, or the first one.
fn marked(key: &Private, own: &Args) -> Result<Vec<u8>> {
    let raw = key.info().ok_or_else(|| fault("unable to write key"))?;
    let bits = match (own.has("keyex"), own.has("keysig")) {
        (true, _) => 0x10,
        (_, true) => 0x80,
        _ => return Ok(raw),
    };
    let secret = keys::secret(raw);
    let inside = Der::sequence(&secret.0).map_or(&[][..], |own| own.0);
    let unused = if bits == 0x10 { 4 } else { 7 };
    let kind = named("keyUsage").unwrap_or_default();
    let set = der::value(49, &der::value(3, &[unused, bits]));
    let one = der::sequence(&[&der::value(6, &kind), &set]);
    Ok(der::sequence(&[inside, &der::value(0xa0, &one)]))
}
