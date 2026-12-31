//! `openssl pkcs7`, `openssl crl2pkcs7`, and `openssl nseq` (openssl-pkcs7(1ssl) and the pages
//! beside it): certificates and lists that travel together, in a message that nobody signed.
use super::{
    super::{
        args::{Any, Args, Asked, Flag, Form, Format, Rest, Row, SOURCES},
        files::{self, Out},
        keys, names,
        text::{self, Parts},
        Result,
    },
    ber, fail, info, mime, show,
    signed::{self, each, Signed, Signer},
    Dialect, Message, LIMIT,
};
use bu_cipher::{
    der::{sequence, value, Der},
    pem,
};
use bu_tls::x509::{Listing, View};
use std::ffi::{OsStr, OsString};

/// SignedAndEnvelopedData (RFC 2315 section 11).
pub const BOTH: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x07\x04";
/// The certificates of Netscape, one behind the other.
const NETSCAPE: &[u8] = b"\x60\x86\x48\x01\x86\xf8\x42\x02\x05";

pub struct Both<'a> {
    pub recipients: Vec<&'a [u8]>,
    pub digests: Vec<&'a [u8]>,
    pub sealed: Der<'a>,
    pub certificates: Vec<&'a [u8]>,
    pub lists: Vec<&'a [u8]>,
    pub signers: Vec<Signer<'a>>,
}
impl<'a> Both<'a> {
    pub fn read(raw: &'a [u8]) -> Option<Self> {
        let mut own = Der::sequence(raw)?;
        own.number()?;
        let (recipients, digests) = (each(own.read(49)?)?, each(own.read(49)?)?);
        let sealed = own.seq()?;
        let mut set = |tag| match own.peek() {
            Some(next) if next == tag => each(own.read(tag)?),
            _ => Some(Vec::new()),
        };
        let (certificates, lists) = (set(0xa0)?, set(0xa1)?);
        let signers = each(own.read(49)?)?.into_iter().map(Signer::read);
        let signers = signers.collect::<Option<_>>()?;
        own.end()?;
        Some(Self {
            recipients,
            digests,
            sealed,
            certificates,
            lists,
            signers,
        })
    }
}

const PKCS7: &[Row] = &[
    (
        "in",
        Any("FILE"),
        "read the structure from this file, and not from standard input",
    ),
    ("inform", Form, "the format of that: PEM or DER"),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    ("outform", Form, "the format to write: PEM or DER"),
    ("noout", Flag, "do not write the structure"),
    (
        "print_certs",
        Flag,
        "write the certificates and lists in it, and not the structure",
    ),
    (
        "text",
        Flag,
        "with -print_certs: show each certificate as text",
    ),
    (
        "quiet",
        Flag,
        "with -print_certs: write the certificates without their names",
    ),
    ("print", Flag, "show each field of the structure"),
];
const CRL2PKCS7: &[Row] = &[
    (
        "in",
        Any("FILE"),
        "read the list from this file, and not from standard input",
    ),
    ("inform", Form, "the format of that: PEM or DER"),
    ("nocrl", Flag, "read no list, and put none in"),
    (
        "certfile",
        Any("FILE"),
        "put the certificates of this file in; more than one file can be named",
    ),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    ("outform", Form, "the format to write: PEM or DER"),
];
const NSEQ: &[Row] = &[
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
        "toseq",
        Flag,
        "make a sequence of certificates, and do not take one apart",
    ),
];
fn load(path: Option<&OsStr>) -> Result<Vec<u8>> {
    files::read_most(path, LIMIT).or_else(|e| {
        let (path, why) = (path.unwrap_or(OsStr::new("-")), bu_diag::file_error(&e));
        fail(format!(
            "Can't open \"{}\" for reading, {why}",
            path.to_string_lossy()
        ))
    })
}
/// The formats that these commands know.
fn form(own: &Args, option: &str) -> Result<Format> {
    match own.form(option) {
        Format::Package | Format::Other => {
            let word = own.text(option).unwrap_or_default();
            let name = own.name;
            Err(own.wrong(&format!(
                "Bad format \"{word}\"; must be one of:  pem der\n{name}: Invalid format \"{word}\" \
                 for option -{option}"
            )))
        }
        own => Ok(own),
    }
}
fn put(out: &mut Out, form: Format, raw: &[u8]) -> Result<()> {
    match form {
        Format::Der => out.direct(raw),
        _ => out.direct(&mime::block("PKCS7", raw)),
    }
}

pub fn pkcs7(args: &[OsString]) -> Result<()> {
    let tables = &[PKCS7, SOURCES];
    let own = match Args::read("pkcs7", tables, Rest::None, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Show a PKCS #7 structure, write it in another format, or take the \
                         certificates and\nlists out of it.";
            return super::super::help("pkcs7 [OPTION]...", about, tables);
        }
    };
    let (from, to) = (form(&own, "inform")?, form(&own, "outform")?);
    let mut raw = load(own.value("in"))?;
    let labels: [&[u8]; 3] = [b"PKCS7", b"PKCS #7 SIGNED DATA", b"CERTIFICATE"];
    if from == Format::Pem {
        let mut all = pem::blocks(&raw).into_iter();
        let first = all.find(|own| labels.contains(&own.0));
        raw = first.and_then(|own| own.1).unwrap_or_default();
    }
    let Some(message) = Message::read(raw, Format::Der, Dialect::Smime) else {
        return fail("unable to load PKCS7 object");
    };
    let raw = &message.raw;
    let mut out = Out::open("", own.value("out"))?;
    if own.has("print") {
        let (text, whole) = show::older(raw);
        out.direct(&text)?;
        if !whole {
            out.close()?;
            return fail("pkcs7: The rest of the structure is damaged");
        }
    }
    if !own.has("print_certs") {
        if !own.has("noout") {
            put(&mut out, to, raw)?;
        }
        return out.close();
    }
    let (kind, inside) = signed::kind(raw).unwrap_or((&[], None));
    let (certificates, lists) = match inside {
        Some(own) if kind == BOTH => {
            Both::read(own).map_or(Default::default(), |own| (own.certificates, own.lists))
        }
        Some(own) if kind == signed::SIGNED => {
            Signed::read(own).map_or(Default::default(), |own| (own.certificates, own.lists))
        }
        _ => Default::default(),
    };
    let mut parts = Parts::default();
    parts.look = names::CAPITALS;
    for raw in certificates {
        let Some(view) = View::read(raw) else {
            bu_sys::eprintln!("pkcs7: One of the certificates cannot be read");
            continue;
        };
        match own.has("text") {
            _ if own.has("quiet") => {}
            true => out.add(text::certificate(&view, parts, None)),
            false => {
                out.line(names::USUAL.titled("subject=", view.subject, 0));
                out.line(names::USUAL.titled("issuer=", view.issuer, 0));
            }
        }
        if !own.has("noout") {
            out.add(pem::encode("CERTIFICATE", raw));
        }
        out.line("");
    }
    for raw in lists {
        let Some(list) = Listing::read(raw) else {
            bu_sys::eprintln!("pkcs7: One of the lists cannot be read");
            continue;
        };
        out.add(text::listing(&list, names::USUAL));
        if !own.has("noout") {
            out.add(pem::encode("X509 CRL", raw));
        }
        out.line("");
    }
    out.close()
}

/// The certificates of a file of PEM. None if one of them is damaged.
pub fn certificates(raw: &[u8]) -> Option<Vec<Vec<u8>>> {
    let labels: [&[u8]; 3] = [b"CERTIFICATE", b"X509 CERTIFICATE", b"TRUSTED CERTIFICATE"];
    let own = pem::blocks(raw).into_iter();
    let own = own.filter(|own| labels.contains(&own.0));
    let first = |(label, raw): (&[u8], Option<Vec<u8>>)| {
        let raw = raw?;
        // A trusted one has the ways to use it behind the certificate.
        let own = match label.starts_with(b"TRUSTED") {
            true => Der(&raw).element(48)?.0.to_vec(),
            false => raw,
        };
        View::read(&own).is_some().then_some(own)
    };
    own.map(first).collect()
}
pub fn crl2pkcs7(args: &[OsString]) -> Result<()> {
    let tables = &[CRL2PKCS7, SOURCES];
    let own = match Args::read("crl2pkcs7", tables, Rest::None, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about =
                "Put certificates and a list of revoked ones into a PKCS #7 structure that \
                         has no\nsigner.";
            return super::super::help("crl2pkcs7 [OPTION]...", about, tables);
        }
    };
    let (from, to) = (form(&own, "inform")?, form(&own, "outform")?);
    let mut list = Vec::new();
    if !own.has("nocrl") {
        let raw = load(own.value("in"))?;
        let own = match from {
            Format::Der => ber::der(raw),
            _ => keys::blocks(&raw, Some(from), &[b"X509 CRL"])
                .into_iter()
                .next(),
        };
        list = match own.filter(|own| Listing::read(own).is_some()) {
            Some(own) => own,
            None => return fail("unable to load CRL"),
        };
    }
    let mut all = Vec::new();
    for path in own.given.iter().filter(|own| own.0 == "certfile") {
        let failed = |why: &str| {
            let path = path.1.to_string_lossy();
            fail(format!("{why}, {path}\nerror loading certificates"))
        };
        let Ok(raw) = files::read(Some(&path.1)) else {
            return failed("error opening the file");
        };
        match certificates(&raw) {
            Some(own) => all.extend(own),
            None => return failed("error reading the file"),
        }
    }
    let content = sequence(&[&value(6, signed::DATA)]);
    let kept = match own.has("certfile") {
        true => value(0xa0, &all.concat()),
        false => Vec::new(),
    };
    let revoked = match list.is_empty() {
        true => Vec::new(),
        false => value(0xa1, &list),
    };
    let whole = sequence(&[
        &value(2, &[1]),
        &value(49, &[]),
        &content,
        &kept,
        &revoked,
        &value(49, &[]),
    ]);
    let mut out = Out::open("", own.value("out"))?;
    put(&mut out, to, &info(signed::SIGNED, &whole))?;
    out.close()
}

/// The certificates of such a sequence.
pub fn sequenced(raw: &[u8]) -> Option<Vec<&[u8]>> {
    let (kind, inside) = signed::kind(raw)?;
    let mut own = Der(inside.filter(|_| kind == NETSCAPE)?);
    let all = each(own.read(48)?)?;
    own.end()?;
    let good = all.iter().all(|own| View::read(own).is_some());
    good.then_some(all)
}
pub fn nseq(args: &[OsString]) -> Result<()> {
    let tables = &[NSEQ, SOURCES];
    let own = match Args::read("nseq", tables, Rest::None, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Take apart a sequence of certificates of the kind that Netscape had, or \
                         make one.";
            return super::super::help("nseq [OPTION]...", about, tables);
        }
    };
    let path = own.value("in");
    let raw = load(path)?;
    let failed = |what: &str| {
        let path = path.map_or("-".into(), OsStr::to_string_lossy);
        fail(format!("nseq: Error reading {what} file {path}"))
    };
    if own.has("toseq") {
        let all = match certificates(&raw) {
            Some(own) if !own.is_empty() => own,
            _ => return failed("certs"),
        };
        let mut out = Out::open("", own.value("out"))?;
        let whole = info(NETSCAPE, &value(48, &all.concat()));
        out.add(pem::encode("CERTIFICATE", &whole));
        return out.close();
    }
    let all = keys::blocks(&raw, Some(Format::Pem), &[b"CERTIFICATE"]);
    let Some(all) = all.first().and_then(|own| sequenced(own)) else {
        return failed("sequence");
    };
    let mut out = Out::open("", own.value("out"))?;
    for raw in all {
        let Some(view) = View::read(raw) else {
            break;
        };
        out.line(names::USUAL.titled("subject=", view.subject, 0));
        out.line(names::USUAL.titled("issuer=", view.issuer, 0));
        out.add(pem::encode("CERTIFICATE", raw));
    }
    out.close()
}
