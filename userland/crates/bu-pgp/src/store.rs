//! The folder with the private keys: one file for each, named after its keygrip, in the form that
//! the agent of Debian reads and writes. A file has names with values, and one of the values is
//! the key, as a list (see [`crate::sexp`]).
//!
//! A new file is whole and on the disk before it has its name, so a key is never half there, and
//! an old one stays until the new one is. Whoever writes has the lock of the folder from the time at
//! which the old file is read until the new one has its place, so that gpg and its agent, and two
//! threads of one of them, never undo what the other one did.
use crate::{
    algorithm::{self, plain, Curve, Doing, Hash},
    cipher::{bytes, Cipher, Stretch},
    key::PublicKey,
    private::{Locked, Make, Private},
    ring::{beside, Lock},
    say::{hex, now, unhex, Failure, Result},
    sexp::{atom, pair, Item},
};
use bu_cipher::{
    aes::Aes,
    ocb::{Core, Ocb},
};
use bu_secret::Secret;
use std::{
    fs::{DirBuilder, File},
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt},
    },
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::Instant,
};

pub struct Store {
    pub folder: PathBuf,
}
/// Where a new file may be written. The lines of an old one stay in it.
#[derive(Clone, Copy, PartialEq)]
pub enum Over<'a> {
    /// Only where no file is.
    Nothing,
    /// Only over the one with this [`Kept::print`]. Where none is, somebody has deleted the key in
    /// the meantime, and to undo what somebody else changed is an error.
    Same(&'a [u8]),
    Any,
}
/// A line of the file with the keys for ssh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listed {
    pub grip: Vec<u8>,
    /// The seconds that its passphrase is remembered.
    pub life: Option<u32>,
    /// Its user has to agree to each use, or the line may say so in words that are not known.
    pub confirm: bool,
    pub is_off: bool,
    /// There is something in the line that is not known.
    pub is_odd: bool,
}
impl Listed {
    /// None for a line that names no key.
    pub fn read(line: &str) -> Option<Self> {
        let line = line.trim();
        if line.starts_with('#') {
            return None;
        }
        let (is_off, line) = match line.strip_prefix('!') {
            Some(own) => (true, own.trim_start()),
            None => (false, line),
        };
        let digits = |own: &[u8]| own.iter().all(u8::is_ascii_hexdigit);
        let at = line.as_bytes().windows(40).position(digits)?;
        let (before, own) = line.split_at(at);
        let (grip, rest) = own.split_at(40);
        let words: Vec<_> = rest.split_ascii_whitespace().collect();
        let life = words.first().and_then(|own| own.parse().ok());
        let flags = &words[usize::from(life.is_some())..];
        let is_word = rest.is_empty() || rest.starts_with(|c: char| c.is_ascii_whitespace());
        let is_known = |own: &&str| own.eq_ignore_ascii_case("confirm");
        let is_odd = !before.is_empty() || !is_word || !flags.iter().all(is_known);
        Some(Self {
            grip: unhex(grip.as_bytes())?,
            life: life.filter(|own| *own > 0),
            confirm: is_odd || !flags.is_empty(),
            is_off,
            is_odd,
        })
    }
}
/// What the file with the keys for ssh says.
pub struct List {
    /// For a key with two lines, the first one is here.
    pub all: Vec<Listed>,
    /// Why nobody can tell what the file says. One that is not there says nothing.
    fault: Option<String>,
}
impl List {
    /// The one in the folder of a user.
    pub fn of(home: &Path) -> Self {
        let path = home.join("sshcontrol");
        let (raw, fault) = match std::fs::read(&path) {
            Ok(own) => (own, None),
            // A link to nowhere is there.
            Err(e) if e.kind() == io::ErrorKind::NotFound && path.symlink_metadata().is_err() => {
                (Vec::new(), None)
            }
            Err(e) => (Vec::new(), Some(Failure::from(e).text)),
        };
        let mut all: Vec<Listed> = Vec::new();
        let text = String::from_utf8_lossy(&raw);
        for one in text.lines().filter_map(Listed::read) {
            if all.iter().all(|own| own.grip != one.grip) {
                all.push(one);
            }
        }
        Self { all, fault }
    }
    /// Whether the user of a key has to agree to each use. What the file may say counts as said.
    pub fn asks(&self, grip: &[u8]) -> bool {
        let mut all = self.all.iter();
        self.fault.is_some() || all.any(|own| own.confirm && own.grip == grip)
    }
    /// Whether a key is switched off for ssh.
    pub fn is_off(&self, grip: &[u8]) -> bool {
        self.all.iter().any(|own| own.is_off && own.grip == grip)
    }
    /// Why its user is asked, where the file does not say so in clear words.
    pub fn doubt(&self, grip: &[u8]) -> Option<String> {
        if let Some(why) = &self.fault {
            return Some(format!(
                "The file sshcontrol cannot be read ({why}), so each use of a key is asked for."
            ));
        }
        let mut all = self.all.iter();
        all.any(|own| own.is_odd && own.grip == grip).then(|| {
            let name = hex(grip);
            format!(
                "The line for {name} in sshcontrol is not clear, so each use of it is asked for."
            )
        })
    }
}
/// A file with a private key, as far as it can be read without a passphrase.
pub struct Kept {
    /// What stands in it besides the key, which stays there.
    lines: Vec<Vec<u8>>,
    /// What stands behind the key in its list.
    pub remark: Option<Vec<u8>>,
    pub form: Form,
    /// This is another one after each change of the key or its passphrase, and the same after one of
    /// the lines.
    pub print: Vec<u8>,
}
fn print(list: &Item) -> Vec<u8> {
    let mut all = Secret(Vec::with_capacity(list.size()));
    list.canonical(&mut all.0);
    Hash::SHA256.of(&[&all])
}
pub enum Form {
    Open(Private),
    /// As it came in a packet.
    Locked(Locked),
    /// As an agent guards it.
    Sealed(Sealed),
    /// The file says that the key is in a card.
    Card(Shadow),
}
/// Which card has a key: its serial number, and the name of the place there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shadow {
    pub serial: Vec<u8>,
    pub place: String,
}
impl Shadow {
    fn read(inner: &Item) -> Option<Self> {
        let own = inner.find("shadowed")?.list()?;
        // The word in front says how the list behind it is made.
        let own = own.get(2).filter(|_| own[1].bytes() == Some(b"t1-v1"))?;
        Some(Self {
            serial: own.list()?.first()?.bytes()?.to_vec(),
            place: own.list()?.get(1)?.text()?.into(),
        })
    }
    /// The text of a file for a key that is there.
    pub fn told(&self, key: &PublicKey) -> Result<Secret> {
        let mut all = public(key).ok_or_else(|| not("Unsupported algorithm"))?;
        all.push(Item::List(vec![
            atom("shadowed"),
            atom("t1-v1"),
            Item::List(vec![atom(&self.serial), atom(&self.place)]),
        ]));
        Ok(form(&told("shadowed-private-key", all)))
    }
}
/// The numbers of a key under AES-128 in the mode OCB, with a passphrase that is hashed many times.
pub struct Sealed {
    salt: Vec<u8>,
    total: usize,
    nonce: Vec<u8>,
    data: Vec<u8>,
    /// The public part, which nobody can change without the passphrase.
    about: Vec<u8>,
}
const SEAL: &str = "openpgp-s2k3-ocb-aes";
/// How many bytes are hashed at least, which is the most that a packet can ask for.
const LEAST: usize = 65_011_712;

fn not(why: &str) -> Failure {
    Failure::new(why, 84)
}
/// The name of the algorithm in a file, and those of its public and its private numbers.
fn names(algorithm: u8) -> (&'static str, &'static str, &'static str) {
    match algorithm {
        algorithm::RSA | algorithm::RSA_ENCRYPTS | algorithm::RSA_SIGNS => ("rsa", "ne", "dpqu"),
        algorithm::DSA => ("dsa", "pqgy", "x"),
        algorithm::ELGAMAL | algorithm::ELGAMAL_OLD => ("elg", "pgy", "x"),
        _ => ("ecc", "", "d"),
    }
}
/// The name of a curve as a file has it.
fn curve(key: &PublicKey) -> Option<&'static str> {
    key.curve().map(list_name)
}
pub fn list_name(own: &Curve) -> &'static str {
    match own.name {
        "ed25519" => "Ed25519",
        "ed448" => "Ed448",
        "cv25519" => "Curve25519",
        "cv448" => "X448",
        "nistp256" => "NIST P-256",
        "nistp384" => "NIST P-384",
        "nistp521" => "NIST P-521",
        own => own,
    }
}
/// A number with a zero in front where it would be below zero otherwise.
fn signed(raw: &[u8]) -> Secret {
    let own = plain(raw);
    let zero = own.first().is_none_or(|b| b & 128 != 0);
    let mut out = Secret(Vec::with_capacity(own.len() + 1));
    out.0.extend(&[0][..usize::from(zero)]);
    out.0.extend(own);
    out
}
fn number(name: &str, raw: &[u8]) -> Item {
    Item::List(vec![atom(name), Item::Atom(signed(raw))])
}
/// The public part of a list, without the end where the private numbers follow.
pub fn public(key: &PublicKey) -> Option<Vec<Item>> {
    let (name, letters, _) = names(key.algorithm);
    let mut all = vec![atom(name)];
    if name == "ecc" {
        let own = curve(key)?;
        all.push(pair("curve", own));
        match own {
            "Ed25519" | "Ed448" => all.push(pair("flags", "eddsa")),
            "Curve25519" | "X448" => all.push(pair("flags", "djb-tweak")),
            _ => {}
        }
        all.push(pair("q", &key.numbers[1]));
    }
    let letters = letters.chars().zip(&key.numbers);
    all.extend(letters.map(|(name, own)| number(&name.to_string(), own)));
    Some(all)
}
/// What a program asks for that makes a key.
pub fn request(make: Make) -> Item {
    let list = |own: Vec<Item>| Item::List(own);
    let own = match make {
        Make::Rsa(size) => list(vec![atom("rsa"), pair("nbits", size.to_string())]),
        Make::Curve(own, _) => {
            let mut flags = vec![atom("flags")];
            flags.extend(match own.does() {
                Doing::Edwards(_) => vec![atom("eddsa"), atom("comp")],
                Doing::X25519 | Doing::X448 => vec![atom("djb-tweak"), atom("comp")],
                _ => vec![atom("nocomp")],
            });
            let name = pair("curve", list_name(own));
            list(vec![atom("ecc"), name, list(flags)])
        }
    };
    list(vec![atom("genkey"), own])
}
/// The private numbers with their names.
fn secrets(own: &Private) -> Vec<Item> {
    let (_, _, letters) = names(own.key.algorithm);
    // A private key of Ed25519 is no number, and all of its bytes stand there.
    let whole = own.key.algorithm == algorithm::EDDSA;
    let one = |(name, own): (char, &Secret)| {
        let name = name.to_string();
        match whole {
            true => {
                let size = own.len().next_multiple_of(32);
                let own = crate::private::filled(own, size).map(Item::Atom);
                Item::List(vec![atom(name), own.unwrap_or_else(|| atom(b""))])
            }
            false => number(&name, own),
        }
    };
    letters.chars().zip(own.numbers()).map(one).collect()
}
/// The public key of a list that has one, private or not. It is one of no known time.
pub fn known(own: &Item) -> Option<PublicKey> {
    dated(own, 0, false)
}
/// The same for a key that was made at a time, and that encrypts or not where a curve does both.
pub fn dated(own: &Item, created: u32, encrypts: bool) -> Option<PublicKey> {
    let inner = own.list()?.get(1)?;
    let mut body = vec![4];
    body.extend(created.to_be_bytes());
    let mut add = |own: &[u8]| {
        body.extend((algorithm::bits(own) as u16).to_be_bytes());
        body.extend(plain(own));
    };
    let algorithm = match inner.name() {
        b"rsa" => algorithm::RSA,
        b"dsa" => algorithm::DSA,
        b"elg" => algorithm::ELGAMAL,
        b"ecc" | b"ecdsa" | b"ecdh" | b"eddsa" => {
            let name = inner.find("curve")?.list()?.get(1)?.text()?;
            let own = by_name(name)?;
            let point = inner.value("q")?;
            let algorithm = match own.does() {
                Doing::Edwards(_) => algorithm::EDDSA,
                Doing::X25519 | Doing::X448 => algorithm::ECDH,
                _ if encrypts => algorithm::ECDH,
                _ => algorithm::ECDSA,
            };
            let own_form = matches!(own.does(), Doing::Edwards(_) | Doing::X25519 | Doing::X448);
            let is_plain = own_form && point.len() % 2 == 0;
            // A number of its own form keeps its zeros behind a sign for that.
            let front = if is_plain { &b"\x40"[..] } else { b"" };
            add(&[front, point].concat());
            let mut own_part = vec![own.oid().len() as u8];
            own_part.extend(own.oid());
            body.splice(5..5, own_part);
            if algorithm == algorithm::ECDH {
                let (hash, cipher) = own.wraps();
                body.extend([3, 1, hash.0, cipher.0]);
            }
            body.insert(5, algorithm);
            return PublicKey::read(&body).ok().map(|own| own.0);
        }
        _ => return None,
    };
    let (_, letters, _) = names(algorithm);
    for name in letters.chars() {
        add(inner.value(&name.to_string())?);
    }
    body.insert(5, algorithm);
    PublicKey::read(&body).ok().map(|own| own.0)
}
/// The curve that a list calls by this name.
pub fn by_name(name: &str) -> Option<&'static Curve> {
    let own = Curve::names().filter_map(Curve::named);
    own.into_iter()
        .find(|own| list_name(own) == name)
        .or_else(|| Curve::named(name))
}
fn told(kind: &str, own: Vec<Item>) -> Item {
    Item::List(vec![atom(kind), Item::List(own)])
}
fn time() -> String {
    crate::say::stamp(now())
}
/// What the user set: how many bytes, or how many thousandths of a second it is to take.
static EFFORT: Mutex<(usize, u32)> = Mutex::new((0, 0));
/// What this machine does in that time. Load at another time makes no key weaker.
static MEASURED: Mutex<Option<(u32, usize)>> = Mutex::new(None);
/// Hash so many bytes for new files, or for so many thousandths of a second. 0 is for the usual
/// effort.
pub fn set_effort(bytes: usize, time: u32) {
    *EFFORT.lock().unwrap_or_else(PoisonError::into_inner) = (bytes, time);
}
fn hashed(bytes: usize) {
    let _ = crate::cipher::stretched(Hash::SHA1, &[0; 8], b"some passphrase", bytes, 16);
}
/// How many bytes are hashed in the time that was set, or in a tenth of a second.
pub fn measured() -> usize {
    const TRIAL: usize = 1 << 24;
    let time = match EFFORT.lock().unwrap_or_else(PoisonError::into_inner).1 {
        0 => 100,
        own => own,
    };
    let mut known = MEASURED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, own)) = known.filter(|own| own.0 == time) {
        return own;
    }
    let from = Instant::now();
    hashed(TRIAL);
    let spent = from.elapsed().as_micros().max(1);
    let own = TRIAL as u128 * u128::from(time) * 1000 / spent;
    // The number is a multiple of what a hash takes at once, and stands in the file as a word.
    let own = (own.clamp(LEAST as u128, 0x7fff_ffff) as usize) & !1023;
    *known = Some((time, own));
    own
}
/// How many bytes are hashed for a new file.
pub fn effort() -> usize {
    match EFFORT.lock().unwrap_or_else(PoisonError::into_inner).0 {
        // This few would be there by mistake.
        0..65_536 => {}
        own => return own.min(0x7fff_ffff) & !1023,
    }
    measured()
}
/// Hash as much as a new file asks for, to see how long that takes.
pub fn spend() {
    hashed(effort());
}
fn sealing(word: &[u8], salt: &[u8], total: usize) -> Option<Ocb> {
    let own = crate::cipher::stretched(Hash::SHA1, salt, word, total, 16)?;
    Some(Ocb::new(Core::Aes(Aes::new(&own))))
}
/// The whole key as a list, whose numbers are in the open.
pub fn opened(own: &Private) -> Result<Item> {
    let all = public(&own.key).ok_or_else(|| not("Unsupported algorithm"));
    let mut all = all?;
    all.extend(secrets(own));
    Ok(told("private-key", all))
}
/// The text of a file with a key under a passphrase, or in the open without one.
pub fn guarded(own: &Private, word: &[u8]) -> Result<Secret> {
    noted(own, word, None)
}
/// The same with a remark in the list, which a key for SSH has.
pub fn noted(own: &Private, word: &[u8], remark: Option<&[u8]>) -> Result<Secret> {
    let unusable = || not("Unsupported algorithm");
    let remark = remark.map(|own| pair("comment", own));
    if word.is_empty() {
        let mut all = opened(own)?;
        if let Item::List(all) = &mut all {
            all.extend(remark);
        }
        return Ok(form(&all));
    }
    let mut all = public(&own.key).ok_or_else(unusable)?;
    all.push(pair("protected-at", time()));
    let mut about = Vec::new();
    Item::List(all).canonical(&mut about);
    let text = Item::List(vec![Item::List(secrets(own))]);
    let mut data = Secret(Vec::with_capacity(text.size() + 16));
    text.canonical(&mut data.0);
    let (salt, nonce) = (bu_cipher::random::<8>()?, bu_cipher::random::<12>()?);
    let total = effort();
    let seal = sealing(word, &salt, total).ok_or_else(unusable)?;
    let tag = seal.seal(&nonce, &about, &mut data.0);
    data.0.extend(tag);
    let own = Sealed {
        salt: salt.into(),
        total,
        nonce: nonce.into(),
        data: data.to_vec(),
        about,
    };
    own.told(remark).ok_or_else(unusable)
}
/// The same for the numbers as they came in a packet, whose passphrase nobody has to know.
pub fn kept(key: &PublicKey, own: &Locked) -> Result<Secret> {
    let unusable = || not("Unsupported algorithm");
    let mut all = public(key).ok_or_else(unusable)?;
    let own = parts(key, own, false).ok_or_else(unusable)?;
    all.push(Item::List(vec![
        atom("protected"),
        atom("openpgp-native"),
        own,
    ]));
    Ok(form(&told("protected-private-key", all)))
}
/// The parts of a packet as a list. The names of algorithms are smaller where the list goes to a
/// program than where it stays in a file.
fn parts(key: &PublicKey, own: &Locked, is_sent: bool) -> Option<Item> {
    let algorithm = match key.algorithm {
        algorithm::RSA | algorithm::RSA_ENCRYPTS | algorithm::RSA_SIGNS => "RSA",
        algorithm::ELGAMAL => "ELG",
        algorithm::DSA => "DSA",
        algorithm::ECDH => "ECDH",
        algorithm::ECDSA => "ECDSA",
        algorithm::EDDSA => "EDDSA",
        _ => return None,
    };
    let algorithm = match is_sent {
        true => names(key.algorithm).0,
        false => algorithm,
    };
    let small = |own: &'static str| match is_sent {
        true => atom(own.to_ascii_lowercase()),
        false => atom(own),
    };
    let mut parts = vec![
        atom("openpgp-private-key"),
        pair("version", "4"),
        pair("algo", algorithm),
    ];
    let mut numbers = vec![atom("skey")];
    if let Some(own) = curve(key) {
        parts.push(pair("curve", own));
        numbers.extend([atom("_"), atom(&key.numbers[1])]);
    } else {
        for own in &key.numbers {
            numbers.extend([atom("_"), Item::Atom(signed(own))]);
        }
    }
    numbers.extend([atom("e"), atom(&own.data)]);
    parts.push(Item::List(numbers));
    if !is_sent {
        parts.push(pair("csum", "0"));
    }
    let how = &own.stretch;
    parts.push(Item::List(vec![
        atom("protection"),
        atom(if own.sums { "sum" } else { "sha1" }),
        small(own.cipher.name()),
        atom(&own.iv),
        atom(how.mode.to_string()),
        small(how.hash.name()),
        atom(how.salt),
        atom(how.count.to_string()),
    ]));
    Some(Item::List(parts))
}
/// The key as the parts of a packet, with a passphrase around it, for a program that writes one.
pub fn packed(own: &Private, word: &[u8]) -> Result<Item> {
    let key = &own.key;
    let raw = own.packet(Some(word), COUNT)?;
    let part = crate::private::Part::read(key, &raw[key.body.len()..])?;
    let crate::private::Part::Locked(part) = part else {
        return Err(not("Unsupported algorithm"));
    };
    parts(key, &part, true).ok_or_else(|| not("Unsupported algorithm"))
}
/// The private part of a packet, from a list with its parts.
pub enum Loose {
    Open(Private),
    Locked(Locked),
}
/// What a program sends that read a packet: the key and its private part.
pub fn unpacked(own: &Item) -> Result<(PublicKey, Loose)> {
    let broken = || Failure::new("Invalid S-expression", 83);
    if own.name() == b"private-key" {
        let key = known(own).ok_or_else(broken)?;
        return match Form::read(&key, own)? {
            Form::Open(own) => Ok((key, Loose::Open(own))),
            _ => Err(broken()),
        };
    }
    if own.name() != b"openpgp-private-key" {
        return Err(Failure::new("Unknown S-expression", 104));
    }
    let name = own.value("algo").unwrap_or_default().to_ascii_lowercase();
    let (name, letters) = match &name[..] {
        b"rsa" => ("rsa", "ne"),
        b"dsa" => ("dsa", "pqgy"),
        b"elg" | b"openpgp-elg" => ("elg", "pgy"),
        b"ecc" | b"ecdsa" | b"ecdh" | b"eddsa" => ("ecc", "q"),
        _ => return Err(not("Unsupported algorithm")),
    };
    let mut list = vec![atom(name)];
    if let Some(own) = own.value("curve") {
        list.push(pair("curve", own));
    }
    let numbers = own.find("skey").and_then(Item::list);
    let numbers = numbers.ok_or_else(broken)?[1..].chunks(2);
    for (name, own) in letters.chars().zip(numbers) {
        let own = own.get(1).and_then(Item::bytes);
        list.push(pair(&name.to_string(), own.ok_or_else(broken)?));
    }
    let key = known(&told("public-key", list)).ok_or_else(broken)?;
    let part = native(&key, own)?.ok_or_else(broken)?;
    Ok((key, part))
}
impl Form {
    /// What is in a list, for a key whose public part is known.
    fn read(key: &PublicKey, own: &Item) -> Result<Self> {
        let broken = || Failure::new("Invalid secret key file", 0);
        let kind = own.name();
        let inner = own.list().and_then(|own| own.get(1)).ok_or_else(broken)?;
        match kind {
            b"private-key" => {
                let (_, _, letters) = names(key.algorithm);
                let one = |name: char| Some(Secret(inner.value(&name.to_string())?.to_vec()));
                let numbers: Option<Vec<_>> = letters.chars().map(one).collect();
                Ok(Self::Open(Private::new(key, numbers.ok_or_else(broken)?)?))
            }
            b"protected-private-key" => {
                let guard = inner.find("protected").and_then(Item::list);
                let guard = guard.ok_or_else(broken)?;
                match guard.get(1).and_then(Item::bytes) {
                    Some(b"openpgp-native") => {
                        let own = native(key, guard.get(2).ok_or_else(broken)?)?;
                        Ok(match own.ok_or_else(broken)? {
                            Loose::Open(own) => Self::Open(own),
                            Loose::Locked(own) => Self::Locked(own),
                        })
                    }
                    Some(own) if own == SEAL.as_bytes() => {
                        let own = Sealed::read(inner, guard).ok_or_else(broken)?;
                        Ok(Self::Sealed(own))
                    }
                    own => Err(not(&format!(
                        "the file guards the key with '{}', which is not here",
                        crate::say::shown(own.unwrap_or_default())
                    ))),
                }
            }
            b"shadowed-private-key" => Ok(Self::Card(Shadow::read(inner).unwrap_or_default())),
            _ => Err(broken()),
        }
    }
    /// Whether it needs a passphrase.
    pub fn is_guarded(&self) -> bool {
        matches!(self, Self::Locked(_) | Self::Sealed(_))
    }
    /// The key. None where the passphrase is not the right one.
    pub fn open(&self, key: &PublicKey, word: &[u8]) -> Result<Option<Private>> {
        match self {
            Self::Locked(own) => own.open(key, word),
            Self::Sealed(own) => match own.text(word) {
                Some(text) => own.numbers(key, &text).map(Some),
                None => Ok(None),
            },
            _ => Ok(None),
        }
    }
}
/// The bytes of a list for a file.
pub fn form(own: &Item) -> Secret {
    // More than any form of it takes, so that no copy stays behind when it grows.
    let mut out = Secret(Vec::with_capacity(own.size() * 3 + 64));
    own.told(&mut out.0);
    out
}
/// The private part of a packet, from the list that keeps its parts.
fn native(key: &PublicKey, own: &Item) -> Result<Option<Loose>> {
    if own.value("protection") != Some(b"none") {
        return Ok(locked(own).map(Loose::Locked));
    }
    let all = own.find("skey").and_then(Item::list).unwrap_or_default();
    let all: Vec<_> = all.iter().skip(2).step_by(2).collect();
    // The private numbers are the last ones.
    let from = all.len().checked_sub(crate::private::count(key.algorithm));
    let own = from.map(|from| {
        let own = all[from..].iter().map(|own| own.bytes());
        own.map(|own| Some(Secret(own?.to_vec())))
            .collect::<Option<Vec<_>>>()
    });
    match own.flatten() {
        Some(own) => Private::new(key, own).map(|own| Some(Loose::Open(own))),
        None => Ok(None),
    }
}
fn locked(own: &Item) -> Option<Locked> {
    let guard = own.find("protection")?.list()?;
    let part = |at: usize| guard.get(at)?.bytes();
    let small = |at: usize| guard.get(at)?.text()?.parse::<u8>().ok();
    let sums = match part(1)? {
        b"sha1" => false,
        b"sum" => true,
        _ => return None,
    };
    let mode = small(4)?;
    let stretch = Stretch {
        mode,
        hash: Hash::named(part(5)?)?,
        salt: match part(6)? {
            own if own.len() == 8 => own.try_into().ok()?,
            _ => [0; 8],
        },
        count: small(7).unwrap_or(0),
    };
    let numbers = own.find("skey")?.list()?;
    // Each number has a letter in front that says whether it is encrypted.
    let mut numbers = numbers.get(1..)?.chunks(2);
    let last = numbers.find(|own| own[0].bytes() == Some(b"e"))?;
    let own = Locked {
        cipher: Cipher::named(part(2)?)?,
        stretch,
        iv: part(3)?.to_vec(),
        sums,
        data: last.get(1)?.bytes()?.to_vec(),
    };
    (own.iv.len() == own.cipher.block()).then_some(own)
}
impl Sealed {
    fn read(whole: &Item, guard: &[Item]) -> Option<Self> {
        let how = guard.get(2)?.list()?;
        let hash = how.first()?.list()?;
        if hash.first()?.bytes()? != b"sha1" {
            return None;
        }
        // What the tag covers is all but the numbers themselves.
        let mut about = vec![b'('];
        let others = whole
            .list()?
            .iter()
            .filter(|own| own.name() != b"protected");
        others.for_each(|own| own.canonical(&mut about));
        about.push(b')');
        let total: usize = hash.get(2)?.text()?.parse().ok()?;
        let own = Self {
            salt: hash.get(1)?.bytes()?.to_vec(),
            total,
            nonce: how.get(1)?.bytes()?.to_vec(),
            data: guard.get(3)?.bytes()?.to_vec(),
            about,
        };
        let sound = own.nonce.len() == 12 && own.data.len() >= 16 && total <= u32::MAX as usize;
        sound.then_some(own)
    }
    /// The text of the file, with a list more behind what the passphrase guards.
    fn told(&self, more: Option<Item>) -> Option<Secret> {
        let mut all = Item::read(&self.about)?;
        let hash = Item::List(vec![
            atom("sha1"),
            atom(&self.salt),
            atom(self.total.to_string()),
        ]);
        let guard = Item::List(vec![
            atom("protected"),
            atom(SEAL),
            Item::List(vec![hash, atom(&self.nonce)]),
            atom(&self.data),
        ]);
        if let Item::List(own) = &mut all {
            // The time stays the last one.
            own.insert(own.len() - 1, guard);
        }
        let Item::List(all) = all else { return None };
        let all = [atom("protected-private-key"), Item::List(all)];
        let all = all.into_iter().chain(more);
        Some(form(&Item::List(all.collect())))
    }
    fn text(&self, word: &[u8]) -> Option<Secret> {
        let seal = sealing(word, &self.salt, self.total)?;
        let (text, tag) = self.data.split_at(self.data.len() - 16);
        let mut text = Secret(text.to_vec());
        let right = seal.open(&self.nonce, &self.about, &mut text.0, tag);
        right.then_some(text)
    }
    fn numbers(&self, key: &PublicKey, text: &[u8]) -> Result<Private> {
        let (_, _, letters) = names(key.algorithm);
        let own = Item::read(text);
        let list = own.as_ref().and_then(Item::list);
        // The numbers are a list of their own, without a word in front.
        let all = list.and_then(<[Item]>::first).and_then(Item::list);
        let one = |name: char| {
            let own = all?.iter();
            let mut own = own.filter(|own| own.name() == name.to_string().as_bytes());
            Some(Secret(own.next()?.list()?.get(1)?.bytes()?.to_vec()))
        };
        let numbers: Option<Vec<_>> = letters.chars().map(one).collect();
        let broken = || Failure::new("Invalid secret key file", 0);
        Private::new(key, numbers.ok_or_else(broken)?)
    }
}
/// How many times a packet hashes for a new passphrase.
pub const COUNT: u8 = 255;
const _: () = assert!(bytes(COUNT) as usize == LEAST);

impl Store {
    pub fn new(home: &Path) -> Self {
        Self {
            folder: home.join("private-keys-v1.d"),
        }
    }
    pub fn path(&self, grip: &[u8]) -> PathBuf {
        self.folder.join(format!("{}.key", hex(grip)))
    }
    /// Whether there is a file for a key.
    pub fn has(&self, key: &PublicKey) -> bool {
        key.keygrip().is_some_and(|own| self.path(&own).exists())
    }
    /// The file of a key. None where there is none.
    pub fn read(&self, key: &PublicKey) -> Result<Option<Kept>> {
        let Some(grip) = key.keygrip() else {
            return Ok(None);
        };
        let raw = self.raw(&grip)?;
        raw.map(|raw| Kept::read(key, &raw)).transpose()
    }
    /// The bytes of the file with this keygrip.
    pub fn raw(&self, grip: &[u8]) -> Result<Option<Secret>> {
        match std::fs::read(self.path(grip)) {
            Ok(own) => Ok(Some(Secret(own))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    /// The key with this keygrip, of which nothing else is known.
    pub fn find(&self, grip: &[u8]) -> Result<Option<(PublicKey, Kept)>> {
        let raw = self.raw(grip)?;
        let own = raw.map(|raw| Kept::alone(&raw)).transpose()?;
        let right = |own: &(PublicKey, Kept)| own.0.keygrip().as_deref() == Some(grip);
        match own {
            // Whoever could write the file would have this key do what another one is asked for.
            Some(own) if !right(&own) => Err(Failure::new("Invalid secret key file", 0)),
            own => Ok(own),
        }
    }
    /// The keygrips of all keys that have a file.
    pub fn grips(&self) -> Vec<Vec<u8>> {
        let all = std::fs::read_dir(&self.folder).into_iter().flatten();
        let mut all: Vec<_> = all
            .flatten()
            .filter_map(|own| {
                let name = own.file_name();
                let own = name.as_bytes().strip_suffix(b".key")?;
                crate::say::unhex(own).filter(|own| own.len() == 20)
            })
            .collect();
        all.sort_unstable();
        all
    }
    /// The lock for each change in the folder, which is made where there is none.
    fn lock(&self) -> Result<Lock> {
        if !self.folder.exists() {
            let made = DirBuilder::new().mode(0o700).create(&self.folder);
            made.or_else(|e| match e.kind() {
                io::ErrorKind::AlreadyExists => Ok(()),
                _ => Err(e),
            })?;
        }
        Ok(Lock::folder(&self.folder)?)
    }
    /// The lines of an old file besides its key. An error where its key is not the one with this
    /// print. Only whoever has the lock knows that this stays so.
    fn lines(&self, grip: &[u8], own: Option<&[u8]>) -> Result<Option<Vec<Vec<u8>>>> {
        let Some(raw) = self.raw(grip)? else {
            return Ok(None);
        };
        let (lines, list) = Kept::split(&raw)?;
        match own.is_none_or(|own| own == print(&list)) {
            true => Ok(Some(lines)),
            false => Err(Failure::new("the key was changed meanwhile", 70)),
        }
    }
    /// Put a key into a file. This is false where `over` does not let it.
    pub fn put(&self, key: &PublicKey, raw: &[u8], over: Over<'_>) -> Result<bool> {
        let grip = key.keygrip().ok_or_else(|| not("Unsupported algorithm"))?;
        let path = self.path(&grip);
        let _one = self.lock()?;
        let is_there = path.exists();
        let old = match over {
            Over::Nothing if is_there => return Ok(false),
            Over::Same(_) if !is_there => return Ok(false),
            Over::Nothing => None,
            Over::Same(own) => self.lines(&grip, Some(own))?,
            // It takes the place of a broken one as well.
            Over::Any => self.lines(&grip, None).unwrap_or_default(),
        };
        let scratch = self.ready(&path, key, raw, old)?;
        if is_there {
            std::fs::rename(scratch.path(), &path)?;
            scratch.keep()?;
        } else {
            // A program that knows nothing of the lock may have been faster, and its file is as good.
            match std::fs::hard_link(scratch.path(), &path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
                Err(_) => {
                    std::fs::rename(scratch.path(), &path)?;
                    scratch.keep()?;
                }
            }
        }
        self.settled();
        Ok(true)
    }
    /// Give a line of the file with this keygrip another value, or take it away. This is false
    /// where there is no file.
    pub fn set(&self, grip: &[u8], name: &str, value: Option<&[u8]>) -> Result<bool> {
        let _one = self.lock()?;
        let Some(raw) = self.raw(grip)? else {
            return Ok(false);
        };
        let (mut lines, list) = Kept::split(&raw)?;
        Kept::set(&mut lines, name, value);
        let path = self.path(grip);
        let scratch = self.written(&path, &lines, &form(&list))?;
        std::fs::rename(scratch.path(), &path)?;
        scratch.keep()?;
        self.settled();
        Ok(true)
    }
    /// Give several keys new files in the place of those with these prints. All of the new ones are
    /// on the disk before the first one takes its place. An error has with it how many did, which are
    /// the first ones.
    pub fn change(
        &self,
        all: &[(&PublicKey, &[u8], &[u8])],
    ) -> std::result::Result<(), (Failure, usize)> {
        let _one = self.lock().map_err(|e| (e, 0))?;
        let ready = |(key, print, raw): &(&PublicKey, &[u8], &[u8])| {
            let grip = key.keygrip().ok_or_else(|| not("Unsupported algorithm"))?;
            let path = self.path(&grip);
            let old = self.lines(&grip, Some(print))?;
            let old = old.ok_or_else(|| Failure::new("No secret key", 17))?;
            Ok((self.ready(&path, key, raw, Some(old))?, path))
        };
        let ready: Result<Vec<_>> = all.iter().map(ready).collect();
        let ready = ready.map_err(|e| (e, 0))?;
        let mut done = Ok(());
        for (at, (new, path)) in ready.into_iter().enumerate() {
            if let Err(e) = std::fs::rename(new.path(), &path) {
                done = Err((e.into(), at));
                break;
            }
            // It has its place now, whatever becomes of the list of files to clean up.
            let _ = new.keep();
        }
        self.settled();
        done
    }
    /// Remove the new files for a key that programs left behind which were killed: whoever has the
    /// lock is the only one with such a file.
    fn sweep(&self, path: &Path) {
        let Some(name) = path.file_name() else { return };
        let front = [name.as_bytes(), b".new-"].concat();
        let all = std::fs::read_dir(&self.folder);
        for own in all.into_iter().flatten().flatten() {
            if own.file_name().as_bytes().starts_with(&front) {
                let _ = std::fs::remove_file(own.path());
            }
        }
    }
    /// The new file for a key under another name, whole and on the disk.
    fn ready(
        &self,
        path: &Path,
        key: &PublicKey,
        raw: &[u8],
        old: Option<Vec<Vec<u8>>>,
    ) -> Result<bu_sys::ScratchFile> {
        let lines = old.unwrap_or_else(|| match key.created {
            0 => Vec::new(),
            own => vec![format!("Created: {}\n", crate::say::stamp(own.into())).into_bytes()],
        });
        self.written(path, &lines, raw)
    }
    fn written(&self, path: &Path, lines: &[Vec<u8>], raw: &[u8]) -> Result<bu_sys::ScratchFile> {
        self.sweep(path);
        // It never grows, so that no copy stays behind.
        let size: usize = lines.iter().map(Vec::len).sum();
        let mut out = Secret(Vec::with_capacity(size + raw.len() + 16));
        lines.iter().for_each(|own| out.0.extend(own));
        out.0.extend(b"Key: ");
        out.0.extend(raw);
        out.0.push(b'\n');
        let (scratch, mut file) = bu_sys::ScratchFile::create(beside(path)?)?;
        file.write_all(&out)?;
        file.sync_all()?;
        Ok(scratch)
    }
    /// Delete the file of a key. False where there is none.
    pub fn remove(&self, key: &PublicKey) -> Result<bool> {
        let grip = key.keygrip();
        grip.map_or(Ok(false), |grip| self.remove_file(&grip))
    }
    pub fn remove_file(&self, grip: &[u8]) -> Result<bool> {
        if !self.folder.exists() {
            return Ok(false);
        }
        let _one = self.lock()?;
        let path = self.path(grip);
        // The key is in these as well.
        self.sweep(&path);
        match std::fs::remove_file(path) {
            Ok(()) => {
                self.settled();
                Ok(true)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
    /// Not every system can sync a folder.
    fn settled(&self) {
        let _ = File::open(&self.folder).and_then(|own| own.sync_all());
    }
    /// Whether others can read what is in the folder.
    pub fn is_exposed(&self) -> bool {
        std::fs::metadata(&self.folder).is_ok_and(|own| own.mode() & 0o77 != 0)
    }
}
impl Kept {
    pub fn read(key: &PublicKey, raw: &[u8]) -> Result<Self> {
        let (lines, own) = Self::split(raw)?;
        Self::made(key, lines, &own)
    }
    /// The same for a file that is all there is of a key.
    pub fn alone(raw: &[u8]) -> Result<(PublicKey, Self)> {
        let (lines, own) = Self::split(raw)?;
        let key = known(&own).ok_or_else(|| Failure::new("Invalid secret key file", 0))?;
        let own = Self::made(&key, lines, &own)?;
        Ok((key, own))
    }
    fn made(key: &PublicKey, lines: Vec<Vec<u8>>, own: &Item) -> Result<Self> {
        Ok(Self {
            lines,
            remark: own.value("comment").map(<[u8]>::to_vec),
            form: Form::read(key, own)?,
            print: print(own),
        })
    }
    fn is_named(line: &[u8], name: &str) -> bool {
        let end = line.iter().position(|b| *b == b':');
        end.is_some_and(|end| line[..end].eq_ignore_ascii_case(name.as_bytes()))
    }
    /// The first word behind a name in the file.
    pub fn attribute(&self, name: &str) -> Option<&[u8]> {
        let line = self.lines.iter().find(|own| Self::is_named(own, name))?;
        Some(line[name.len() + 1..].trim_ascii())
    }
    fn set(lines: &mut Vec<Vec<u8>>, name: &str, value: Option<&[u8]>) {
        let at = lines.iter().position(|own| Self::is_named(own, name));
        let new = value.map(|own| [name.as_bytes(), b": ", own, b"\n"].concat());
        match (at, new) {
            (Some(at), Some(new)) => lines[at] = new,
            (Some(at), None) => drop(lines.remove(at)),
            (None, new) => lines.extend(new),
        }
    }
    /// Whether the user has to agree to each use of the key: `Confirm: yes`, or `restricted` for
    /// uses by programs on other machines (`far`) alone. A word that is not known asks as well.
    pub fn asks(&self, far: bool) -> bool {
        let own = self.attribute("Confirm").unwrap_or_default();
        let own = String::from_utf8_lossy(own).to_ascii_lowercase();
        match &own[..] {
            "" | "no" | "false" | "0" => false,
            "restricted" => far,
            _ => true,
        }
    }
    /// The lines besides the key, and the list with the key.
    pub fn split(raw: &[u8]) -> Result<(Vec<Vec<u8>>, Item)> {
        let broken = || Failure::new("Invalid secret key file", 0);
        // The oldest files have nothing but the list.
        if raw.trim_ascii_start().starts_with(b"(") {
            let own = Item::read(raw).ok_or_else(broken)?;
            return Ok((Vec::new(), own));
        }
        let mut lines: Vec<Vec<u8>> = Vec::new();
        let mut list: Option<Secret> = None;
        let mut in_key = false;
        for line in raw.split_inclusive(|b| *b == b'\n') {
            let goes_on = line.first().is_some_and(|b| matches!(b, b' ' | b'\t'));
            if !goes_on {
                let name = line.iter().position(|b| *b == b':').map(|at| &line[..at]);
                in_key = name.is_some_and(|own| own.eq_ignore_ascii_case(b"key"));
                if in_key {
                    if list.is_some() {
                        return Err(broken());
                    }
                    let mut own = Secret(Vec::with_capacity(raw.len()));
                    own.0.extend(&line[4..]);
                    list = Some(own);
                    continue;
                }
            }
            match &mut list {
                // The end of the line before and the first blank are no part of the value, and a
                // word can go over it.
                Some(own) if in_key => {
                    let end = own.trim_ascii_end().len();
                    own.0.truncate(end);
                    own.0.extend(&line[1..]);
                }
                _ => lines.push(line.to_vec()),
            }
        }
        let list = list.ok_or_else(broken)?;
        let own = Item::read(&list).ok_or_else(broken)?;
        // A line without its end would run into the next one.
        if let Some(own) = lines.last_mut().filter(|own| !own.ends_with(b"\n")) {
            own.push(b'\n');
        }
        Ok((lines, own))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::private::Make;

    /// The two keys of a key that Debian's program made for this test, and the files of its agent.
    const KEYS: [&str; 3] = [
        "046b34fdf616092b06010401da470f010107402c13474f319643a8f7660f9ebdf32b574d407bc93313a8f6340745d760b02b88",
        "046b34fdf6120a2b06010401975501050101074056a84f593b27bf4d40fe4b0e0286cd5f77eb3e41eb8ac5fcd170d5a37ef7275703010807",
        "046b34fdf613082a8648ce3d0301070203042df62b8c75a071d960d8798b78b0fce3983eff10b7d4b3052c2a6c172122723e7b50eb6c27a6852d4cc8b3706eb9572fa3d43c0e98f6fa21fe2ba532b7c374c5",
    ];
    const FILES: [&str; 4] = [
        r##"Created: 20261230T124958
Key: (protected-private-key (ecc (curve Ed25519)(flags eddsa)(q
  #402C13474F319643A8F7660F9EBDF32B574D407BC93313A8F6340745D760B02B88#)
 (protected openpgp-s2k3-ocb-aes ((sha1 #BE66C42173386905#
  "495572992")#D1503426B6BA1271EDF5FBF2#)#540586F8FD56A32589FA24358EF59
 CF686E30DBDF495FB5E5389E8C7BFDA7E11BA39F8A641256CFF7E1E69C1DF0E57D1015
 B20E94A269B46909A2344#)(protected-at "20261230T124958")))
"##,
        r##"Created: 20261230T124958
Label: mine
Key: (protected-private-key (ecc (curve Curve25519)(flags djb-tweak)(q
  #4056A84F593B27BF4D40FE4B0E0286CD5F77EB3E41EB8AC5FCD170D5A37EF72757#)
 (protected openpgp-s2k3-ocb-aes ((sha1 #4B50EC113FF9C8DA#
  "495572992")#71FE9FF9E4CD43B55BBAD3EA#)#34AA3ECE79A4F75B6C58DFADD951C
 2D836D6289B722E1809225D993D717FEB71974F18109102F398F498B37932E708E50A3
 D167195DF03DDBE65FB7B#)(protected-at "20261230T125000")))
"##,
        r##"Key: (protected-private-key (ecc (curve Ed25519)(flags eddsa)(q
  #402C13474F319643A8F7660F9EBDF32B574D407BC93313A8F6340745D760B02B88#)
 (protected openpgp-native (openpgp-private-key (version "4")(algo
  EDDSA)(curve Ed25519)(skey _ #402C13474F319643A8F7660F9EBDF32B574D407
 BC93313A8F6340745D760B02B88# e #EE2E51AAA5CA6161D359A0541E662FBE187554
 2E2BA4EC81493F2FCD44ABDB9C403F1C32E627DEACEEFFE837710A88812DECA0CE482F
 #)(csum "0")(protection sha1 AES #99F647C08B3735C014BC149E1D82D544#
  "3" SHA1 #ED8A61C4DC598669# "255")))))"##,
        // A line ends within a word.
        r##"Created: 20261230T142941
Key: (protected-private-key (ecc (curve "NIST P-256")(q
  #042DF62B8C75A071D960D8798B78B0FCE3983EFF10B7D4B3052C2A6C172122723E7B
 50EB6C27A6852D4CC8B3706EB9572FA3D43C0E98F6FA21FE2BA532B7C374C5#)(prote
 cted openpgp-s2k3-ocb-aes ((sha1 #055BBFDB0E864E10#
  "599855104")#F260F98BFBF7A26ED461CAFB#)#6F91AE90E120DD1757AD14509B8DD
 021FEA1602A7BC2A74A0D234CFF57D18CB5B829262870CBFA2A1D80FACC247BB634CFD
 80D62710E1178D000AB44#)(protected-at "20261230T142944")))
"##,
    ];
    fn key(hex: &str) -> PublicKey {
        let raw = crate::say::unhex(hex.as_bytes()).unwrap();
        PublicKey::read(&raw).unwrap().0
    }
    #[test]
    fn files_of_the_agent_are_read() {
        let [one, two, three] = KEYS.map(key);
        for (key, file) in [&one, &two, &one, &three].into_iter().zip(FILES) {
            let kept = Kept::read(key, file.as_bytes()).unwrap();
            assert!(kept.form.is_guarded() && kept.form.open(key, b"abd").unwrap().is_none());
            assert!(kept.form.open(key, b"abc").unwrap().is_some());
        }
        let kept = Kept::read(&two, FILES[1].as_bytes()).unwrap();
        assert_eq!(kept.lines[1], b"Label: mine\n");
        // The numbers of one key under the name of another one.
        let kept = Kept::read(&two, FILES[0].as_bytes()).unwrap();
        assert!(kept.form.open(&two, b"abc").is_err());
        // Somebody wrote another public part into the file.
        let odd = FILES[0].replace("402C13", "402C14");
        let kept = Kept::read(&one, odd.as_bytes()).unwrap();
        assert!(kept.form.open(&one, b"abc").unwrap().is_none());
    }
    /// A file is enough to know the key, but for its time, and whatever is changed in one is no
    /// other key.
    #[test]
    fn a_file_alone_is_a_key() {
        let own = [
            // What a program stored that had no passphrase to guard it with.
            r##"Created: 20261231T025905
Key: (protected-private-key (ecc (curve Ed25519)(flags eddsa)(q
  #403BF2D644B6D229087BD52A8DEA61E4A807EA741A8D457ABC4F46E2D133FDF925#)
 (protected openpgp-native (openpgp-private-key (version "4")(algo
  EDDSA)(curve Ed25519)(skey _ #403BF2D644B6D229087BD52A8DEA61E4A807EA7
 41A8D457ABC4F46E2D133FDF925# _ #49130A7673C3AD36D1780101A81406DDA9F577
 DFC135FF03AE95040089410536#)(csum "3606")(protection none)))))
"##,
        ];
        let all: Vec<_> = FILES
            .iter()
            .chain(&own)
            .map(|own| own.as_bytes().to_vec())
            .collect();
        let grips = KEYS.map(|own| key(own).keygrip());
        for (file, grip) in all.iter().zip([0, 1, 0, 2]) {
            assert_eq!(Kept::alone(file).unwrap().0.keygrip(), grips[grip]);
        }
        let (_, kept) = Kept::alone(&all[4]).unwrap();
        assert!(matches!(kept.form, Form::Open(_)));
        assert_eq!(kept.attribute("created"), Some(&b"20261231T025905"[..]));
        let mut lines = kept.lines;
        Kept::set(&mut lines, "Label", Some(b"x"));
        Kept::set(&mut lines, "Created", None);
        assert_eq!(lines, [b"Label: x\n"]);
        bu_damage::run("key files", 20_000, 1 << 20, &all, |raw| {
            let _ = Kept::alone(raw);
        });
    }
    #[test]
    fn what_is_written_is_read() {
        let home = std::env::temp_dir().join(format!("bu-pgp-store-{}", std::process::id()));
        std::fs::create_dir(&home).unwrap();
        let store = Store::new(&home);
        let curves = [
            "ed25519",
            "cv25519",
            "nistp256",
            "nistp521",
            "brainpoolP384r1",
        ];
        let curves = curves.map(|own| Make::Curve(Curve::named(own).unwrap(), own == "cv25519"));
        for make in curves.into_iter().chain([Make::Rsa(1024)]) {
            let own = make.key(7).unwrap();
            let remarked = noted(&own, b"word", Some(b"some \"\\ text")).unwrap();
            let (found, kept) = Kept::alone(&remarked).unwrap();
            assert_eq!(found.keygrip(), own.key.keygrip(), "{make:?}");
            assert_eq!(kept.remark.as_deref(), Some(&b"some \"\\ text"[..]));
            let (found, part) = unpacked(&packed(&own, b"word").unwrap()).unwrap();
            assert_eq!(found.keygrip(), own.key.keygrip(), "{make:?}");
            let Loose::Locked(part) = part else {
                panic!("{make:?}");
            };
            assert!(part.open(&found, b"word").unwrap().is_some(), "{make:?}");
            let same = |other: &Private| {
                let mut all = own.numbers().iter().zip(other.numbers());
                assert!(all.all(|(a, b)| a[..] == b[..]), "{make:?}");
            };
            let open = guarded(&own, b"").unwrap();
            assert!(!store.put(&own.key, &open, Over::Same(b"")).unwrap());
            assert!(store.put(&own.key, &open, Over::Nothing).unwrap());
            assert!(!store.put(&own.key, b"other", Over::Nothing).unwrap());
            let kept = store.read(&own.key).unwrap().unwrap();
            match &kept.form {
                Form::Open(own) => same(own),
                _ => panic!("{make:?}"),
            }
            let raw = guarded(&own, b"word").unwrap();
            assert!(!kept.asks(true));
            let old = kept.print;
            // One changes a line while another one changes the key.
            std::thread::scope(|scope| {
                let grip = own.key.keygrip().unwrap();
                let store = &store;
                scope.spawn(move || {
                    for own in [&b"no"[..], b"restricted"] {
                        assert!(store.set(&grip, "Confirm", Some(own)).unwrap());
                    }
                });
                assert!(store.put(&own.key, &raw, Over::Any).unwrap());
            });
            let kept = store.read(&own.key).unwrap().unwrap();
            assert!(kept.lines.len() == 2 && kept.lines[0].starts_with(b"Created: "));
            assert!(kept.asks(true) && !kept.asks(false));
            same(&kept.form.open(&own.key, b"word").unwrap().unwrap());

            // Whoever opened the key before that changes nothing now, and a line is no such change.
            assert!(store.put(&own.key, &open, Over::Same(&old)).is_err());
            assert!(store.change(&[(&own.key, &old, &open)]).is_err());
            let grip = own.key.keygrip().unwrap();
            store.set(&grip, "Label", Some(b"x")).unwrap();
            store.change(&[(&own.key, &kept.print, &raw)]).unwrap();

            let raw = own.packet(Some(b"word"), 0).unwrap();
            let rest = PublicKey::read(&raw).unwrap().1;
            let Ok(crate::private::Part::Locked(locked)) =
                crate::private::Part::read(&own.key, rest)
            else {
                panic!("{make:?}");
            };
            let raw = kept_text(&own.key, &locked);
            let again = Kept::read(&own.key, &raw).unwrap();
            same(&again.form.open(&own.key, b"word").unwrap().unwrap());

            let mode = |path: &Path| std::fs::metadata(path).unwrap().mode() & 0o777;
            let path = store.path(&own.key.keygrip().unwrap());
            assert_eq!((mode(&path), mode(&store.folder)), (0o600, 0o700));
            // A program was killed before its new file had its name.
            std::fs::write(path.with_extension("key.new-1"), b"").unwrap();
            assert!(store.remove(&own.key).unwrap() && !store.remove(&own.key).unwrap());
        }
        assert!(std::fs::read_dir(&store.folder).unwrap().next().is_none());
        std::fs::remove_dir_all(&home).unwrap();
    }
    fn kept_text(key: &PublicKey, own: &Locked) -> Vec<u8> {
        [b"Key: ", &super::kept(key, own).unwrap()[..]].concat()
    }
}
