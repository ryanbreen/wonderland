//! `openssl cmp` (openssl-cmp(1ssl)): ask an authority for certificates over the Certificate
//! Management Protocol (RFC 9810), whose messages go over HTTP (RFC 9811), and a small server that
//! such a client can be tried with.
mod client;
#[cfg(test)]
mod damaged;
mod guard;
mod message;
mod mock;
mod plan;
mod web;

use super::{
    args::{Any, Args, Asked, Count, Flag, Form, Format, Number, Rest, Row, Title},
    config::Config,
    digests, fail, fault, files, keys, make, trust, Fault, Result,
};
use bu_cipher::der::Der;
use bu_sys::accounts::session::Secret;
use bu_tls::x509::View;
use guard::{holder, Mac};
use std::{ffi::OsStr, ffi::OsString, path::Path};

const GENERAL: &[Row] = &[
    ("", Title, "In general"),
    (
        "config",
        Any("FILE"),
        "read settings from this file, or from none with an empty word",
    ),
    (
        "section",
        Any("NAMES"),
        "the sections of the settings that count, the last one most",
    ),
    (
        "verbosity",
        Number,
        "how much to say, from 0 to 8, where 3 is errors and 6 is usual",
    ),
    ("", Title, "What to ask for"),
    (
        "cmd",
        Any("WORD"),
        "ir, cr, p10cr, kur, rr, or genm: a first certificate, one more, one for a request, a new \
         one for an old one, a revocation, or information",
    ),
    (
        "infotype",
        Any("NAME"),
        "the information: caCerts, rootCaCert, certReqTemplate, crlStatusList, or another",
    ),
    ("profile", Any("NAME"), "the profile of the certificate"),
    (
        "geninfo",
        Any("LIST"),
        "more in the head of requests, such as 1.2.3:int:5,1.2.4:str:text",
    ),
    (
        "template",
        Any("FILE"),
        "write the template for requests that comes to this file",
    ),
    (
        "keyspec",
        Any("FILE"),
        "write what that says about keys to this file",
    ),
    ("", Title, "The certificate to ask for"),
    (
        "newkey",
        Any("FILE"),
        "its key, which is private or, without a proof, public",
    ),
    (
        "newkeypass",
        Any("SOURCE"),
        "where the password of that key comes from",
    ),
    ("centralkeygen", Flag, "let the server make the key"),
    (
        "newkeyout",
        Any("FILE"),
        "write the key that the server made to this file",
    ),
    (
        "subject",
        Any("NAME"),
        "its subject, such as \"/O=Example/CN=www.example.com\"",
    ),
    ("days", Number, "how many days it should be valid from now"),
    (
        "reqexts",
        Any("SECTION"),
        "ask for the extensions of this section of the settings",
    ),
    (
        "sans",
        Any("LIST"),
        "ask for these other names: hosts, addresses, mail, and URIs",
    ),
    (
        "san_nodefault",
        Flag,
        "do not take other names from the old certificate",
    ),
    (
        "policies",
        Any("SECTION"),
        "ask for the policies of this section of the settings",
    ),
    ("policy_oids", Any("LIST"), "ask for these policies"),
    ("policy_oids_critical", Flag, "make them critical"),
    (
        "popo",
        Number,
        "how to prove to have the key: -1 not at all, as the server makes it, 0 by the word of a \
         registration authority, 1 by a signature, 2 by reading what comes back",
    ),
    ("csr", Any("FILE"), "take what a request (PKCS #10) says"),
    (
        "out_trusted",
        Any("FILES"),
        "check the new certificate against these authorities",
    ),
    (
        "implicit_confirm",
        Flag,
        "ask the server to go without a confirmation",
    ),
    ("disable_confirm", Flag, "send none in any case"),
    (
        "certout",
        Any("FILE"),
        "write the new certificate to this file",
    ),
    (
        "chainout",
        Any("FILE"),
        "write what leads to its root to this file",
    ),
    ("", Title, "The certificate to renew or to revoke"),
    ("oldcert", Any("FILE"), "that certificate"),
    ("issuer", Any("NAME"), "its issuer"),
    ("serial", Any("NUMBER"), "its number"),
    ("revreason", Number, "why it is revoked, from 0 to 10"),
];
const WAY: &[Row] = &[
    ("", Title, "The server"),
    (
        "server",
        Any("URL"),
        "where it is, such as http://ca.example.com:8080/pkix",
    ),
    ("proxy", Any("URL"), "a proxy on the way"),
    ("no_proxy", Any("LIST"), "hosts that need none"),
    ("recipient", Any("NAME"), "the name of the server"),
    ("path", Any("PATH"), "the path on the server"),
    (
        "keep_alive",
        Number,
        "keep the connection open: 0 is no, 1 is if the server does, 2 is always",
    ),
    (
        "msg_timeout",
        Number,
        "how many seconds one answer can take",
    ),
    ("total_timeout", Number, "how many seconds all can take"),
    ("", Title, "Whom to believe"),
    (
        "trusted",
        Any("FILES"),
        "authorities for the signatures of the server",
    ),
    (
        "untrusted",
        Any("FILES"),
        "certificates that may stand between",
    ),
    (
        "srvcert",
        Any("FILE"),
        "the certificate of the server, which counts in any case",
    ),
    (
        "expect_sender",
        Any("NAME"),
        "the name that the server has to have",
    ),
    (
        "ignore_keyusage",
        Flag,
        "do not ask whether a certificate is for signatures",
    ),
    (
        "unprotected_errors",
        Flag,
        "believe refusals that nothing protects",
    ),
    (
        "no_cache_extracerts",
        Flag,
        "do not keep the certificates of a message for the next one",
    ),
    (
        "srvcertout",
        Any("FILE"),
        "write the certificate of the server to this file",
    ),
    (
        "extracertsout",
        Any("FILE"),
        "write the certificates that came along to this file",
    ),
    (
        "cacertsout",
        Any("FILE"),
        "write the certificates of authorities that came to this file",
    ),
    (
        "oldwithold",
        Any("FILE"),
        "the root to renew with -infotype rootCaCert",
    ),
    ("newwithnew", Any("FILE"), "write the new root to this file"),
    (
        "newwithold",
        Any("FILE"),
        "write the new root, signed by the old one, to this file",
    ),
    (
        "oldwithnew",
        Any("FILE"),
        "write the old root, signed by the new one, to this file",
    ),
    (
        "crlcert",
        Any("FILE"),
        "a certificate whose list of revoked ones is wanted",
    ),
    ("oldcrl", Any("FILE"), "the list that is there already"),
    ("crlout", Any("FILE"), "write the list to this file"),
];
const SELF: &[Row] = &[
    ("", Title, "Who asks"),
    ("ref", Any("TEXT"), "the name of the password"),
    (
        "secret",
        Any("SOURCE"),
        "where the password that both sides have comes from",
    ),
    (
        "cert",
        Any("FILE"),
        "the certificate to sign with, with others that lead to its root",
    ),
    (
        "own_trusted",
        Any("FILES"),
        "check that certificate against these authorities",
    ),
    ("key", Any("FILE"), "its private key"),
    (
        "keypass",
        Any("SOURCE"),
        "where the password of that key comes from",
    ),
    (
        "digest",
        Any("DIGEST"),
        "sign with this digest, and not with sha256",
    ),
    (
        "mac",
        Any("NAME"),
        "the code with a password: hmac-sha1, or such as hmacWithSHA256",
    ),
    (
        "extracerts",
        Any("FILES"),
        "send these certificates along with each message",
    ),
    ("unprotected_requests", Flag, "protect no request"),
    ("", Title, "Files"),
    ("certform", Form, "write certificates in PEM or DER"),
    ("crlform", Form, "write lists of revoked ones in PEM or DER"),
    ("keyform", Form, "the format of private keys"),
    (
        "otherpass",
        Any("SOURCE"),
        "where the password of files with certificates comes from",
    ),
    ("", Title, "Over TLS"),
    ("tls_used", Flag, "speak TLS with the server"),
    (
        "tls_cert",
        Any("FILE"),
        "the certificate to show, with others that lead to its root",
    ),
    ("tls_key", Any("FILE"), "its private key"),
    (
        "tls_keypass",
        Any("SOURCE"),
        "where the password of that key comes from",
    ),
    (
        "tls_extra",
        Any("FILES"),
        "show the certificates of these files too",
    ),
    (
        "tls_trusted",
        Any("FILES"),
        "authorities for the certificate of the server",
    ),
    (
        "tls_host",
        Any("NAME"),
        "the name in that certificate, if not that of -server",
    ),
    ("", Title, "To look into it"),
    ("batch", Flag, "do not ask for passwords"),
    ("repeat", Count, "do all of it this many times"),
    ("reqin", Any("FILES"), "send the requests in these files"),
    (
        "reqin_new_tid",
        Flag,
        "give those a new identifier of the transaction",
    ),
    ("reqout", Any("FILES"), "write the requests to these files"),
    (
        "reqout_only",
        Any("FILE"),
        "write the first request to this file, and send nothing",
    ),
    (
        "rspin",
        Any("FILES"),
        "take the answers from these files, and not from a server",
    ),
    ("rspout", Any("FILES"), "write the answers to these files"),
    (
        "use_mock_srv",
        Flag,
        "ask the server in this program, without a network",
    ),
];
const SERVER: &[Row] = &[
    ("", Title, "A server to try a client with"),
    ("port", Any("PORT"), "answer at this port"),
    ("max_msgs", Number, "end after this many requests"),
    ("srv_ref", Any("TEXT"), "the name of its password"),
    (
        "srv_secret",
        Any("SOURCE"),
        "where the password that both sides have comes from",
    ),
    ("srv_cert", Any("FILE"), "its certificate"),
    ("srv_key", Any("FILE"), "its private key"),
    (
        "srv_keypass",
        Any("SOURCE"),
        "where the password of that key comes from",
    ),
    ("srv_trusted", Any("FILES"), "authorities for its clients"),
    (
        "srv_untrusted",
        Any("FILES"),
        "certificates that may stand between",
    ),
    (
        "ref_cert",
        Any("FILE"),
        "the certificate that it gives, ahead of -rsp_cert",
    ),
    ("rsp_cert", Any("FILE"), "the certificate that it gives"),
    ("rsp_key", Any("FILE"), "the private key that it gives"),
    (
        "rsp_keypass",
        Any("SOURCE"),
        "where the password of that key comes from",
    ),
    (
        "rsp_crl",
        Any("FILE"),
        "the list of revoked certificates that it gives",
    ),
    (
        "rsp_extracerts",
        Any("FILES"),
        "certificates to send along with it",
    ),
    (
        "rsp_capubs",
        Any("FILES"),
        "certificates of authorities that it gives",
    ),
    ("rsp_newwithnew", Any("FILE"), "the new root that it gives"),
    (
        "rsp_newwithold",
        Any("FILE"),
        "the same, signed by the old one",
    ),
    (
        "rsp_oldwithnew",
        Any("FILE"),
        "the old one, signed by the new one",
    ),
    (
        "poll_count",
        Number,
        "how many times a client has to ask again",
    ),
    (
        "check_after",
        Number,
        "how many seconds it should wait before that",
    ),
    (
        "grant_implicitconf",
        Flag,
        "go without a confirmation if the client asks for that",
    ),
    ("pkistatus", Number, "the status that it gives, from 0 to 6"),
    (
        "failure",
        Number,
        "why it refuses: the number of one reason, from 0 to 26",
    ),
    ("failurebits", Number, "the same as a sum of bits"),
    ("statusstring", Any("TEXT"), "the same in words"),
    ("send_error", Flag, "answer all with an error"),
    ("send_unprotected", Flag, "protect no answer"),
    ("send_unprot_err", Flag, "protect no refusal"),
    (
        "accept_unprotected",
        Flag,
        "take requests that nothing protects",
    ),
    (
        "accept_unprot_err",
        Flag,
        "take errors that nothing protects",
    ),
    (
        "accept_raverified",
        Flag,
        "take the word of a registration authority for a proof",
    ),
    ("", Title, "Checks of certificates"),
];
const TABLES: &[&[Row]] = &[
    GENERAL,
    WAY,
    SELF,
    SERVER,
    trust::LOOKS,
    super::args::SOURCES,
];

pub const ERROR: i64 = 3;
pub const WARNING: i64 = 4;
pub const INFO: i64 = 6;
pub const DEBUG: i64 = 7;
/// Who speaks, and how much: the client on standard output, and the server on standard error.
#[derive(Clone, Copy)]
pub struct Talk {
    pub level: i64,
    pub serves: bool,
}
impl Talk {
    fn say(self, level: i64, line: &str) {
        match level <= self.level {
            true if self.serves => bu_sys::eprintln!("{line}"),
            true => bu_sys::println!("{line}"),
            false => {}
        }
    }
    pub fn error(self, text: &str) {
        self.say(ERROR, &format!("CMP error: {text}"));
    }
    pub fn warn(self, text: &str) {
        self.say(WARNING, &format!("CMP warning: {text}"));
    }
    pub fn info(self, text: &str) {
        self.say(INFO, &format!("CMP info: {text}"));
    }
    pub fn debug(self, text: &str) {
        self.say(DEBUG, &format!("CMP DEBUG: {text}"));
    }
}

/// What ends the command before anything is sent.
fn stop<T>(text: impl std::fmt::Display) -> Result<T> {
    fail(format!("CMP error: {text}"))
}
/// The same where the options do not add up to a client.
fn unset(own: Fault) -> Fault {
    let text = own.text.trim_end().to_string();
    let line = if text.is_empty() { "" } else { "\n" };
    fault(format!("{text}{line}CMP error: cannot set up CMP context"))
}
/// The words of a list with commas or spaces between them.
fn words(text: &str) -> Vec<&str> {
    let own = text.split(|c: char| c == ',' || c.is_whitespace());
    own.filter(|own| !own.is_empty()).collect()
}
/// The files that an option names.
fn paths(own: &Args, option: &str) -> Vec<String> {
    let text = own.text(option).unwrap_or_default();
    words(&text).into_iter().map(String::from).collect()
}
/// The password that an option names. A word that names no source is the password.
fn password(own: &Args, option: &str, what: &str) -> Result<Option<Secret>> {
    let Some(text) = own.text(option) else {
        // An empty one opens nothing, and nobody is asked then.
        return Ok(own.has("batch").then(|| Secret(Vec::new())));
    };
    let named = ["pass:", "env:", "file:", "fd:"];
    if text != "stdin" && !named.iter().any(|own| text.starts_with(own)) {
        bu_sys::eprintln!("cmp: -{option} names no source, so it is the password (see pass:)");
        return Ok(Some(Secret(text.as_bytes().to_vec())));
    }
    match files::passwords(Some(&text), None) {
        Ok([own, _]) => Ok(own),
        Err(own) => {
            let why = own.text.lines().next().unwrap_or_default();
            fail(format!("{why}\nError getting password for {what}"))
        }
    }
}
/// The time that certificates are judged at.
fn time(own: &Args) -> i64 {
    own.number("attime").unwrap_or_else(make::now)
}
/// Say what is wrong with a certificate that was given, as nothing else might.
fn doubt(own: &Args, path: &str, raw: &[u8], authority: bool) {
    let Some(view) = View::read(raw) else {
        return;
    };
    let now = time(own);
    let at = |raw| Der(raw).time();
    let mut all = Vec::new();
    if !own.has("no_check_time") {
        match (at(view.start), at(view.end)) {
            (Some(own), _) if own > now => all.push("not yet valid"),
            (_, Some(own)) if own < now => all.push("has expired"),
            _ => {}
        }
    }
    if authority && !is_authority(&view) {
        all.push("is not a CA cert");
    }
    for why in all {
        let name = holder(raw);
        bu_sys::eprintln!("Warning: certificate from '{path}' with subject '{name}' {why}");
    }
}
/// Whether it is for an authority (RFC 5280 section 4.2.1.9), as an old one with its own name is.
fn is_authority(view: &View) -> bool {
    match view.extension(19) {
        Some(raw) => Der::sequence(raw).and_then(|mut own| own.flag()) == Some(true),
        None => view.version < 2 && view.own_issuer(),
    }
}
/// The certificates in the files of an option.
fn certificates(own: &Args, option: &str, what: &str) -> Result<Vec<Vec<u8>>> {
    let mut all = Vec::new();
    if !own.has(option) {
        return Ok(all);
    }
    let password = password(own, "otherpass", what)?;
    for path in paths(own, option) {
        let more = keys::certificates(Some(path.as_ref()), None, password.as_ref(), what)?;
        for raw in &more {
            doubt(own, &path, raw, true);
        }
        all.extend(more);
    }
    Ok(all)
}
/// The certificates in the one file of an option, the first of which is the one that is meant.
/// `pass` is the option with the password for it.
fn first(own: &Args, option: &str, pass: &str, what: &str) -> Result<Vec<Vec<u8>>> {
    let Some(path) = own.value(option) else {
        return Ok(Vec::new());
    };
    let password = password(own, pass, what)?;
    let all = keys::certificates(Some(path), None, password.as_ref(), what)?;
    if let Some(raw) = all.first() {
        doubt(own, &path.to_string_lossy(), raw, false);
    }
    Ok(all)
}
/// That one alone.
fn one(own: &Args, option: &str, what: &str) -> Result<Option<Vec<u8>>> {
    Ok(first(own, option, "otherpass", what)?.into_iter().next())
}
/// The private key of an option.
fn private(
    own: &Args,
    option: &str,
    pass: &str,
    what: &str,
) -> Result<Option<bu_cipher::private::Private>> {
    let Some(path) = own.value(option) else {
        return Ok(None);
    };
    let password = password(own, pass, what)?;
    let form = own.told_form("keyform");
    keys::private(Some(path), form, password.as_ref(), what).map(Some)
}
/// The digest and the code that messages are protected with.
fn algorithms(own: &Args) -> Result<(digests::Kind, Mac)> {
    let name = own.text("digest").unwrap_or("sha256".into());
    let digest = digests::named(&name).filter(|own| own.is_signed());
    let Some(digest) = digest else {
        return stop(format_args!(
            "digest algorithm name not recognized: '{name}'"
        ));
    };
    let name = own.text("mac").unwrap_or("hmac-sha1".into());
    match Mac::named(&name) {
        Some(mac) => Ok((digest, mac)),
        None => stop(format_args!("MAC algorithm name not recognized: '{name}'")),
    }
}
/// A name that an option has, or None where that is not given.
fn name(own: &Args, option: &str, what: &str) -> Result<Option<Vec<u8>>> {
    let Some(text) = own.text(option) else {
        return Ok(None);
    };
    let kinds = super::names::Strings::Utf8;
    super::names::name("cmp", what, &text, true, kinds).map(Some)
}

/// Take the settings into the options, and give all of them.
fn settings(own: &mut Args, talk: Talk) -> Result<Config> {
    let none = || Config::parse("");
    let path: OsString = match own.value("config") {
        Some(path) if path.is_empty() => return none(),
        Some(path) => path.into(),
        None => {
            let named = std::env::var_os("OPENSSL_CONF").filter(|own| !own.is_empty());
            let path = named.unwrap_or_else(|| "/etc/ssl/openssl.cnf".into());
            // Without settings the options say all.
            if std::fs::metadata(&path).is_err() {
                return none();
            }
            path
        }
    };
    let config = Config::read(Path::new(&path))?;
    config.objects()?;
    let path = path.to_string_lossy().into_owned();
    let given = own.text("section").map(|own| own.into_owned());
    let told = match given.as_deref() {
        None => "cmp",
        Some("") => "default",
        Some(own) => own,
    };
    talk.info(&format!(
        "using section(s) '{told}' of OpenSSL configuration file '{path}'"
    ));
    let mut names = words(told);
    if names.is_empty() {
        names.push("");
    }
    for name in &names {
        if *name == "default" || config.all(name).is_some() {
            continue;
        }
        if given.is_some() {
            return stop(format_args!(
                "no [{name}] section found in config file '{path}'"
            ));
        }
        talk.info(&format!(
            "no [{name}] section found in config file '{path}'; will thus use just [default] and \
             unnamed section if present"
        ));
    }
    own.settle(|option| {
        let find = |section: &&str| {
            let mut all = config.all(section)?.iter().rev();
            all.find(|own| own.0 == option).map(|own| own.1.clone())
        };
        let own = names.iter().rev().find_map(find);
        own.or_else(|| find(&"default"))
    })?;
    Ok(config)
}
/// An empty word takes back what the settings, or an earlier option, say.
fn emptied(own: &mut Args, talk: Talk) {
    let given = std::mem::take(&mut own.given);
    for (option, value) in given {
        let any = TABLES.iter().flat_map(|own| own.iter());
        let mut any = any.filter(|own| own.0 == option && matches!(own.1, Any(_)));
        let sets = matches!(option, "config" | "section");
        if value.is_empty() && !sets && any.next().is_some() {
            talk.warn(&format!(
                "-{option} option argument is empty string, resetting option"
            ));
            own.given.retain(|own| own.0 != option);
        } else {
            own.given.push((option, value));
        }
    }
}

/// Write certificates to the file of an option, or remove that file when there are none to say so.
struct Saver<'a> {
    own: &'a Args,
    talk: Talk,
}
impl Saver<'_> {
    fn path(&self, option: &str) -> Option<&OsStr> {
        self.own.value(option)
    }
    fn certificates(&self, option: &str, all: &[Vec<u8>], what: &str) -> Result<()> {
        let Some(path) = self.path(option) else {
            return Ok(());
        };
        let der = self.own.form("certform") == Format::Der;
        if der && all.len() > 1 {
            self.talk
                .warn("saving more than one certificate in non-PEM format");
        }
        let (count, shown) = (all.len(), path.to_string_lossy());
        self.talk.info(&format!(
            "received {count} {what} certificate(s), saving to file '{shown}'"
        ));
        let mut out = files::Out::open("cmp", Some(path))?;
        for raw in all {
            keys::put(&mut out, der, "CERTIFICATE", raw);
        }
        out.close()
    }
    /// One that may not have come.
    fn or_none(&self, option: &str, own: Option<&Vec<u8>>, what: &str) -> Result<()> {
        match own {
            Some(own) => self.certificates(option, std::slice::from_ref(own), what),
            None => self.removed(option),
        }
    }
    fn removed(&self, option: &str) -> Result<()> {
        let Some(path) = self.path(option) else {
            return Ok(());
        };
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                let (path, why) = (path.to_string_lossy(), bu_diag::file_error(&e));
                fail(format!("cmp: Can't remove \"{path}\", {why}"))
            }
            _ => Ok(()),
        }
    }
    /// Something in DER.
    fn raw(&self, option: &str, raw: &[u8]) -> Result<()> {
        let Some(path) = self.path(option) else {
            return Ok(());
        };
        let mut out = files::Out::open("cmp", Some(path))?;
        out.add(raw);
        out.close()
    }
}

pub fn main(args: &[OsString]) -> Result<()> {
    let mut own = match Args::read("cmp", TABLES, Rest::None, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about =
                "Ask an authority for certificates over the Certificate Management Protocol.";
            return super::help("cmp [OPTION]...", about, TABLES);
        }
    };
    let level = |own: &Args| own.number("verbosity").unwrap_or(INFO);
    let mut talk = Talk {
        level: level(&own),
        serves: false,
    };
    let config = settings(&mut own, talk)?;
    talk.level = level(&own);
    if !(0..=8).contains(&talk.level) {
        let own = talk.level;
        return stop(format_args!(
            "Logging verbosity level {own} out of range (0 .. 8)"
        ));
    }
    emptied(&mut own, talk);
    let has = |option| own.has(option);
    let (served, asked) = (has("port"), has("server"));
    if served {
        if asked || has("use_mock_srv") {
            return stop("The -port option excludes -server and -use_mock_srv");
        }
        if has("tls_used") {
            return stop("-tls_used option not supported with -port option");
        }
        let files = ["reqin", "reqout", "rspin", "rspout", "reqout_only"];
        if let Some(option) = files.into_iter().find(|option| has(option)) {
            return stop(format_args!("The -port option excludes -{option}"));
        }
    } else if asked && has("use_mock_srv") {
        return stop("cannot use both -server and -use_mock_srv options");
    }
    let mock = match served || has("use_mock_srv") {
        true => Some(mock::Mock::read(&own, talk)?),
        false => None,
    };
    match mock {
        Some(mock) if served => web::serve(&own, mock),
        mock => {
            if !asked && mock.is_none() && !has("rspin") && !has("reqout_only") {
                let own = stop::<()>("missing -server or -use_mock_srv or -rspin option");
                return own.map_err(unset);
            }
            client::run(&own, &config, talk, mock)
        }
    }
}
