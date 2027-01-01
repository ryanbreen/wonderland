//! `openssl x509`: certificates shown, checked, and signed.
use super::{
    args::{Any, Args, Asked, Count, Flag, Form, Format, Missing, Number, Rest, Row, SOURCES},
    config::Config,
    digests,
    ext::{self, Context, Issuer, Own},
    fail,
    files::{self, Out, Outs},
    keys::{self, Secret},
    make::{self, Dates, Draft, How},
    names::{self, Look, Strings},
    text::{self, Parts},
    Result,
};
use bu_cipher::{
    der::{sequence, value, Der},
    private::Private,
};
use bu_tls::x509::{Purpose, Request, View, ASKED};
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

const OPTIONS: &[Row] = &[
    (
        "in",
        Any("FILE"),
        "read the certificate from this file, and not from standard input",
    ),
    ("inform", Form, "the format of that: PEM, DER, or P12"),
    (
        "passin",
        Any("SOURCE"),
        "where the password of a key or a package comes from",
    ),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    ("outform", Form, "the format to write: PEM or DER"),
    ("noout", Flag, "write no certificate"),
    ("nocert", Flag, "the same"),
    ("text", Flag, "show the certificate as text"),
    (
        "certopt",
        Any("WORDS"),
        "what the text leaves out, such as no_pubkey or no_sigdump",
    ),
    (
        "nameopt",
        Any("WORDS"),
        "how names are shown, such as RFC2253 or oneline",
    ),
    (
        "dateopt",
        Any("FORM"),
        "how dates are shown: rfc_822 or iso_8601",
    ),
    ("subject", Flag, "show the subject"),
    ("issuer", Flag, "show the issuer"),
    ("serial", Flag, "show the serial number"),
    ("next_serial", Flag, "show the number after that"),
    ("dates", Flag, "show when it begins and when it ends"),
    ("startdate", Flag, "show when it begins"),
    ("enddate", Flag, "show when it ends"),
    (
        "fingerprint",
        Flag,
        "show its digest, which is SHA-1 unless an option names another one",
    ),
    ("pubkey", Flag, "show the public key"),
    ("modulus", Flag, "show the modulus of an RSA key"),
    (
        "ext",
        Any("NAMES"),
        "show these extensions, such as subjectAltName,keyUsage",
    ),
    ("email", Flag, "show the addresses for mail"),
    ("ocsp_uri", Flag, "show where to ask for its status"),
    ("ocspid", Flag, "show the hashes that such a question has"),
    ("purpose", Flag, "show what it can be for"),
    (
        "hash",
        Flag,
        "show the hash of the subject, by which a folder names its files",
    ),
    ("subject_hash", Flag, "the same"),
    ("issuer_hash", Flag, "show that of the issuer"),
    (
        "subject_hash_old",
        Flag,
        "show the hash of the subject that version 0.9.8 had",
    ),
    ("issuer_hash_old", Flag, "show that of the issuer"),
    (
        "alias",
        Flag,
        "show the other name of a trusted certificate, which none has here",
    ),
    ("checkend", Number, "fail if it ends in so many seconds"),
    ("checkhost", Any("HOST"), "fail if it is not for this host"),
    (
        "checkip",
        Any("ADDRESS"),
        "fail if it is not for this address",
    ),
    (
        "checkemail",
        Any("ADDRESS"),
        "fail if it is not for this address for mail",
    ),
    (
        "req",
        Flag,
        "read a request, and make a certificate from it",
    ),
    ("new", Flag, "make a certificate from nothing"),
    ("x509toreq", Flag, "make a request from the certificate"),
    (
        "key",
        Any("FILE"),
        "sign with this private key, so that the certificate signs itself",
    ),
    ("signkey", Any("FILE"), "the same"),
    ("keyform", Form, "the format of that: PEM, DER, or P12"),
    ("CA", Any("FILE"), "sign with this certificate"),
    ("CAform", Form, "the format of that: PEM, DER, or P12"),
    (
        "CAkey",
        Any("FILE"),
        "the private key of that, which can be in the same file",
    ),
    ("CAkeyform", Form, "the format of that: PEM, DER, or P12"),
    (
        "CAserial",
        Any("FILE"),
        "the file with the last serial number",
    ),
    ("CAcreateserial", Flag, "make that file if it is not there"),
    ("set_serial", Any("NUMBER"), "take this serial number"),
    ("days", Count, "how long it counts, 30 days without this"),
    (
        "not_before",
        Any("TIME"),
        "when it begins to count: [CC]YYMMDDHHMMSSZ or today",
    ),
    ("not_after", Any("TIME"), "when it ends, in the same form"),
    (
        "preserve_dates",
        Flag,
        "keep the dates of the certificate that is read",
    ),
    (
        "set_subject",
        Any("NAME"),
        "take this subject, such as /C=US/CN=www.example.com",
    ),
    ("subj", Any("NAME"), "the same"),
    ("set_issuer", Any("NAME"), "take this issuer"),
    ("force_pubkey", Any("FILE"), "put this public key into it"),
    ("extfile", Any("FILE"), "add the extensions in this file"),
    (
        "extensions",
        Any("SECTION"),
        "add those of this section of it",
    ),
    (
        "copy_extensions",
        Any("HOW"),
        "take the extensions of a request over: none, copy, or copyall",
    ),
    (
        "clrext",
        Flag,
        "leave out the extensions of the certificate that is read",
    ),
    (
        "sigopt",
        Any("NAME:VALUE"),
        "how to sign, such as rsa_padding_mode:pss",
    ),
    (
        "vfyopt",
        Any("NAME:VALUE"),
        "how to check a request: distid or hexdistid, the identifier of a signer with SM2",
    ),
    ("badsig", Missing, ""),
    ("trustout", Missing, ""),
    ("setalias", Missing, ""),
    ("clrtrust", Missing, ""),
    ("addtrust", Missing, ""),
    ("clrreject", Missing, ""),
    ("addreject", Missing, ""),
];

pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[OPTIONS, SOURCES];
    let own = match Args::read("x509", tables, Rest::Digest, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Show, check, or sign a certificate. The name of a digest, such as \
                         -sha256, is an\noption too, for a fingerprint or for a signature.";
            return super::help("x509 [OPTION]...", about, tables);
        }
    };
    run(&own)
}

fn run(own: &Args) -> Result<()> {
    let mut parts = Parts::default();
    if !own.all("certopt").iter().all(|text| parts.choose(text)) {
        return Err(own.usage());
    }
    if let Some(text) = own.text("nameopt") {
        parts.look = Look::read(&text).ok_or_else(|| own.usage())?;
    }
    let iso = match own.text("dateopt").as_deref() {
        None | Some("rfc_822") => false,
        Some("iso_8601") => true,
        Some(text) => return fail(format!("Invalid date format: {text}")),
    };
    if own.all("set_serial").len() > 1 {
        bu_sys::eprintln!("Serial number supplied twice");
        return Err(own.usage());
    }
    let digest = digests::chosen(&own.others)?;
    let [password, _] = files::passwords(own.text("passin").as_deref(), None)?;
    // The next serial number is written with the certificate that has this one, or not at all.
    let mut outs = Outs::default();
    let (raw, is_request) = Work { own, password }.result(digest, &mut outs)?;
    let at = outs.open("", own.value("out"))?;
    let out = &mut outs[at];
    let view = match is_request {
        true => {
            if let (true, Some(own)) = (own.has("text"), Request::read(&raw)) {
                out.add(text::request(&own, parts));
            }
            None
        }
        false => View::read(&raw),
    };
    if let Some(view) = &view {
        show(own, view, parts, iso, digest, out)?;
        if let Some(ends) = own.number("checkend") {
            let when = make::now().saturating_add(ends);
            let gone = Der(view.end).time().is_none_or(|own| own < when);
            out.line(match gone {
                true => "Certificate will expire",
                false => "Certificate will not expire",
            });
            outs.close()?;
            return if gone { fail("") } else { Ok(()) };
        }
        if let Some(good) = check(own, view, out) {
            outs.close()?;
            return if good { Ok(()) } else { fail("") };
        }
    }
    if !own.has("noout") && !own.has("nocert") {
        let label = if is_request {
            "CERTIFICATE REQUEST"
        } else {
            "CERTIFICATE"
        };
        keys::put(out, own.form("outform") == Format::Der, label, &raw);
    }
    outs.close()
}

/// What the options ask to see, in their order.
fn show(
    options: &Args,
    view: &View,
    parts: Parts,
    iso: bool,
    digest: Option<digests::Kind>,
    out: &mut Out,
) -> Result<()> {
    let look = parts.look;
    let name = |out: &mut Out, title: &str, raw: &[u8]| {
        out.line(look.titled(title, raw, 0));
    };
    let named = options.text("ext");
    let mut seen: Vec<&str> = Vec::new();
    for (option, _) in &options.given {
        if seen.contains(option) {
            continue;
        }
        seen.push(option);
        match *option {
            "text" => out.add(text::certificate(view, parts, named.as_deref())),
            "subject" => name(out, "subject=", view.subject),
            "issuer" => name(out, "issuer=", view.issuer),
            "serial" => out.line(format!("serial={}", text::serial(view.serial))),
            "next_serial" => out.line(text::capitals(&after(view.serial), "")),
            "dates" | "startdate" | "enddate" => {
                if *option != "enddate" {
                    out.line(format!("notBefore={}", text::time(view.start, iso)));
                }
                if *option != "startdate" {
                    out.line(format!("notAfter={}", text::time(view.end, iso)));
                }
            }
            "fingerprint" => {
                let kind = digest.unwrap_or(digests::SHA1);
                let own = match kind.is_long() {
                    true => return fail("A digest without a size of its own is not built here"),
                    false => text::capitals(&kind.of(&[view.raw]), ":"),
                };
                let name = options.others.last().map_or("SHA1", |own| own);
                out.line(format!("{name} Fingerprint={own}"));
            }
            "pubkey" if keys::Public::read(view.info).is_none() => {
                return fail("Error getting public key");
            }
            "pubkey" => keys::put(out, false, "PUBLIC KEY", view.info),
            "modulus" => out.line(keys::modulus(view.info)),
            "ext" => match text::chosen(view, named.as_deref().unwrap_or_default()) {
                Some(own) => out.add(own),
                None => bu_sys::eprintln!("No extensions in certificate"),
            },
            "email" => {
                for own in view.mails() {
                    out.line(bu_tls::printable(&own));
                }
            }
            "ocsp_uri" => {
                for own in answers(view) {
                    out.line(bu_tls::printable(own));
                }
            }
            "ocspid" => {
                let subject = digests::SHA1.of(&[view.subject]);
                let key = keys::identifier(view.info);
                for (title, own) in [("Subject", subject), ("Public key", key)] {
                    out.line(format!(
                        "        {title} OCSP hash: {}",
                        text::capitals(&own, "")
                    ));
                }
            }
            "purpose" => {
                out.line("Certificate purposes:");
                for (kind, _, title) in Purpose::ALL {
                    for (ca, more) in [(false, ""), (true, " CA")] {
                        let own = if view.is_for(kind, ca) { "Yes" } else { "No" };
                        out.line(format!("{title}{more} : {own}"));
                    }
                }
            }
            "hash" | "subject_hash" => out.line(names::hash(view.subject)),
            "issuer_hash" => out.line(names::hash(view.issuer)),
            "subject_hash_old" => out.line(names::older_hash(view.subject)),
            "issuer_hash_old" => out.line(names::older_hash(view.issuer)),
            "alias" => out.line("<No Alias>"),
            _ => {}
        }
    }
    Ok(())
}
/// Where to ask for the status (RFC 5280 section 4.2.2.1).
fn answers<'a>(view: &View<'a>) -> Vec<&'a [u8]> {
    let own = view
        .extensions
        .iter()
        .find(|own| own.oid == b"\x2b\x06\x01\x05\x05\x07\x01\x01");
    let mut list = own
        .and_then(|own| Der::sequence(own.value))
        .unwrap_or(Der(&[]));
    let mut out = Vec::new();
    while let Some(mut own) = list.seq() {
        if own.oid() == Some(b"\x2b\x06\x01\x05\x05\x07\x30\x01") {
            out.extend(own.read(0x86));
        }
    }
    out
}
/// The checks for a host and for addresses, with a line for each. None without any.
fn check(own: &Args, view: &View, out: &mut Out) -> Option<bool> {
    let mut good = None;
    let mut told = |title: &str, name: &str, fits: bool| {
        let shown = bu_tls::printable(name.as_bytes());
        let what = if fits { "does" } else { "does NOT" };
        out.add(format!("{title} "));
        out.add(shown);
        out.line(format!(" {what} match certificate"));
        good = Some(good.unwrap_or(true) && fits);
    };
    if let Some(host) = own.text("checkhost") {
        told("Hostname", &host, view.is_host(host.as_bytes()));
    }
    if let Some(mail) = own.text("checkemail") {
        told("Email", &mail, view.is_mail(mail.as_bytes()));
    }
    if let Some(address) = own.text("checkip") {
        let fits = address.parse().is_ok_and(|own| view.is_address(own));
        told("IP", &address, fits);
    }
    good
}
/// The number after this one.
pub fn after(raw: &[u8]) -> Vec<u8> {
    let mut own = raw.to_vec();
    for byte in own.iter_mut().rev() {
        *byte = byte.wrapping_add(1);
        if *byte != 0 {
            break;
        }
    }
    // A carry through all of them, or into the bit of the sign, takes one more byte.
    if own.iter().all(|b| *b == 0) || raw.first() < Some(&128) && own[0] > 127 {
        let first = u8::from(own.iter().all(|b| *b == 0));
        own.insert(0, first);
    }
    let zeros = own
        .iter()
        .take_while(|b| **b == 0)
        .count()
        .min(own.len() - 1);
    own.split_off(zeros)
}

struct Work<'a> {
    own: &'a Args,
    password: Option<Secret>,
}
impl Work<'_> {
    fn key(&self, option: &str, form: &str, what: &str) -> Result<Option<Private>> {
        let Some(path) = self.own.value(option) else {
            return Ok(None);
        };
        let form = self.own.told_form(form);
        keys::private(Some(path), form, self.password.as_ref(), what).map(Some)
    }
    /// The certificate or the request that the options lead to, and whether it is a request.
    fn result(&self, digest: Option<digests::Kind>, outs: &mut Outs) -> Result<(Vec<u8>, bool)> {
        let own = self.own;
        let given = own.value("key").or(own.value("signkey"));
        let signs = given.is_some() || own.has("CA");
        if given.is_some() && own.has("CA") {
            return fail("Cannot use both -key/-signkey and -CA option");
        }
        let copies = match own.text("copy_extensions").as_deref() {
            None | Some("none") => false,
            Some("copy" | "copyall") => true,
            Some(own) => return fail(format!("Invalid extension copy option: \"{own}\"")),
        };
        let subject = own.text("set_subject").or(own.text("subj"));
        if own.has("new") {
            for option in ["in", "req"] {
                if own.has(option) {
                    return fail(format!("The -new option cannot be combined with -{option}"));
                }
            }
            if subject.is_none() {
                return fail("The -new option requires a subject to be set using -subj");
            }
            if given.is_none() && !own.has("force_pubkey") {
                return fail("The -new option requires using the -key or -force_pubkey option");
            }
        }
        if own.has("preserve_dates") {
            for option in ["days", "not_before", "not_after"] {
                if own.has(option) {
                    return fail(format!("Cannot use -preserve_dates with -{option} option"));
                }
            }
        }
        if own.has("not_after") && own.has("days") {
            bu_sys::eprintln!("Warning: -not_after option overriding -days option");
        }
        let changes = [
            "days",
            "not_before",
            "not_after",
            "set_serial",
            "set_subject",
            "subj",
            "set_issuer",
            "force_pubkey",
            "extfile",
            "clrext",
        ];
        let makes = own.has("req") || own.has("new") || own.has("x509toreq");
        if !signs && !makes {
            if let Some(option) = changes.iter().find(|option| own.has(option)) {
                return fail(format!(
                    "The option -{option} needs -key or -CA to sign with"
                ));
            }
            return Ok((
                self.certificate(own.value("in"), "inform", "certificate")?,
                false,
            ));
        }
        let name = |text: &str| names::subject("x509", text, true, Strings::Utf8);
        let subject = subject.map(|text| name(&text)).transpose()?;
        let issued = own.text("set_issuer").map(|text| name(&text)).transpose()?;
        let public = own.value("force_pubkey").map(|path| {
            keys::public(
                Some(path),
                None,
                self.password.as_ref(),
                "explicitly set public key",
            )
        });
        let public = public.transpose()?;
        let serial = match own.text("set_serial") {
            Some(text) => Some(make::given_serial(&text).ok_or_else(|| own.usage())?),
            None => None,
        };
        let (config, section) = self.extensions()?;
        let how = How::read(digest, &own.all("sigopt"))?;

        // What there is to begin with.
        let raw;
        let request;
        let old;
        let (mut had, wanted) = (Vec::new(), own.text("ext"));
        let all = |own: &[bu_tls::x509::Extension]| own.iter().map(Own::of).collect::<Vec<_>>();
        if own.has("req") {
            raw = self.request()?;
            request = Request::read(&raw);
            old = None;
            if copies {
                let own = request.as_ref().and_then(|own| own.extensions());
                had = all(&own.unwrap_or_default());
            }
        } else if own.has("new") {
            (request, old) = (None, None);
        } else {
            raw = self.certificate(own.value("in"), "inform", "certificate")?;
            request = None;
            old = View::read(&raw);
            let takes = if own.has("x509toreq") {
                copies
            } else {
                !own.has("clrext")
            };
            if let (true, Some(old)) = (takes, &old) {
                had = all(&old.extensions);
            }
        }
        if let Some(names) = &wanted {
            let names: Vec<_> = names
                .split(',')
                .filter_map(|own| bu_tls::x509::named(own.trim()))
                .collect();
            had.retain(|own| names.contains(&own.oid));
        }
        let key = match given {
            Some(path) => {
                let form = own.told_form("keyform");
                Some(keys::private(
                    Some(path),
                    form,
                    self.password.as_ref(),
                    "private key",
                )?)
            }
            None => None,
        };
        let found = request.as_ref().map(|own| (own.subject, own.info));
        let found = found.or(old.as_ref().map(|own| (own.subject, own.info)));
        let subject = match (subject, found) {
            (Some(own), _) => own,
            (None, Some(own)) => own.0.to_vec(),
            (None, None) => return fail("There is no subject"),
        };
        // The key that signs is the one inside, unless there is another reason for one.
        let info = match (public, &key, found) {
            (Some(own), ..) => own,
            (None, Some(key), _) => key.public(),
            (None, None, Some(own)) => own.1.to_vec(),
            (None, None, None) => return fail("There is no public key"),
        };

        if own.has("x509toreq") {
            let Some(key) = &key else {
                return fail("Must specify request signing key using -key");
            };
            had.retain(|own| own.oid != ext::oid(14) && own.oid != ext::oid(35));
            let context = Context {
                config: &config,
                subject: &subject,
                info: &info,
                issuer: None,
            };
            self.add(&context, section.as_deref(), &mut had)?;
            had.retain(|own| !own.value.is_empty());
            let mut attributes = Vec::new();
            if !had.is_empty() {
                attributes.push(sequence(&[
                    &value(6, ASKED[0]),
                    &value(49, &ext::der(&had)),
                ]));
            }
            return Ok((make::request(&subject, &info, attributes, key, &how)?, true));
        }

        let raw;
        let mut signer = None;
        let key = match (key, own.value("CA")) {
            (Some(key), _) => key,
            (None, None) => return fail(
                "We need a private key to sign with, use -key or -CAkey or -CA with private key",
            ),
            (None, Some(path)) => {
                raw = self.certificate(Some(path), "CAform", "CA certificate")?;
                signer = View::read(&raw);
                let what = "CA private key";
                let key = match self.key("CAkey", "CAkeyform", what)? {
                    Some(own) => own,
                    None => {
                        let form = own.told_form("CAform");
                        keys::private(Some(path), form, self.password.as_ref(), what)?
                    }
                };
                if signer.as_ref().is_none_or(|own| own.info != key.public()) {
                    return fail("CA certificate and CA private key do not match");
                }
                key
            }
        };
        let serial = match (serial, own.value("CA"), &old) {
            (Some(own), ..) => own,
            (None, Some(path), _) => self.next(path, outs)?,
            (None, None, Some(old)) => old.serial.to_vec(),
            (None, None, None) => make::serial()?,
        };
        let dates = match &old {
            Some(old) if own.has("preserve_dates") => sequence(&[old.start, old.end]),
            _ => Dates::read(
                own.text("not_before").as_deref(),
                own.text("not_after").as_deref(),
                own.number("days"),
            )?
            .der(),
        };
        let issuer = match (&issued, &signer) {
            (Some(own), _) => own,
            (None, Some(own)) => own.subject,
            (None, None) => &subject[..],
        };
        let public = key.public();
        let context = Context {
            config: &config,
            subject: &subject,
            info: &info,
            issuer: Some(match &signer {
                Some(own) => Issuer::of(own),
                None => Issuer {
                    name: issuer,
                    serial: &serial,
                    key_id: Some(keys::identifier(&public)),
                    others: None,
                    info: &public,
                    own: public == info,
                },
            }),
        };
        self.add(&context, section.as_deref(), &mut had)?;
        context.identify(&mut had).or_else(fail)?;
        let draft = Draft {
            serial: &serial,
            issuer,
            subject: &subject,
            dates: &dates,
            info: &info,
            extensions: &had,
        };
        Ok((draft.signed(&key, &how)?, false))
    }
    /// The first certificate of a file.
    fn certificate(&self, path: Option<&OsStr>, form: &str, what: &str) -> Result<Vec<u8>> {
        let form = self.own.told_form(form);
        keys::certificate(path, form, self.password.as_ref(), what)
    }
    /// The request to make a certificate from, once its signature is right.
    fn request(&self) -> Result<Vec<u8>> {
        let path = self.own.value("in");
        let shown = path.map_or("<stdin>".into(), OsStr::to_string_lossy);
        let stuck = format!("error: unable to load certificate request input from file '{shown}'");
        let raw = keys::request(path, self.own.told_form("inform")).or_else(|e| {
            let why = bu_diag::file_error(&e);
            fail(format!(
                "Can't open \"{shown}\" for reading, {why}\n{stuck}"
            ))
        })?;
        let Some(raw) = raw else {
            return fail(stuck);
        };
        if let Some(own) = Request::read(&raw) {
            let id = make::named_signer(&self.own.all("vfyopt")).map_err(|own| {
                let line = "Warning: error while verifying CSR self-signature\n\
                            Error while verifying certificate request self-signature";
                super::fault(format!("{}\n{line}", own.text))
            })?;
            match make::is_signed(&own.signed, own.info, id.as_deref()) {
                Some(true) => {}
                Some(false) => {
                    return fail(
                        "Warning: CSR self-signature does not match the contents\n\
                         Certificate request self-signature did not match the contents",
                    )
                }
                None => return fail("Certificate request self-signature verification error"),
            }
            bu_sys::eprintln!("Certificate request self-signature ok");
            let line = names::USUAL.titled("subject=", own.subject, 0);
            bu_sys::eprintln!("{}", String::from_utf8_lossy(&line));
        }
        Ok(raw)
    }
    /// The file with extensions, and the section to take.
    fn extensions(&self) -> Result<(Config, Option<String>)> {
        let own = self.own;
        let Some(path) = own.value("extfile") else {
            return Ok((Config::parse("")?, None));
        };
        let config = Config::read(Path::new(path))?;
        let section = match own.text("extensions") {
            Some(own) => own.into_owned(),
            None => config
                .get("default", "extensions")
                .unwrap_or("default".into()),
        };
        if let Err(why) = Context::trial(&config, !own.has("x509toreq")).section(&section) {
            return fail(format!("{why}\nError checking extension section {section}"));
        }
        Ok((config, Some(section)))
    }
    fn add(&self, context: &Context, section: Option<&str>, all: &mut Vec<Own>) -> Result<()> {
        if let Some(name) = section {
            let more = context.section(name).or_else(|why| {
                fail(format!(
                    "{why}\nError adding extensions from section {name}"
                ))
            })?;
            more.into_iter().for_each(|own| ext::add(all, Some(own)));
        }
        Ok(())
    }
    /// The serial number after the one in the file of an authority, or a random one where there
    /// is no such file.
    fn next(&self, authority: &OsStr, outs: &mut Outs) -> Result<Vec<u8>> {
        let own = self.own;
        let given = own.value("CAserial").map(PathBuf::from);
        let path = given
            .clone()
            .unwrap_or_else(|| Path::new(authority).with_extension("srl"));
        let shown = path.display();
        let number = match std::fs::read_to_string(&path) {
            Ok(text) => {
                let digits = text.lines().next().unwrap_or_default().trim();
                let even = format!("{}{digits}", if digits.len() % 2 == 1 { "0" } else { "" });
                match super::generate::hex(&even).filter(|own| (1..=128).contains(&own.len())) {
                    Some(own) => after(&[&[0], &own[..]].concat()),
                    None => return fail(format!("Unable to load number from {shown}")),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if !own.has("CAcreateserial") {
                    return match given {
                        Some(_) => fail(format!("{shown}: {}", bu_diag::file_error(&e))),
                        None => make::serial(),
                    };
                }
                make::serial()?
            }
            Err(e) => return fail(format!("{shown}: {}", bu_diag::file_error(&e))),
        };
        let at = outs.open("", Some(path.as_os_str()))?;
        outs[at].line(text::capitals(&number, ""));
        let sign: &[u8] = if number[0] > 127 { &[0] } else { &[] };
        Ok([sign, &number].concat())
    }
}

#[test]
fn numbers_that_follow() {
    for (own, next) in [
        (&[5][..], &[6][..]),
        (&[0x7f], &[0x80]),
        (&[0, 255], &[1, 0]),
        (&[0, 255, 255], &[1, 0, 0]),
        (&[9, 255], &[10, 0]),
        (&[0], &[1]),
    ] {
        assert_eq!(after(own), next, "{own:?}");
    }
}
