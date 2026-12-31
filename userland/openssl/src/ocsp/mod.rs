//! `openssl ocsp` (openssl-ocsp(1ssl)): ask whether certificates are revoked, look at such requests
//! and responses, and answer them as a small responder (RFC 6960).
#[cfg(test)]
mod damaged;
mod data;
mod office;
mod web;

use super::{
    args::{Any, Args, Asked, Count, Flag, Number, Rest, Row, Title, SOURCES},
    digests, ext, fail, fault,
    files::{self, Out},
    keys, make, text,
    trust::{self, Trust},
    Fault, Result,
};
use bu_cipher::{
    der::{value, Der},
    private::Private,
};
use bu_sys::accounts::session::Secret;
use bu_tls::x509::{explain, Purpose, View};
use data::{Basic, Id, Request, Response, State};
use make::How;
use office::Office;
use std::ffi::{OsStr, OsString};

/// The most bytes of a request or a response, which stands in memory.
const LIMIT: u64 = 1 << 24;
/// The purpose of a certificate that signs responses for others (section 4.2.2.2).
pub const SIGNING: &[u8] = b"\x2b\x06\x01\x05\x05\x07\x03\x09";

const ASKING: &[Row] = &[
    ("", Title, "What to ask"),
    (
        "issuer",
        Any("FILE"),
        "the certificate of the issuer of those that follow",
    ),
    (
        "cert",
        Any("FILE"),
        "ask about the certificate in this file",
    ),
    (
        "serial",
        Any("NUMBER"),
        "ask about the one with this number",
    ),
    ("reqin", Any("FILE"), "take the request in this file"),
    (
        "nonce",
        Flag,
        "add a number that the response has to repeat",
    ),
    ("no_nonce", Flag, "add none"),
    (
        "signer",
        Any("FILE"),
        "sign the request with this certificate",
    ),
    (
        "signkey",
        Any("FILE"),
        "its private key, which can be in the file of -signer",
    ),
    ("no_certs", Flag, "leave out the certificate of the signer"),
    (
        "sign_other",
        Any("FILE"),
        "add the certificates of this file too",
    ),
    ("", Title, "Whom to ask"),
    (
        "url",
        Any("URL"),
        "the responder: http://HOST:PORT/PATH, or with https",
    ),
    ("host", Any("HOST:PORT"), "its host and its port"),
    ("path", Any("PATH"), "its path"),
    ("proxy", Any("URL"), "ask by way of this proxy"),
    (
        "no_proxy",
        Any("LIST"),
        "the hosts that are asked without a proxy",
    ),
    (
        "header",
        Any("NAME=VALUE"),
        "add this field to the request of HTTP",
    ),
    ("timeout", Number, "wait for no more than these seconds"),
    ("respin", Any("FILE"), "take the response in this file"),
    ("", Title, "What to show and to write"),
    ("req_text", Flag, "show the request"),
    ("resp_text", Flag, "show the response"),
    ("text", Flag, "show both"),
    ("reqout", Any("FILE"), "write the request to this file"),
    ("respout", Any("FILE"), "write the response to this file"),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    ("", Title, "What to believe"),
    ("noverify", Flag, "look at no signature and at no nonce"),
    (
        "verify_other",
        Any("FILE"),
        "look for the signer in this file too",
    ),
    ("trust_other", Flag, "trust the certificates of that file"),
    ("VAfile", Any("FILE"), "trust the signers in this file"),
    (
        "no_intern",
        Flag,
        "do not look for the signer in the response",
    ),
    ("no_signature_verify", Flag, "do not check the signature"),
    (
        "no_cert_verify",
        Flag,
        "do not check the certificate of the signer",
    ),
    (
        "no_chain",
        Flag,
        "do not take what leads to an authority from the response",
    ),
    (
        "no_cert_checks",
        Flag,
        "do not ask whether the signer may speak for the issuer",
    ),
    (
        "no_explicit",
        Flag,
        "do not let a trusted root for OCSP speak for others",
    ),
    (
        "validity_period",
        Number,
        "how many seconds the clocks may be apart",
    ),
    ("status_age", Number, "how old a status may be, in seconds"),
];
const ANSWERING: &[Row] = &[
    ("", Title, "To answer"),
    (
        "index",
        Any("FILE"),
        "answer from this database of openssl ca",
    ),
    ("CA", Any("FILE"), "the authority whose database it is"),
    ("rsigner", Any("FILE"), "the certificate of the responder"),
    (
        "rkey",
        Any("FILE"),
        "its private key, which can be in the file of -rsigner",
    ),
    (
        "passin",
        Any("SOURCE"),
        "where the password of that key comes from",
    ),
    ("rmd", Any("DIGEST"), "sign with this digest"),
    (
        "rsigopt",
        Any("NAME:VALUE"),
        "how to sign, such as rsa_padding_mode:pss",
    ),
    (
        "rcid",
        Any("DIGEST"),
        "name certificates with this digest, and not as the request does",
    ),
    (
        "rother",
        Any("FILE"),
        "add the certificates of this file to responses",
    ),
    ("resp_no_certs", Flag, "add no certificate"),
    (
        "resp_key_id",
        Flag,
        "name the responder by the digest of its key",
    ),
    ("nmin", Count, "the minutes until there is more to know"),
    ("ndays", Count, "the days until then"),
    ("badsig", Flag, "damage the signature, for a test"),
    ("port", Number, "wait for requests at this port"),
    ("nrequest", Count, "end after so many requests"),
    ("multi", Count, "how many clients can be served at once"),
    ("ignore_err", Flag, "go on after a damaged request"),
];

pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[
        ASKING,
        ANSWERING,
        &TRUST,
        trust::STORES,
        trust::LOOKS,
        SOURCES,
    ];
    let own = match Args::read("ocsp", tables, Rest::Digests, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Ask whether certificates are revoked, and answer such questions.\n\
                         A digest such as -sha256 names the certificates behind it.";
            return super::help("ocsp [OPTION]...", about, tables);
        }
    };
    Session { own: &own }.run()
}
const TRUST: [Row; 1] = [("", Title, "Whom to trust, and other checks")];

/// Add a line to what went wrong.
fn above<T>(own: Result<T>, line: &str) -> Result<T> {
    own.map_err(|own| Fault {
        text: format!("{}\n{line}", own.text),
        ..own
    })
}
fn issuers(path: &OsStr, what: &str) -> Result<Vec<Vec<u8>>> {
    keys::certificates(Some(path), None, None, what)
}
/// A certificate and its private key, which can be in the same file.
fn pair(
    [certificate, key]: [&OsStr; 2],
    password: Option<&Secret>,
    who: &str,
    failure: &str,
) -> Result<(Vec<u8>, Private)> {
    let what = format!("{who} certificate");
    let own = keys::certificate(Some(certificate), None, password, &what);
    let own = above(own, &format!("Error loading {what}"))?;
    let key = keys::private(Some(key), None, password, &format!("{who} private key"))?;
    if !super::cms::is_pair(&key, &own) {
        return fail(format!(
            "{failure}\nocsp: The private key does not belong to the certificate"
        ));
    }
    Ok((own, key))
}
/// The identifier of a certificate, and what the request calls it.
type Question = (String, Vec<u8>);

struct Session<'a> {
    own: &'a Args,
}
impl Session<'_> {
    fn shows(&self, which: &str) -> bool {
        self.own.has(which) || self.own.has("text")
    }
    fn run(&self) -> Result<()> {
        let own = self.own;
        let place = web::Place::read(own)?;
        let questions = self.questions()?;
        let port = own.number("port");
        let request = self.request(&questions)?;
        let port = match (port, &place, own.has("index")) {
            (Some(own), ..) => Some(own),
            (_, Some(place), true) => Some(i64::from(place.port)),
            _ => None,
        };
        let serves = own.has("index") && port.is_some() && request.is_none();
        if request.is_none() && !own.has("respin") && !serves {
            return Err(own.usage());
        }
        let mut out = Out::open("", own.value("out"))?;
        if let Some(raw) = &request {
            self.asked(raw, &mut out)?;
        }
        if own.has("index") {
            let office = Office::open(own)?;
            if let (Some(port), None) = (port, &request) {
                let port = u16::try_from(port)
                    .map_err(|_| fault(format!("ocsp: error setting accept on port {port}")))?;
                return web::serve(own, office, port, out);
            }
            let raw = office.answer(request.as_deref().unwrap_or_default())?;
            self.answered(&raw, &mut out)?;
            return out.close();
        }
        let response = match (&place, &request, own.value("respin")) {
            (Some(place), Some(raw), _) => {
                above(place.ask(own, raw), "Error querying OCSP responder")?
            }
            (.., Some(path)) => files::read_most(Some(path), LIMIT)
                .map_err(|e| unread(path, &e))
                .and_then(|raw| match Response::read(&raw) {
                    Some(_) => Ok(raw),
                    None => fail("Error reading OCSP response"),
                })?,
            // There is a request, and nobody to ask.
            _ => return out.close(),
        };
        let good = self.answered(&response, &mut out)?;
        let ended = match good {
            false => fail(""),
            true => self.judge(request.as_deref(), &questions, &response, &mut out),
        };
        out.close()?;
        ended
    }

    /// Those that -cert and -serial name.
    fn questions(&self) -> Result<Vec<Question>> {
        let mut issuer: Option<Vec<u8>> = None;
        let mut digest = digests::SHA1;
        let (mut all, mut trails) = (Vec::new(), false);
        for (option, value) in &self.own.given {
            let shown = value.to_string_lossy();
            match *option {
                "issuer" => {
                    let what = "issuer certificate";
                    issuer = Some(keys::certificate(Some(value), None, None, what)?);
                    continue;
                }
                "*" => {
                    digest = digests::chosen(&[shown.into_owned()])?.unwrap_or(digests::SHA1);
                    trails = true;
                    continue;
                }
                "cert" | "serial" => {}
                _ => continue,
            }
            let Some(issuer) = issuer.as_deref().and_then(View::read) else {
                return fail("No issuer certificate specified");
            };
            let certificate;
            let serial = match *option {
                "cert" => {
                    certificate = keys::certificate(Some(value), None, None, "certificate")?;
                    View::read(&certificate).map(|own| own.serial.to_vec())
                }
                _ => make::given_serial(&shown),
            };
            let Some(serial) = serial else {
                return fail(format!("Error converting serial number {shown}"));
            };
            let Some(id) = Id::make(digest, &issuer, &serial) else {
                return fail(format!(
                    "ocsp: The digest {} has no identifier",
                    digest.name
                ));
            };
            all.push((shown.into_owned(), id));
            trails = false;
        }
        if trails {
            return Err(self.own.wrong("Digest must be before -cert or -serial"));
        }
        Ok(all)
    }
    /// The request, made from those or read from a file, with what else is asked for.
    fn request(&self, questions: &[Question]) -> Result<Option<Vec<u8>>> {
        let own = self.own;
        let raw = match own.value("reqin").filter(|_| questions.is_empty()) {
            Some(path) => {
                let raw = files::read_most(Some(path), LIMIT).map_err(|e| unread(path, &e))?;
                match Request::read(&raw) {
                    Some(_) => raw,
                    None => return fail("Error reading OCSP request"),
                }
            }
            None if questions.is_empty() => return Ok(None),
            None => {
                let ids: Vec<_> = questions.iter().map(|own| own.1.clone()).collect();
                Request::make(&Request::questions(&ids), &[])
            }
        };
        let nonce = match own.last(&["nonce", "no_nonce"]) {
            Some(own) => own == "nonce",
            None => !questions.is_empty(),
        };
        if !nonce && !own.has("signer") {
            return Ok(Some(raw));
        }
        let Some(old) = Request::read(&raw) else {
            return Ok(None);
        };
        let mut extensions: Vec<_> = old.extensions.iter().map(ext::Own::of).collect();
        if nonce {
            let random = bu_cipher::random::<16>().map_err(|_| make::no_random())?;
            extensions.retain(|own| own.oid != data::NONCE);
            extensions.push(ext::Own::new(data::NONCE, false, value(4, &random)));
        }
        let Some(signer) = own.value("signer") else {
            return Ok(Some(Request::make(old.list, &extensions)));
        };
        let failure = "Error signing OCSP request";
        let key = own.value("signkey").unwrap_or(signer);
        let mut others = match own.value("sign_other") {
            Some(path) => issuers(path, "signer certificates")?,
            None => Vec::new(),
        };
        let (certificate, key) = pair([signer, key], None, "signer", failure)?;
        let Some(view) = View::read(&certificate) else {
            return fail(failure);
        };
        let how = How {
            digest: None,
            pss: false,
        };
        others.insert(0, certificate.clone());
        if own.has("no_certs") {
            others.clear();
        }
        let made = Request::signed(old.list, &extensions, (&view, &key, how), &others);
        above(made, failure).map(Some)
    }
    /// Show and write a request.
    fn asked(&self, raw: &[u8], out: &mut Out) -> Result<()> {
        if self.shows("req_text") {
            if let Some(own) = Request::read(raw) {
                out.add(own.show());
            }
        }
        written(self.own.value("reqout"), raw)
    }
    /// The same for a response. False for one that answers nothing.
    fn answered(&self, raw: &[u8], out: &mut Out) -> Result<bool> {
        written(self.own.value("respout"), raw)?;
        let Some(own) = Response::read(raw) else {
            return fail("Error reading OCSP response");
        };
        if own.status != 0 {
            out.line(format!("Responder Error: {} ({})", own.word(), own.status));
            return Ok(false);
        }
        if self.shows("resp_text") {
            out.add(own.show());
        }
        if own.basic.is_none() {
            bu_sys::eprintln!("Error parsing response");
        }
        Ok(own.basic.is_some())
    }
    /// Check a response, and tell what it says about each certificate.
    fn judge(
        &self,
        request: Option<&[u8]>,
        questions: &[Question],
        response: &[u8],
        out: &mut Out,
    ) -> Result<()> {
        let Some(basic) = Response::read(response).and_then(|own| own.basic) else {
            return fail("");
        };
        let mut good = true;
        if !self.own.has("noverify") {
            let asked = request.and_then(Request::read).and_then(|own| own.nonce());
            match (asked, basic.nonce()) {
                (Some(_), None) => bu_sys::eprintln!("WARNING: no nonce in response"),
                (Some(own), Some(other)) if own != other => return fail("Nonce Verify error"),
                _ => {}
            }
            match self.checked(&basic)? {
                Ok(()) => bu_sys::eprintln!("Response verify OK"),
                Err(why) => {
                    bu_sys::eprintln!("Response Verify Failure\nocsp: {why}");
                    good = false;
                }
            }
        }
        for (name, id) in questions {
            let id = Id::of(id);
            let mut answers = basic.answers.iter();
            let Some(answer) = answers.find(|own| Some(own.id) == id) else {
                out.line(format!("{name}: ERROR: No Status found."));
                good = false;
                continue;
            };
            out.add(format!("{name}: "));
            if let Some(why) = self.old(answer) {
                bu_sys::eprintln!("ocsp: {name}: {why}");
                out.line("WARNING: Status times invalid.");
            }
            out.line(answer.state.word());
            let mut time = |title: &str, own: &[u8]| {
                out.line(format!("\t{title}: {}", text::time(own, false)));
            };
            time("This Update", answer.from);
            if let Some(own) = answer.until {
                time("Next Update", own);
            }
            if let State::Revoked(own, code) = answer.state {
                if let Some(code) = code {
                    out.line(format!("\tReason: {}", data::reason(code)));
                }
                out.line(format!("\tRevocation Time: {}", text::time(own, false)));
            }
        }
        if good {
            Ok(())
        } else {
            fail("")
        }
    }
    /// What is wrong with the times of an answer (section 4.2.2.1).
    fn old(&self, answer: &data::Single) -> Option<&'static str> {
        let read = |own: &[u8]| Der(own).time();
        let apart = self.own.number("validity_period").unwrap_or(300);
        let now = make::now();
        let Some(from) = read(answer.from) else {
            return Some("The time of the status is damaged");
        };
        if from > now.saturating_add(apart) {
            return Some("The status is not valid yet");
        }
        let age = self.own.number("status_age").filter(|own| *own >= 0);
        if age.is_some_and(|age| from < now.saturating_sub(age)) {
            return Some("The status is older than it may be");
        }
        match answer.until.map(read) {
            None => None,
            Some(None) => Some("The time of the next status is damaged"),
            Some(Some(until)) if until < now.saturating_sub(apart) => {
                Some("There is a newer status by now")
            }
            Some(Some(until)) if until < from => Some("The next status is older than this one"),
            _ => None,
        }
    }
    /// Whether someone signed it who may do that (section 4.2.2.2).
    fn checked(&self, basic: &Basic) -> Result<std::result::Result<(), String>> {
        let own = self.own;
        let what = "validator certificates";
        let files = ["VAfile", "verify_other"].map(|option| own.value(option));
        let [trusted, others] = files.map(|path| path.map(|path| issuers(path, what)));
        let mut trusted = trusted.transpose()?.unwrap_or_default();
        let mut others = others.transpose()?.unwrap_or_default();
        let mut trust = Trust::read(own, &[], &[], &[])?;
        if own.has("trust_other") {
            trusted.append(&mut others);
        }
        let intern = basic.certificates.iter().filter(|_| !own.has("no_intern"));
        let intern = intern.map(|own| (*own, false));
        let all = trusted.iter().map(|own| (&own[..], true));
        let all = all.chain(others.iter().map(|own| (&own[..], false)));
        let named: Vec<_> = all
            .chain(intern)
            .filter_map(|(raw, trusted)| Some((View::read(raw)?, trusted)))
            .filter(|(view, _)| basic.who.is(view))
            .collect();
        let bad = |text: &str| Ok(Err(text.to_string()));
        if named.is_empty() {
            return bad("The certificate of the signer is missing");
        }
        let signs = |view: &View| {
            own.has("no_signature_verify") || basic.signed.made_by(view.info) == Some(true)
        };
        let Some((view, trusted)) = named.iter().find(|own| signs(&own.0)) else {
            return bad("The signature is not that of the signer");
        };
        if *trusted || own.has("no_cert_verify") {
            return Ok(Ok(()));
        }
        trust.others.extend(others.iter().cloned());
        if !own.has("no_chain") {
            let more = basic.certificates.iter().map(|own| own.to_vec());
            trust.others.extend(more);
        }
        trust.purpose = trust.purpose.or(Some(Purpose::SignStatus));
        let Some(answer) = trust.examine(view.raw) else {
            return bad("The certificate of the signer is damaged");
        };
        if let Some((code, _)) = answer.events.iter().find(|own| own.0 != 0) {
            return Ok(Err(format!(
                "The signer is not trusted: {}",
                explain(*code)
            )));
        }
        if own.has("no_cert_checks") {
            return Ok(Ok(()));
        }
        let speaks_for = |issuer: &View| {
            !basic.answers.is_empty() && basic.answers.iter().all(|own| own.id.is_by(issuer))
        };
        if speaks_for(view) {
            return Ok(Ok(()));
        }
        let issuer = answer.chain.get(1).and_then(|own| View::read(&own.0));
        let is_delegate = view.extension(37).is_some_and(|raw| {
            let mut own = Der::sequence(raw).unwrap_or(Der(&[]));
            std::iter::from_fn(|| own.oid()).any(|own| own == SIGNING)
        });
        if is_delegate && issuer.as_ref().is_some_and(speaks_for) {
            return Ok(Ok(()));
        }
        let root = answer.chain.last().map(|own| &own.0);
        let explicit = || trust::roots_for(own, SIGNING);
        if !own.has("no_explicit") && root.is_some_and(|root| explicit().contains(root)) {
            return Ok(Ok(()));
        }
        bad("The signer may not speak for the issuer of the certificates")
    }
}
fn unread(path: &OsStr, e: &std::io::Error) -> Fault {
    let path = path.to_string_lossy();
    fault(format!(
        "Can't open \"{path}\" for reading, {}",
        bu_diag::file_error(e)
    ))
}
/// Write a request or a response to its own file.
fn written(path: Option<&OsStr>, raw: &[u8]) -> Result<()> {
    let Some(path) = path else {
        return Ok(());
    };
    let mut out = Out::open("", Some(path))?;
    out.add(raw);
    out.close()
}
