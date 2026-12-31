//! `openssl ts` (openssl-ts(1ssl)): ask a time stamping authority for the time of a file, answer as
//! one, and check what one has answered (RFC 3161).
#[cfg(test)]
mod damaged;
mod data;

use super::{
    args::{Any, Args, Asked, Flag, Missing, Rest, Row, Title, SOURCES},
    ca::long_time,
    cms::signed::{self, Hand, Manner, SIGNED},
    config::Config,
    digests::{self, Kind},
    fault, files, generate, keys, make,
    names::SLASHES,
    req, text,
    trust::{self, Trust},
    x509::after,
    Fault, Result,
};
use bu_cipher::der::{self, sequence, value};
use bu_tls::x509::{self, explain, Purpose, View};
use data::{first, refusal, Accuracy, Answer, Imprint, Request, Stamp, Token, STAMP};
use std::{
    ffi::{OsStr, OsString},
    io::Read,
    time::{SystemTime, UNIX_EPOCH},
};

const TASKS: &[Row] = &[
    ("query", Flag, "ask for a time"),
    ("reply", Flag, "answer as an authority, or show an answer"),
    ("verify", Flag, "check an answer"),
];
const OPTIONS: &[Row] = &[
    ("", Title, "Files and what they hold"),
    (
        "in",
        Any("FILE"),
        "take the request or the answer of this file",
    ),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    ("text", Flag, "write it as text"),
    ("data", Any("FILE"), "the file that gets a time"),
    (
        "digest",
        Any("DIGITS"),
        "the digest of that, in place of the file",
    ),
    (
        "queryfile",
        Any("FILE"),
        "the request that the answer is for",
    ),
    ("token_in", Flag, "the file of -in holds a token alone"),
    ("token_out", Flag, "write the token of the answer alone"),
    ("", Title, "Requests"),
    (
        "tspolicy",
        Any("OID"),
        "the policy that the authority has to go by, or its usual one",
    ),
    ("no_nonce", Flag, "leave out the random number"),
    (
        "cert",
        Flag,
        "the answer should have the certificate of its signer",
    ),
    ("", Title, "Answers"),
    ("config", Any("FILE"), "read the settings from this file"),
    (
        "section",
        Any("SECTION"),
        "the section with those of the authority",
    ),
    ("signer", Any("FILE"), "the certificate of the authority"),
    ("inkey", Any("FILE"), "the private key of the authority"),
    (
        "chain",
        Any("FILE"),
        "certificates to send with that of the authority",
    ),
    (
        "passin",
        Any("SOURCE"),
        "where the password of the private key comes from",
    ),
    ("engine", Missing, ""),
    ("", Title, "Whom to trust, and other checks"),
    (
        "untrusted",
        Any("FILES"),
        "files with certificates that may stand between, with commas between them",
    ),
];

pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[TASKS, OPTIONS, trust::STORES, trust::LOOKS, SOURCES];
    let own = match Args::read("ts", tables, Rest::Digest, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Get a time for a file from a time stamping authority, answer as one, and \
                         check\nwhat one has answered. A digest such as -sha512 is the one of the \
                         request or of the\nsignature.";
            return super::help("ts -query|-reply|-verify [OPTION]...", about, tables);
        }
    };
    let tasks = TASKS.iter().filter(|row| own.has(row.0)).count();
    match tasks {
        0 => return Err(own.wrong("Must give one of -query, -reply, or -verify")),
        1 => {}
        _ => return Err(own.wrong("Must give only one of -query, -reply, or -verify")),
    }
    let run = Run { own: &own };
    let (config, shown) = req::settings(own.value("config"))?;
    bu_sys::eprintln!("Using configuration from {shown}");
    config.objects()?;
    if own.has("verify") {
        return run.verify();
    }
    match own.has("query") {
        true => run.query(),
        false => run.reply(&config),
    }
}

/// Why something failed, behind the name of the command.
fn why(text: impl std::fmt::Display) -> Fault {
    fault(format!("ts: {text}"))
}
fn load(path: Option<&OsStr>) -> Result<Vec<u8>> {
    files::read(path).map_err(|e| {
        let shown = path.unwrap_or(OsStr::new("standard input"));
        let (shown, reason) = (shown.to_string_lossy(), bu_diag::file_error(&e));
        fault(format!("Can't open \"{shown}\" for reading, {reason}"))
    })
}
/// The digest of a file, or of standard input.
fn hashed(kind: Kind, path: Option<&OsStr>) -> Result<Vec<u8>> {
    let shown = path.unwrap_or(OsStr::new("standard input"));
    let failed = |e: std::io::Error| {
        let (shown, reason) = (shown.to_string_lossy(), bu_diag::file_error(&e));
        fault(format!("Can't open \"{shown}\" for reading, {reason}"))
    };
    let mut from = files::source(path).map_err(failed)?;
    let mut own = kind.start(0);
    let mut part = vec![0; 1 << 16];
    loop {
        match from.read(&mut part) {
            Ok(0) => return Ok(own.finish()),
            Ok(size) => own.update(&part[..size]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(failed(e)),
        }
    }
}
/// A value that is shorter than its digest makes it stands for many files, and not for one.
fn sized(own: &Imprint) -> Result<()> {
    match own.fits() {
        true => Ok(()),
        false => Err(why("The digest is not as long as its name says")),
    }
}
/// Bytes from the digits of an option, some of which can have colons between them.
fn bytes(text: &str) -> Option<Vec<u8>> {
    generate::hex(text)
}

struct Run<'a> {
    own: &'a Args,
}
impl Run<'_> {
    fn write(&self, raw: &[u8]) -> Result<()> {
        let mut out = files::Out::open("", self.own.value("out"))?;
        match self.own.has("text") {
            true => out.foreign(raw)?,
            false => out.add(raw),
        }
        out.close()
    }
    fn query(&self) -> Result<()> {
        let own = self.own;
        if own.has("data") && own.has("digest") {
            return Err(own.usage());
        }
        let raw = match own.value("in") {
            Some(path) => {
                let raw = load(Some(path))?;
                let request = first(&raw).and_then(|own| Some((own, Request::read(own)?)));
                let bad = || why(format!("{} has no request", path.to_string_lossy()));
                let (own, request) = request.ok_or_else(bad)?;
                sized(&request.imprint)?;
                own.to_vec()
            }
            None => self.asked()?,
        };
        match Request::read(&raw).filter(|_| own.has("text")) {
            Some(request) => self.write(&request.show()),
            None => self.write(&raw),
        }
    }
    /// A new request.
    fn asked(&self) -> Result<Vec<u8>> {
        let own = self.own;
        let kind = digests::chosen(&own.others)?.unwrap_or(digests::SHA256);
        let failed = |text: String| fault(format!("{text}\ncould not create query"));
        if kind.is_long() {
            return Err(failed("ts: The length of this digest is not fixed".into()));
        }
        let hashed = match own.text("digest") {
            None => hashed(kind, own.value("data"))?,
            Some(text) => {
                let size = kind.bits / 8;
                let own = bytes(&text).filter(|own| own.len() == size);
                let bad = || failed(format!("bad digest, {size} bytes must be specified"));
                own.ok_or_else(bad)?
            }
        };
        let policy = match own.text("tspolicy") {
            None => None,
            Some(name) => Some(
                x509::named(&name)
                    .ok_or_else(|| failed(format!("cannot convert {name} to OID")))?,
            ),
        };
        let oid = x509::named(kind.name);
        let nonce = bu_cipher::random::<8>().map_err(|_| make::no_random())?;
        let request = Request {
            version: 1,
            imprint: Imprint {
                kind: &oid.ok_or_else(|| fault("ts: This digest has no identifier"))?,
                hashed: &hashed,
            },
            policy: policy.as_deref(),
            nonce: (!own.has("no_nonce")).then_some(&nonce[..]),
            certificate: own.has("cert"),
            extensions: Vec::new(),
        };
        Ok(request.der())
    }

    fn reply(&self, config: &Config) -> Result<()> {
        let own = self.own;
        let raw = match (own.value("in"), own.value("queryfile")) {
            (Some(path), None) => {
                let raw = load(Some(path))?;
                let shown = path.to_string_lossy();
                let raw = first(&raw);
                match own.has("token_in") {
                    true => raw.and_then(Token::read).map(|own| own.granted()),
                    false => raw
                        .filter(|own| Answer::read(own).is_some())
                        .map(<[u8]>::to_vec),
                }
                .ok_or_else(|| why(format!("{shown} has no answer of an authority")))?
            }
            (None, Some(path)) if !own.has("token_in") => {
                let made = load(Some(path)).and_then(|raw| self.answer(config, &raw));
                let made = made.map_err(|own| Fault {
                    text: format!("Response is not generated.\n{}", own.text),
                    ..own
                })?;
                bu_sys::eprintln!("Response has been generated.");
                made
            }
            _ => return Err(own.usage()),
        };
        let answer = Answer::read(&raw).ok_or_else(|| why("The answer is damaged"))?;
        if let Some(token) = &answer.token {
            sized(&token.stamp.imprint)?;
        }
        if !own.has("token_out") {
            return match own.has("text") {
                true => self.write(&answer.show()),
                false => self.write(&raw),
            };
        }
        match &answer.token {
            Some(token) if own.has("text") => self.write(&token.stamp.show()),
            Some(token) => self.write(token.raw),
            None => Err(why(format!(
                "The answer has no token: {}",
                answer.status.line()
            ))),
        }
    }
    /// The answer to a request. One that cannot be granted gets a refusal.
    fn answer(&self, config: &Config, raw: &[u8]) -> Result<Vec<u8>> {
        let office = Office::read(self.own, config)?;
        let refused = |(text, bit)| Ok(refusal(text, bit));
        let request = first(raw).and_then(Request::read);
        let Some(request) = request else {
            return refused(("Bad request format or system error.", Some(5)));
        };
        if let Some(no) = office.objection(&request) {
            return refused(no);
        }
        let Some(serial) = office.count()? else {
            return refused(("Error during serial number generation.", Some(17)));
        };
        Ok(match office.grant(&request, &serial) {
            Some(own) => own,
            None => refusal("Error during signature generation.", None),
        })
    }

    fn verify(&self) -> Result<()> {
        let own = self.own;
        let ways = ["data", "digest", "queryfile"];
        let ways = ways.iter().filter(|name| own.has(name)).count();
        if ways != 1 || !own.has("in") {
            return Err(own.usage());
        }
        if let Some(path) = own.value("CApath") {
            if !std::path::Path::new(path).is_dir() {
                let shown = path.to_string_lossy();
                return Err(own.wrong(&format!("Not a directory: {shown}")));
            }
        }
        let others = own.text("untrusted").unwrap_or_default().into_owned();
        let others: Vec<std::borrow::Cow<str>> = others
            .split([',', ' ', '\t', '\n'])
            .filter(|own| !own.is_empty())
            .map(Into::into)
            .collect();
        for path in &others {
            let what = "extra untrusted certs";
            let all = keys::certificates(Some(OsStr::new(&path[..])), None, None, what);
            for raw in all.unwrap_or_default() {
                let view = View::read(&raw);
                if let Some(view) = view.filter(|own| !own.is_for(Purpose::SignLists, true)) {
                    let holder = bu_tls::printable(&SLASHES.show(view.subject, 0));
                    let holder = String::from_utf8_lossy(&holder);
                    bu_sys::eprintln!(
                        "Warning: certificate from '{path}' with subject '{holder}' is not a CA cert"
                    );
                }
            }
        }
        let mut out = files::Out::standard();
        let good = Trust::read(own, &[], &others, &[]).and_then(|own| self.judge(own));
        out.line(match good {
            Ok(()) => "Verification: OK",
            Err(_) => "Verification: FAILED",
        });
        out.close()?;
        good
    }
    fn judge(&self, mut trust: Trust) -> Result<()> {
        let own = self.own;
        let path = own.value("in").unwrap_or_default();
        let raw = load(Some(path))?;
        let bad = |path: &OsStr, what| why(format!("{} has no {what}", path.to_string_lossy()));
        let made;
        let raw = match own.has("token_in") {
            true => {
                made = first(&raw).and_then(Token::read).map(|own| own.granted());
                made.as_deref()
            }
            false => first(&raw),
        };
        let answer = raw.and_then(Answer::read);
        let answer = answer.ok_or_else(|| bad(path, "answer of an authority"))?;
        let Some(token) = &answer.token else {
            let line = answer.status.line();
            return Err(why(format!("There is no time stamp: {line}")));
        };
        let query;
        let request = match own.value("queryfile") {
            None => None,
            Some(path) => {
                query = load(Some(path))?;
                let own = first(&query).and_then(Request::read);
                Some(own.ok_or_else(|| bad(path, "request"))?)
            }
        };
        let stamp = &token.stamp;
        sized(&stamp.imprint)?;
        signer(token, &mut trust)?;
        let expected = |good, text: &str| if good { Ok(()) } else { Err(why(text)) };
        expected(
            stamp.version == 1,
            "The version of the time stamp is unknown",
        )?;
        if let Some(request) = &request {
            expected(
                request.policy.is_none_or(|own| own == stamp.policy),
                "The time stamp is by another policy than the request asked for",
            )?;
            expected(
                request.imprint == stamp.imprint,
                "The time stamp is for something else",
            )?;
            // The answer repeats the number, so an older answer cannot stand in for it.
            let digits = |own: Option<&[u8]>| own.map(der::integer);
            expected(
                request.nonce.is_none() || digits(request.nonce) == digits(stamp.nonce),
                "The time stamp has another nonce than the request",
            )?;
            return Ok(());
        }
        let hash = match own.text("digest") {
            Some(text) => bytes(&text).ok_or_else(|| why("The digest has other than digits"))?,
            None => {
                let kind = stamp.imprint.digest();
                let kind = kind.ok_or_else(|| why("The digest of the time stamp is not built"))?;
                hashed(kind, own.value("data"))?
            }
        };
        expected(
            hash == stamp.imprint.hashed,
            "The time stamp is for something else",
        )
    }
}
/// Whether the signer of a token is one to trust, and signed it.
fn signer(token: &Token, trust: &mut Trust) -> Result<()> {
    let own = &token.signed;
    let [one] = &own.signers[..] else {
        return Err(why("The time stamp does not have one signer"));
    };
    let inner = own.certificates.iter().map(|own| own.to_vec());
    let mut all = inner.clone().chain(trust.others.iter().cloned());
    let Some(raw) = all.find(|raw| one.who.is(raw)) else {
        return Err(why("The certificate of the signer is missing"));
    };
    trust.others.extend(inner);
    trust.revoke(&own.lists);
    trust.purpose = trust.purpose.or(Some(Purpose::Stamp));
    let answer = trust.examine(&raw);
    let answer = answer.ok_or_else(|| why("The certificate of the signer is damaged"))?;
    if let Some((code, _)) = answer.events.iter().find(|own| own.0 != 0) {
        let text = explain(*code);
        return Err(why(format!("The signer is not trusted: {text}")));
    }
    let digest = signed::digest(one.digest);
    let digest = digest.ok_or_else(|| why("The signer used a digest that is not built"))?;
    let hashed = digest.of(&[own.content.unwrap_or_default()]);
    if one.signed.is_none() || !one.is_of(STAMP, &hashed) || !one.is_made_by(&raw, &hashed) {
        return Err(why("The signature is not that of the signer"));
    }
    // The signature has to name the certificate, since others can have the same key.
    if one.names(&raw) != Some(true) {
        return Err(why("The signature is for another certificate"));
    }
    match View::read(&raw).is_some_and(|view| token.stamp.is_by(&view)) {
        true => Ok(()),
        false => Err(why("The time stamp names another authority")),
    }
}

/// What an authority goes by.
struct Office {
    serial: String,
    hand: Hand,
    chain: Vec<Vec<u8>>,
    /// The digest that names the certificates, and whether those of the chain have a name too.
    naming: (Kind, bool),
    policy: Vec<u8>,
    others: Vec<Vec<u8>>,
    digests: Vec<Kind>,
    accuracy: [Option<Vec<u8>>; 3],
    digits: usize,
    ordering: bool,
    named: bool,
}
impl Office {
    fn read(own: &Args, config: &Config) -> Result<Self> {
        let missing =
            |section: &str, name| why(format!("cannot find config variable: {section}::{name}"));
        let section = match own.text("section") {
            Some(own) => own.into_owned(),
            None => config
                .get("tsa", "default_tsa")
                .ok_or_else(|| missing("tsa", "default_tsa"))?,
        };
        let bad = |name: &str| why(format!("bad value of config variable: {section}::{name}"));
        let setting = |name| config.get(&section, name);
        let needed = |option: &str, name| {
            let own = own.text(option).map(|own| own.into_owned());
            own.or_else(|| setting(name))
                .ok_or_else(|| missing(&section, name))
        };
        let yes = |name| match setting(name).as_deref() {
            None | Some("no") => Ok(false),
            Some("yes") => Ok(true),
            Some(_) => Err(bad(name)),
        };
        let list = |name: &str, text: &str| -> Result<Vec<String>> {
            let all: Vec<_> = text.split(',').map(|own| own.trim().to_string()).collect();
            match all.iter().any(String::is_empty) {
                true => Err(bad(name)),
                false => Ok(all),
            }
        };
        let serial = setting("serial").ok_or_else(|| missing(&section, "serial"))?;
        if setting("crypto_device").is_some_and(|own| own != "builtin") {
            return Err(why("Engines are not built"));
        }
        let path = needed("signer", "signer_cert")?;
        let certificate = keys::certificate(Some(path.as_ref()), None, None, "TSA certificate")?;
        let view = View::read(&certificate);
        if !view.is_some_and(|own| own.is_for(Purpose::Stamp, false)) {
            return Err(why(format!(
                "The certificate {path} is not for time stamps: it needs the critical extension \
                 extendedKeyUsage with timeStamping alone"
            )));
        }
        let path = own.text("chain").map(|own| own.into_owned());
        let chain = match path.or_else(|| setting("certs")) {
            Some(path) => keys::certificates(Some(path.as_ref()), None, None, "TSA chain")?,
            None => Vec::new(),
        };
        let path = needed("inkey", "signer_key")?;
        let [password, _] = files::passwords(own.text("passin").as_deref(), None)?;
        let key = keys::private(Some(path.as_ref()), None, password.as_ref(), "TSA key")?;
        let digest = match digests::chosen(&own.others)? {
            Some(own) => own,
            None => {
                let own = setting("signer_digest");
                let own = own.ok_or_else(|| missing(&section, "signer_digest"))?;
                digests::named(&own).ok_or_else(|| bad("signer_digest"))?
            }
        };
        let naming = match setting("ess_cert_id_alg") {
            None => digests::SHA256,
            Some(own) => digests::named(&own)
                .filter(|own| !own.is_long())
                .ok_or_else(|| bad("ess_cert_id_alg"))?,
        };
        let policy = needed("tspolicy", "default_policy")?;
        let policy = x509::named(&policy).ok_or_else(|| bad("default_policy"))?;
        let mut others = Vec::new();
        for name in setting("other_policies")
            .map(|own| list("other_policies", &own))
            .transpose()?
            .unwrap_or_default()
        {
            others.push(x509::named(&name).ok_or_else(|| bad("other_policies"))?);
        }
        let mut accepted = Vec::new();
        let all = setting("digests").ok_or_else(|| missing(&section, "digests"))?;
        for name in list("digests", &all)? {
            let own = digests::named(&name).filter(|own| !own.is_long());
            accepted.push(own.ok_or_else(|| bad("digests"))?);
        }
        let mut accuracy = [None, None, None];
        for part in setting("accuracy")
            .map(|own| list("accuracy", &own))
            .transpose()?
            .unwrap_or_default()
        {
            let (name, number) = part.split_once(':').unwrap_or((&part, "0"));
            let names = [("secs", u32::MAX), ("millisecs", 999), ("microsecs", 999)];
            let at = names.iter().position(|own| own.0 == name.trim());
            let at = at.ok_or_else(|| bad("accuracy"))?;
            let number = number.trim().parse::<u32>().ok();
            let number = number.filter(|own| *own <= names[at].1);
            let number = number.ok_or_else(|| bad("accuracy"))?;
            accuracy[at] = (number > 0).then(|| number.to_be_bytes().to_vec());
        }
        let digits = setting("clock_precision_digits").map(|own| own.trim().parse());
        let digits = digits.unwrap_or(Ok(0)).ok().filter(|own| *own <= 6);
        Ok(Self {
            serial,
            hand: Hand {
                certificate,
                key,
                digest,
                how: make::How::default(),
            },
            chain,
            naming: (naming, yes("ess_cert_id_chain")?),
            policy,
            others,
            digests: accepted,
            accuracy,
            digits: digits.ok_or_else(|| bad("clock_precision_digits"))?,
            ordering: yes("ordering")?,
            named: yes("tsa_name")?,
        })
    }
    /// Why a request gets no time, and the bit that says so.
    fn objection(&self, own: &Request) -> Option<(&'static str, Option<usize>)> {
        if own.version != 1 {
            return Some(("Bad request version.", Some(2)));
        }
        let Some(kind) = own
            .imprint
            .digest()
            .filter(|own| self.digests.contains(own))
        else {
            return Some(("Message digest algorithm is not supported.", Some(0)));
        };
        if own.imprint.hashed.len() * 8 != kind.bits {
            return Some(("Bad message digest.", Some(5)));
        }
        let mut known = self.others.iter().chain([&self.policy]);
        if own
            .policy
            .is_some_and(|own| !known.any(|known| known == own))
        {
            return Some(("Requested policy is not supported.", Some(15)));
        }
        if !own.extensions.is_empty() {
            return Some(("Unsupported extension.", Some(16)));
        }
        None
    }
    /// The number of the next answer, which goes to the file of numbers. None if that is damaged.
    fn count(&self) -> Result<Option<Vec<u8>>> {
        let path = &self.serial;
        let _turn = files::Turn::take("ts", &[path.into()])?;
        let next = match std::fs::read(path) {
            Ok(raw) => {
                let raw = String::from_utf8_lossy(&raw);
                let digits = raw.lines().next().unwrap_or_default().trim();
                let odd = if digits.len() % 2 == 1 { "0" } else { "" };
                let own = generate::hex(&format!("{odd}{digits}"));
                match own.filter(|own| (1..=64).contains(&own.len())) {
                    Some(own) => after(&[&[0], &own[..]].concat()),
                    None => {
                        bu_sys::eprintln!("unable to load number from {path}");
                        return Ok(None);
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                bu_sys::eprintln!(
                    "Warning: could not open file {path} for reading, using serial number: 1"
                );
                vec![1]
            }
            Err(e) => {
                let reason = bu_diag::file_error(&e);
                return Err(why(format!(
                    "could not read serial number from {path}: {reason}"
                )));
            }
        };
        let zeros = next.iter().take_while(|byte| **byte == 0).count();
        let next = next[zeros..].to_vec();
        // Two answers with one number would be worse than none.
        let stuck = |own: Fault| {
            let text = format!("{}\ncould not save serial number to {path}", own.text);
            Fault { text, ..own }
        };
        let mut out = files::Out::whole(path.as_ref()).map_err(stuck)?;
        out.line(text::capitals(&next, ""));
        out.close().map_err(stuck)?;
        Ok(Some(next))
    }
    /// The time now with the digits that count, without zeros at the end (RFC 3161 section 2.4.2).
    fn time(&self) -> Vec<u8> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.unwrap_or_default();
        let whole = long_time(now.as_secs() as i64);
        let part = format!("{:06}", now.subsec_micros());
        match part[..self.digits].trim_end_matches('0') {
            "" => whole,
            part => {
                let digits = &whole[2..whole.len() - 1];
                value(24, &[digits, b".", part.as_bytes(), b"Z"].concat())
            }
        }
    }
    /// An answer with a token. None if the key signs nothing for this certificate.
    fn grant(&self, request: &Request, serial: &[u8]) -> Option<Vec<u8>> {
        let hand = &self.hand;
        let view = View::read(&hand.certificate)?;
        if view.info != hand.key.public() {
            bu_sys::eprintln!("ts: The private key does not belong to the certificate");
            return None;
        }
        let time = self.time();
        let mut accuracy: Accuracy = [None; 3];
        for (to, from) in accuracy.iter_mut().zip(&self.accuracy) {
            *to = from.as_deref();
        }
        let authority = value(0xa4, view.subject);
        let stamp = Stamp {
            version: 1,
            policy: request.policy.unwrap_or(&self.policy),
            imprint: request.imprint,
            serial,
            time: &time,
            accuracy: accuracy.iter().any(Option::is_some).then_some(accuracy),
            ordering: self.ordering,
            nonce: request.nonce,
            authority: self.named.then_some(&authority),
            extensions: Vec::new(),
        };
        let content = stamp.der();
        let links = self.chain.iter().filter(|_| self.naming.1);
        let links: Vec<_> = links.filter_map(|raw| View::read(raw)).collect();
        let manner = Manner {
            older: true,
            without_capabilities: true,
            ..Manner::default()
        };
        let made = signed::named(&view, &links, self.naming.0).and_then(|names| {
            let hash = hand.digest.of(&[&content]);
            hand.sign_with(STAMP, &hash, &manner, vec![names])
        });
        let signer = match made {
            Ok(own) => own,
            Err(own) => {
                bu_sys::eprintln!("ts: {}", own.text);
                return None;
            }
        };
        let certificates = match request.certificate {
            true => [&[hand.certificate.clone()], &self.chain[..]].concat(),
            false => Vec::new(),
        };
        let mut set = certificates;
        set.sort();
        set.dedup();
        let certificates = match set.is_empty() {
            true => Vec::new(),
            false => value(0xa0, &set.concat()),
        };
        let digest = signed::identifier(hand.digest, true).ok()?;
        let whole = sequence(&[
            &der::integer(&[3]),
            &value(49, &digest),
            &sequence(&[&value(6, STAMP), &value(0xa0, &value(4, &content))]),
            &certificates,
            &value(49, &signer),
        ]);
        let token = sequence(&[&value(6, SIGNED), &value(0xa0, &whole)]);
        Some(sequence(&[&sequence(&[&der::integer(&[0])]), &token]))
    }
}
