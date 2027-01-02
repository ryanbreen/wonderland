//! `openssl cms` (openssl-cms(1ssl)) and `openssl smime` (openssl-smime(1ssl)): what is signed,
//! sealed, or both, as CMS (RFC 5652) and the older PKCS #7 (RFC 2315) write it, alone or in mail.
mod ber;
#[cfg(test)]
mod damaged;
mod mime;
pub mod sealed;
mod show;
pub mod signed;
mod store;

use super::{
    args::{Any, Args, Asked, Flag, Form, Format, Rest, Row, Title, SOURCES},
    config::Config,
    digests::{self, Kind},
    fail, fault,
    files::{self, Out},
    generate, keys, make, pss,
    trust::{self, Trust},
    Fault, Result,
};
use bu_cipher::{
    der::{self, sequence, value, Der},
    ec, pem,
    private::Private,
};
use bu_flate::Work;
use bu_sys::accounts::session::Secret;
use bu_tls::x509::{self, explain, Purpose};
use mime::{canonical, Dialect, Text};
pub use sealed::is_pair;
use sealed::{Cipher, Envelope, For, Recipient, Sealed, Whole, Wrap};
use signed::{Hand, Manner, Request, Signed, Who};
use std::{
    ffi::{OsStr, OsString},
    path::Path,
};
pub use store::{crl2pkcs7, nseq, pkcs7};

/// The most bytes of a message, which stands in memory.
const LIMIT: u64 = 1 << 31;
/// DigestedData (RFC 5652 section 7), CompressedData, and its one way to compress (RFC 3274).
const DIGESTED: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x07\x05";
const COMPRESSED: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x10\x01\x09";
const ZLIB: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x10\x03\x08";

/// What the older command does.
const FEW: &[Row] = &[
    ("", Title, "What to do"),
    ("encrypt", Flag, "encrypt a message for recipients"),
    ("decrypt", Flag, "decrypt a message"),
    ("sign", Flag, "sign a message"),
    ("resign", Flag, "add signers to a message that is signed"),
    ("verify", Flag, "check the signatures of a message"),
];
const OLDER: &[Row] = &[("pk7out", Flag, "write the PKCS #7 structure as PEM")];
/// What the newer one does besides.
const MORE: &[Row] = &[
    (
        "sign_receipt",
        Flag,
        "sign a receipt for a message that asks for one",
    ),
    (
        "verify_receipt",
        Any("FILE"),
        "check the receipt in this file against the message",
    ),
    ("digest_create", Flag, "put a message with its digest"),
    ("digest_verify", Flag, "check such a digest"),
    ("compress", Flag, "compress a message"),
    ("uncompress", Flag, "give a compressed message back"),
    (
        "EncryptedData_encrypt",
        Flag,
        "encrypt a message with the key of -secretkey itself",
    ),
    ("EncryptedData_decrypt", Flag, "decrypt such a message"),
    ("data_create", Flag, "put a message as mere data"),
    ("data_out", Flag, "give such data back"),
    ("cmsout", Flag, "read a structure and write it again"),
];
const COMMON: &[Row] = &[
    ("", Title, "Files"),
    ("in", Any("FILE"), "read this file, and not standard input"),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    (
        "inform",
        Form,
        "the format of the input: SMIME, PEM, or DER",
    ),
    ("outform", Form, "the format of the output, the same way"),
    (
        "content",
        Any("FILE"),
        "the content that a structure signs without having it",
    ),
    ("binary", Flag, "leave the ends of lines as they are"),
    ("crlfeol", Flag, "end the lines of mail with CR LF"),
    (
        "text",
        Flag,
        "add headers for plain text, or take them away",
    ),
    ("stream", Flag, "write lengths that an end mark tells"),
    ("indef", Flag, "the same as -stream"),
    ("noindef", Flag, "nothing, since that is the default"),
    ("to", Any("TEXT"), "the header To of the mail"),
    ("from", Any("TEXT"), "the header From of the mail"),
    ("subject", Any("TEXT"), "the header Subject of the mail"),
    (
        "config",
        Any("FILE"),
        "read the names of objects from this file",
    ),
    ("", Title, "Keys"),
    ("inkey", Any("FILE"), "the private key"),
    ("keyform", Form, "the format of the key: PEM, DER, or P12"),
    (
        "passin",
        Any("SOURCE"),
        "where the password of the key comes from",
    ),
    ("recip", Any("FILE"), "the certificate of a recipient"),
    (
        "certfile",
        Any("FILE"),
        "more certificates, to send or to look for signers in",
    ),
    ("", Title, "Signatures"),
    (
        "signer",
        Any("FILE"),
        "the certificate of a signer, or where to write those",
    ),
    ("md", Any("DIGEST"), "the digest, which is SHA-256 else"),
    ("nodetach", Flag, "put the content in the structure"),
    ("nocerts", Flag, "do not send the certificates of signers"),
    ("noattr", Flag, "sign the content and nothing besides"),
    (
        "nosmimecap",
        Flag,
        "do not say which ciphers the signer can read",
    ),
    ("nosigs", Flag, "do not check signatures"),
    ("noverify", Flag, "do not check the certificates of signers"),
    (
        "nointern",
        Flag,
        "do not look for signers in the message itself",
    ),
    ("", Title, "Whom to trust"),
];
const OLD_ONLY: &[Row] = &[(
    "nochain",
    Flag,
    "do not use the certificates of the message as links",
)];
const NEW_ONLY: &[Row] = &[
    ("", Title, "Only for cms"),
    ("rctform", Form, "the format of the receipt"),
    (
        "asciicrlf",
        Flag,
        "trim spaces and empty lines at the ends, and say so",
    ),
    (
        "econtent_type",
        Any("NAME"),
        "the type of the content, which is data else",
    ),
    (
        "keyid",
        Flag,
        "name certificates by the identifiers of their keys",
    ),
    (
        "keyopt",
        Any("NAME:VALUE"),
        "how the key before this signs or gets its message",
    ),
    ("pwri_password", Any("TEXT"), "a password for the message"),
    ("secretkey", Any("HEX"), "a key that both sides have"),
    ("secretkeyid", Any("HEX"), "the identifier of that key"),
    (
        "originator",
        Any("FILE"),
        "the certificate of who encrypted it",
    ),
    ("wrap", Any("CIPHER"), "how a key on a curve wraps the key"),
    ("aes128-wrap", Flag, "the same with AES and 128 bits"),
    ("aes192-wrap", Flag, "the same with 192 bits"),
    ("aes256-wrap", Flag, "the same with 256 bits"),
    ("des3-wrap", Flag, "the same with Triple DES"),
    (
        "debug_decrypt",
        Flag,
        "nothing more, since a wrong key is always told",
    ),
    (
        "digest",
        Any("HEX"),
        "sign this digest of a content that is elsewhere",
    ),
    ("cades", Flag, "sign or check the name of the certificate"),
    ("no_signing_time", Flag, "do not sign the time"),
    (
        "receipt_request_all",
        Flag,
        "ask all recipients for a receipt",
    ),
    (
        "receipt_request_first",
        Flag,
        "ask those who get the message first",
    ),
    (
        "receipt_request_from",
        Any("ADDRESS"),
        "ask this address for a receipt",
    ),
    (
        "receipt_request_to",
        Any("ADDRESS"),
        "where the receipts should go",
    ),
    (
        "receipt_request_print",
        Flag,
        "show what a message asks for",
    ),
    (
        "no_content_verify",
        Flag,
        "do not check the digest of the content",
    ),
    (
        "no_attr_verify",
        Flag,
        "do not check signatures of attributes",
    ),
    (
        "verify_retcode",
        Flag,
        "end with 32 and the reason if a check fails",
    ),
    (
        "certsout",
        Any("FILE"),
        "write the certificates of the message to this file",
    ),
    ("noout", Flag, "do not write the structure"),
    ("print", Flag, "show the structure as text"),
    ("nameopt", Any("LIST"), "how names are shown"),
];

pub fn cms(args: &[OsString]) -> Result<()> {
    let tables: &[&[Row]] = &[
        FEW,
        MORE,
        COMMON,
        trust::STORES,
        trust::LOOKS,
        NEW_ONLY,
        SOURCES,
    ];
    let own = match Args::read("cms", tables, Rest::Cipher, usize::MAX, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Sign, check, encrypt, decrypt, and show messages.";
            return super::help("cms [OPTION]... [CERTIFICATE]...", about, tables);
        }
    };
    let does = FEW.iter().chain(MORE).map(|own| own.0);
    let does: Vec<_> = does.filter(|own| !own.is_empty()).collect();
    let Some(what) = own.last(&does) else {
        bu_sys::eprintln!("No operation option (-encrypt|-decrypt|-sign|-verify|...) specified.");
        return Err(own.usage());
    };
    if what != "encrypt" && !own.rest.is_empty() {
        bu_sys::eprintln!(
            "Warning: recipient certificate file parameters ignored for operation other than \
             -encrypt"
        );
    }
    if !["sign", "resign"].contains(&what) && own.has("nodetach") {
        bu_sys::eprintln!("Warning: -nodetach option is ignored for non-signing operation");
    }
    run(Task {
        own: &own,
        what,
        dialect: Dialect::Cms,
    })
}
pub fn smime(args: &[OsString]) -> Result<()> {
    let tables: &[&[Row]] = &[
        FEW,
        OLDER,
        COMMON,
        trust::STORES,
        trust::LOOKS,
        OLD_ONLY,
        SOURCES,
    ];
    let own = match Args::read("smime", tables, Rest::Cipher, usize::MAX, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Sign, check, encrypt, and decrypt messages in the older format.";
            return super::help("smime [OPTION]... [CERTIFICATE]...", about, tables);
        }
    };
    let does = FEW.iter().chain(OLDER).map(|own| own.0);
    let does: Vec<_> = does.filter(|own| !own.is_empty()).collect();
    let mut asked = own.given.iter().filter(|own| does.contains(&own.0));
    let Some((what, _)) = asked.next() else {
        bu_sys::eprintln!("No operation (-encrypt|-sign|...) specified");
        return Err(own.usage());
    };
    if let Some((other, _)) = asked.find(|own| own.0 != *what) {
        return fail(format!("smime: Cannot use -{other} together with -{what}"));
    }
    run(Task {
        own: &own,
        what,
        dialect: Dialect::Smime,
    })
}

/// The same with another exit status.
fn with<T>(status: u8, own: Result<T>) -> Result<T> {
    own.map_err(|own| Fault { status, ..own })
}
fn end<T>(status: u8, text: impl Into<String>) -> Result<T> {
    with(status, fail(text))
}
/// ContentInfo.
fn info(kind: &[u8], inside: &[u8]) -> Vec<u8> {
    sequence(&[&value(6, kind), &value(0xa0, inside)])
}

/// A structure in DER that holds, and the content that came beside it in mail.
struct Message {
    raw: Vec<u8>,
    content: Option<Vec<u8>>,
}
impl Message {
    fn read(raw: Vec<u8>, form: Format, dialect: Dialect) -> Option<Self> {
        let labels: &[&[u8]] = match dialect {
            Dialect::Cms => &[b"CMS", b"PKCS7"],
            Dialect::Smime => &[b"PKCS7", b"PKCS #7 SIGNED DATA"],
        };
        let (raw, content) = match form {
            Format::Der => (raw, None),
            Format::Pem => {
                let mut own = pem::blocks(&raw).into_iter();
                (own.find(|own| labels.contains(&own.0))?.1?, None)
            }
            _ => {
                let own = mime::read(&raw)?;
                (own.structure, own.content)
            }
        };
        let raw = ber::der(raw)?;
        holds(&raw, dialect)?.then_some(Self { raw, content })
    }
    /// The inside, if the message is of this kind.
    fn inside(&self, want: &[u8]) -> Option<&[u8]> {
        let (kind, inside) = signed::kind(&self.raw)?;
        inside.filter(|_| kind == want)
    }
    fn signed(&self) -> Option<Signed<'_>> {
        Signed::read(self.inside(signed::SIGNED)?)
    }
}
/// Whether a structure is sound. The older command knows no more than its own standard has.
fn holds(raw: &[u8], dialect: Dialect) -> Option<bool> {
    let (kind, inside) = signed::kind(raw)?;
    let Some(inside) = inside else {
        return (dialect == Dialect::Smime).then_some(true);
    };
    let newer = matches!(kind, sealed::AUTHENTICATED | COMPRESSED);
    if dialect == Dialect::Smime && newer {
        return Some(true);
    }
    Some(match kind {
        signed::SIGNED => Signed::read(inside).is_some(),
        sealed::ENVELOPED | sealed::AUTHENTICATED => {
            let own = Envelope::read(kind, inside)?;
            let mut all = own.recipients.iter();
            let older = kind == sealed::ENVELOPED
                && all.all(|own| matches!(own, Recipient::Transport(Who::Issued(..), ..)));
            dialect == Dialect::Cms || older
        }
        sealed::ENCRYPTED => Sealed::encrypted(inside).is_some(),
        signed::DATA => Der(inside).read(4).is_some(),
        DIGESTED | COMPRESSED => {
            let (.., mut rest) = holding(inside)?;
            if kind == DIGESTED {
                rest.read(4)?;
            }
            rest.end().is_some()
        }
        store::BOTH => store::Both::read(inside).is_some(),
        _ => true,
    })
}
/// What DigestedData and CompressedData have: how it was made, the type of the content and the
/// content, and what stands behind it.
type Holding<'a> = (Der<'a>, &'a [u8], Option<&'a [u8]>, Der<'a>);
fn holding(raw: &[u8]) -> Option<Holding<'_>> {
    let mut own = Der::sequence(raw)?;
    own.number()?;
    let how = x509::form::algorithm(&mut own)?;
    let (kind, content) = signed::content(own.seq()?)?;
    Some((how, kind, content, own))
}

/// A certificate, the file of its key, and what options say about them.
struct Pair<'a> {
    certificate: &'a OsStr,
    key: Option<&'a OsStr>,
    options: Vec<String>,
}
struct Task<'a> {
    own: &'a Args,
    what: &'static str,
    dialect: Dialect,
}
fn run(own: Task) -> Result<()> {
    if let Some(path) = own.own.value("config") {
        Config::read(Path::new(path))?.objects()?;
    }
    match own.what {
        "encrypt" => own.encrypt(),
        "decrypt" => own.decrypt(),
        "sign" => own.sign(),
        "resign" => own.resign(),
        "verify" => own.verify(),
        "pk7out" => own.pk7out(),
        "sign_receipt" => own.sign_receipt(),
        "verify_receipt" => own.verify_receipt(),
        "digest_create" => own.digest_create(),
        "digest_verify" => own.digest_verify(),
        "compress" => own.compress(),
        "uncompress" => own.uncompress(),
        "EncryptedData_encrypt" => own.encrypt_with_key(),
        "EncryptedData_decrypt" => own.decrypt_with_key(),
        "data_create" => {
            let text = own.text()?;
            own.put(&info(signed::DATA, &value(4, &text)), None)
        }
        "data_out" => {
            let message = own.message()?;
            let inside = message.inside(signed::DATA);
            match inside.and_then(|own| Der(own).read(4)) {
                Some(text) => own.give(text, "The content is no mere text"),
                None => end(4, "cms: The message is of another type than data"),
            }
        }
        _ => own.show(),
    }
}
impl<'a> Task<'a> {
    fn is_older(&self) -> bool {
        self.dialect == Dialect::Smime
    }
    /// An option that only one of the commands has.
    fn is(&self, option: &str) -> bool {
        !self.is_older() && self.own.has(option)
    }
    fn newer(&self, option: &str) -> Option<&'a OsStr> {
        let own = self.own;
        (!self.is_older()).then(|| own.value(option)).flatten()
    }
    /// The format of a message, which is that of mail when nothing is said.
    fn form(&self, option: &str) -> Result<Format> {
        let own = self.own;
        let Some(text) = own.text(option) else {
            return Ok(Format::Other);
        };
        match &text.to_ascii_lowercase()[..] {
            "pem" | "p" => Ok(Format::Pem),
            "der" | "d" => Ok(Format::Der),
            "smime" | "s" => Ok(Format::Other),
            _ => {
                let name = own.name;
                let why = format!("Bad format \"{text}\"; must be one of:  pem der smime");
                let what = format!("{name}: Invalid format \"{text}\" for option -{option}");
                Err(own.wrong(&format!("{why}\n{what}")))
            }
        }
    }
    fn streams(&self) -> bool {
        self.own.has("stream") || self.own.has("indef")
    }
    fn hex(&self, option: &str, what: &str) -> Result<Option<Secret>> {
        let Some(text) = self.newer(option).map(OsStr::to_string_lossy) else {
            return Ok(None);
        };
        match generate::hex(&text) {
            Some(own) => Ok(Some(Secret(own))),
            None => {
                // Which key it is stays unsaid.
                bu_sys::eprintln!("Invalid {what}");
                Err(self.own.usage())
            }
        }
    }

    /// The bytes of -in.
    fn input(&self) -> Result<Vec<u8>> {
        let path = self.own.value("in");
        with(
            2,
            files::read_most(path, LIMIT).or_else(|e| {
                let (name, why) = (keys::shown(path), bu_diag::file_error(&e));
                fail(format!("Can't open \"{name}\" for reading, {why}"))
            }),
        )
    }
    fn out(&self) -> Result<Out> {
        with(2, Out::open("", self.own.value("out")))
    }
    fn how(&self) -> Text {
        match self.own.has("binary") {
            true => Text::Binary,
            false if self.is("asciicrlf") => Text::Ascii,
            false => Text::Lines,
        }
    }
    /// A content for a new message, as all who read it have it.
    fn text(&self) -> Result<Vec<u8>> {
        let mut raw = self.input()?;
        if self.own.has("text") {
            raw.splice(..0, mime::PLAIN.iter().copied());
        }
        Ok(canonical(raw, self.how()))
    }
    fn message(&self) -> Result<Message> {
        let form = self.form("inform")?;
        let own = Message::read(self.input()?, form, self.dialect);
        let what = match self.dialect {
            Dialect::Cms => "Error reading SMIME Content Info",
            Dialect::Smime => "Error reading S/MIME message",
        };
        own.map_or_else(|| end(2, what), Ok)
    }
    /// The type of a new content.
    fn kind(&self, usual: &[u8]) -> Result<Vec<u8>> {
        let Some(name) = self.newer("econtent_type").map(OsStr::to_string_lossy) else {
            return Ok(usual.to_vec());
        };
        match x509::named(&name) {
            Some(own) => Ok(own),
            None => {
                bu_sys::eprintln!("Invalid OID {name}");
                Err(self.own.usage())
            }
        }
    }
    /// What a message held, without the headers of a text if they should go.
    fn give(&self, text: &[u8], wrong: &str) -> Result<()> {
        let mut out = self.out()?;
        out.direct(self.bare(text, wrong)?)?;
        out.close()
    }
    fn bare<'b>(&self, text: &'b [u8], wrong: &str) -> Result<&'b [u8]> {
        match self.own.has("text") {
            true => mime::plain(text).map_or_else(|| end(4, wrong), Ok),
            false => Ok(text),
        }
    }
    /// Write a structure, and what it signs beside it in mail.
    fn put(&self, raw: &[u8], content: Option<&[u8]>) -> Result<()> {
        let mut out = self.out()?;
        let heads = [("To", "to"), ("From", "from"), ("Subject", "subject")];
        let told = heads.map(|(name, option)| (name, self.own.text(option)));
        let ahead = told.iter();
        let ahead = ahead.filter_map(|(name, own)| Some((*name, own.as_deref()?)));
        let ahead: Vec<_> = ahead.collect();
        match self.form("outform")? {
            Format::Der => out.direct(raw)?,
            Format::Pem => {
                for (name, own) in ahead.iter().filter(|_| self.is_older()) {
                    out.line(format!("{name}: {own}"));
                }
                out.direct(&mime::block(self.dialect.label(), raw))?;
            }
            _ => {
                let write = mime::Write {
                    dialect: self.dialect,
                    ahead,
                    returns: self.own.has("crlfeol"),
                };
                let (kind, digests) = self.described(raw);
                match content {
                    Some(own) => {
                        let [first, last] = write.signed(own, raw, &digests)?;
                        out.direct(&first)?;
                        out.direct(own)?;
                        out.direct(&last)?;
                    }
                    None => out.direct(&write.whole(raw, kind))?,
                }
            }
        }
        out.close()
    }
    /// The type of S/MIME of a structure, and the names of its digests.
    fn described(&self, raw: &[u8]) -> (Option<&'static str>, String) {
        let own = ber::der(raw.to_vec()).unwrap_or_default();
        let read = || {
            let (kind, inside) = signed::kind(&own)?;
            if kind != signed::SIGNED {
                let own = match kind {
                    sealed::ENVELOPED => "enveloped-data",
                    sealed::AUTHENTICATED if !self.is_older() => "authEnveloped-data",
                    COMPRESSED => "compressed-data",
                    _ => return None,
                };
                return Some((Some(own), String::new()));
            }
            let own = Signed::read(inside?)?;
            let name = match own.kind {
                signed::RECEIPT => "signed-receipt",
                _ if own.signers.is_empty() => "certs-only",
                _ => "signed-data",
            };
            let digests = own.digests.iter().filter_map(|own| {
                let own = signed::digest(Der::sequence(own)?);
                Some(match own?.name {
                    // These two never had their hyphen.
                    own @ ("sha1" | "md5") => own.to_string(),
                    own => own.replacen("sha", "sha-", 1),
                })
            });
            let digests: Vec<_> = digests.collect();
            Some((Some(name), digests.join(",")))
        };
        read().unwrap_or_default()
    }
    /// Put the parts of a structure together, with lengths or with end marks.
    fn joined(&self, own: &Whole) -> Vec<u8> {
        let kind = value(6, own.kind);
        if self.streams() {
            let content = ber::pieces(0x80, &own.content);
            let inner = ber::open(48, &[&own.info, &content]);
            let inner = ber::open(48, &[&own.before, &inner, &own.behind]);
            return ber::open(48, &[&kind, &ber::open(0xa0, &[&inner])]);
        }
        let layers: [(u8, &[u8], &[u8]); 5] = [
            (0x80, &[], &[]),
            (48, &own.info, &[]),
            (48, &own.before, &own.behind),
            (0xa0, &[], &[]),
            (48, &kind, &[]),
        ];
        ber::around(&own.content, &layers)
    }

    /// The certificates that `option` names, each with the key and the options that belong to it.
    fn pairs(&self, option: &str) -> Result<Vec<Pair<'a>>> {
        let own: &'a Args = self.own;
        let stuck = || {
            bu_sys::eprintln!("Illegal -inkey without -signer");
            Err(own.usage())
        };
        let mut all: Vec<Pair> = Vec::new();
        let (mut certificate, mut key) = (None, None);
        let mut options = Vec::new();
        let mut settle = |certificate: &mut Option<&'a OsStr>,
                          key: &mut Option<&'a OsStr>,
                          options: &mut Vec<String>| {
            certificate.take().map(|own| {
                all.push(Pair {
                    certificate: own,
                    key: key.take(),
                    options: std::mem::take(options),
                });
            })
        };
        for (name, path) in &own.given {
            let path = path.as_os_str();
            if *name == option {
                settle(&mut certificate, &mut key, &mut options);
                certificate = Some(path);
            } else if *name == "inkey" && option == "signer" {
                if key.is_some() && settle(&mut certificate, &mut key, &mut options).is_none() {
                    return stuck();
                }
                key = Some(path);
            } else if *name == "keyopt" {
                if certificate.is_none() && key.is_none() {
                    bu_sys::eprintln!("No key specified");
                    return Err(own.usage());
                }
                options.push(path.to_string_lossy().into_owned());
            }
        }
        settle(&mut certificate, &mut key, &mut options);
        match key.is_some() && !all.is_empty() {
            true => stuck(),
            false => Ok(all),
        }
    }
    fn password(&self) -> Result<Option<Secret>> {
        let [own, _] = files::passwords(self.own.text("passin").as_deref(), None)?;
        Ok(own)
    }
    fn private(&self, path: &OsStr, password: Option<&Secret>) -> Result<Private> {
        let form = self.own.told_form("keyform");
        with(
            2,
            keys::private(Some(path), form, password, "private key of signing key"),
        )
    }
    /// Those who sign.
    fn hands(&self) -> Result<Vec<Hand>> {
        let digest = match self.own.text("md") {
            None => None,
            Some(name) => match digests::chosen(&[name.to_string()]) {
                Ok(Some(own)) => Some(own),
                _ if digests::is(&name) => return Err(digests::chosen(&[name.into()]).unwrap_err()),
                _ => {
                    let name = format!("Unknown option or message digest: {name}");
                    return Err(self.own.wrong(&name));
                }
            },
        };
        let pairs = self.pairs("signer")?;
        if pairs.is_empty() {
            if self.what == "sign_receipt" {
                return end(2, "No signer certificate specified");
            }
            bu_sys::eprintln!("No signer certificate specified");
            return Err(self.own.usage());
        }
        let password = self.password()?;
        let status = if self.is_older() { 3 } else { 2 };
        let hand = |own: &Pair| {
            let path = Some(own.certificate);
            let read = keys::certificate(path, None, password.as_ref(), "signer certificate");
            let certificate = with(status, read)?;
            let key = self.private(own.key.unwrap_or(own.certificate), password.as_ref());
            let key = with(status, key)?;
            if !sealed::is_pair(&key, &certificate) {
                return end(3, "The private key does not belong to the certificate");
            }
            let options: Vec<_> = own.options.iter().map(|own| own.into()).collect();
            let how = with(3, make::How::read(digest, &options))?;
            let whole = matches!(key, Private::Edwards(..) | Private::Quantum(_));
            if whole && self.is_older() {
                return end(3, "signing not supported for this key type");
            }
            let digest = match (digest, &key) {
                (Some(own), _) => own,
                (None, _) if whole => {
                    return end(
                        3,
                        "A key of this kind has no usual digest: name one with -md",
                    );
                }
                (None, Private::Pss(_, only)) => with(3, pss::digest(*only))?,
                (None, Private::Curve(ec::Name::Sm2, _)) => digests::SM3,
                (None, _) => digests::SHA256,
            };
            match (&key, how.pss) {
                (Private::Pss(..) | Private::Curve(ec::Name::Sm2, _), _) if self.is_older() => {
                    return end(3, "signing not supported for this key type");
                }
                (Private::Rsa(_), _) | (Private::Pss(..), _) | (_, None) => {}
                _ => return end(3, "parameter error \"rsa_padding_mode\""),
            }
            Ok(Hand {
                certificate,
                key,
                digest,
                how,
            })
        };
        pairs.iter().map(hand).collect()
    }
    fn more(&self) -> Result<Vec<Vec<u8>>> {
        let what = "certificates of certificate file";
        let path = self.own.value("certfile");
        let own = path.map(|path| keys::certificates(Some(path), None, None, what));
        Ok(with(2, own.transpose())?.unwrap_or_default())
    }
    fn manner(&self) -> Result<Manner> {
        Ok(Manner {
            older: self.is_older(),
            bare: self.own.has("noattr"),
            without_time: self.is("no_signing_time"),
            without_capabilities: self.own.has("nosmimecap"),
            keyid: self.is("keyid"),
            cades: self.is("cades"),
            request: None,
        })
    }
    /// The request for receipts that the options add up to.
    fn request(&self) -> Result<Option<Vec<u8>>> {
        if self.is_older() {
            return Ok(None);
        }
        let own = self.own;
        let [from, to] = ["receipt_request_from", "receipt_request_to"].map(|name| own.all(name));
        let who = own.last(&["receipt_request_all", "receipt_request_first"]);
        if to.is_empty() {
            if from.is_empty() && who.is_none() {
                return Ok(None);
            }
            bu_sys::eprintln!("No Signed Receipts Recipients");
            return Err(own.usage());
        }
        let [from, to] = [&from, &to].map(|own| own.iter().map(|own| &own[..]).collect::<Vec<_>>());
        let first = who == Some("receipt_request_first");
        signed::request(first, &from, &to).map(Some)
    }
    fn sign(&self) -> Result<()> {
        let given = self.newer("digest");
        if given.is_some() && (self.own.has("in") || self.own.has("nodetach") || self.streams()) {
            return end(
                2,
                "Cannot use -digest when -in, -nodetach or streaming is used",
            );
        }
        let given = match given.map(|own| generate::hex(&own.to_string_lossy())) {
            Some(None) => return end(2, "Invalid hex value after -digest"),
            own => own.flatten(),
        };
        let usual = match self.is("asciicrlf") {
            true => signed::ASCII,
            false => signed::DATA,
        };
        let kind = self.kind(usual)?;
        let manner = Manner {
            request: self.request()?,
            ..self.manner()?
        };
        let hands = self.hands()?;
        let more = self.more()?;
        let text = match given {
            Some(_) => None,
            None => Some(self.text()?),
        };
        let digest = |own: Kind| match (&given, &text) {
            (Some(own), _) => own.clone(),
            (None, text) => own.of(&[text.as_deref().unwrap_or_default()]),
        };
        let inside = self.own.has("nodetach");
        let content = text.as_deref().filter(|_| inside);
        let raw = self.seal_signed(&kind, content, &hands, &manner, more, digest, None)?;
        self.put(&raw, text.as_deref().filter(|_| !inside))
    }
    /// SignedData with these signers, and those of an older one.
    #[allow(clippy::too_many_arguments)]
    fn seal_signed(
        &self,
        kind: &[u8],
        content: Option<&[u8]>,
        hands: &[Hand],
        manner: &Manner,
        more: Vec<Vec<u8>>,
        digest: impl Fn(Kind) -> Vec<u8>,
        older: Option<&Signed>,
    ) -> Result<Vec<u8>> {
        let had = |own: Option<&Vec<&[u8]>>| -> Vec<Vec<u8>> {
            own.map_or_else(Vec::new, |own| own.iter().map(|own| own.to_vec()).collect())
        };
        let mut digests = had(older.map(|own| &own.digests));
        let mut certificates = had(older.map(|own| &own.certificates));
        let mut signers: Vec<_> = older
            .map(|own| own.signers.iter().map(|own| own.raw.to_vec()).collect())
            .unwrap_or_default();
        certificates.extend(more);
        // They have one digest, so this is one pass over the content.
        let hashed = hands.first().map(|own| digest(own.digest));
        for own in hands {
            let hashed = hashed.as_deref().unwrap_or_default();
            // One is enough for all who have it, whether it has a parameter or not.
            let mut names = digests
                .iter()
                .filter_map(|raw| signed::digest(Der::sequence(raw)?));
            if !names.any(|had| had.name == own.digest.name) {
                digests.push(signed::told_digest(own.digest, manner.older)?);
            }
            signers.push(with(3, own.sign(kind, hashed, manner))?);
            if !self.own.has("nocerts") {
                certificates.push(own.certificate.clone());
            }
        }
        let lists = older.map_or(&[][..], |own| &own.lists);
        let (before, behind) =
            signed::around(kind, &digests, &certificates, lists, &signers, manner.older);
        let kind = value(6, kind);
        if let Some(content) = content.filter(|_| self.streams()) {
            let content = ber::open(0xa0, &[&ber::pieces(4, content)]);
            let content = ber::open(48, &[&kind, &content]);
            let inner = ber::open(48, &[&before, &content, &behind]);
            let inner = ber::open(0xa0, &[&inner]);
            return Ok(ber::open(48, &[&value(6, signed::SIGNED), &inner]));
        }
        let outer = value(6, signed::SIGNED);
        let layers: [(u8, &[u8], &[u8]); 6] = [
            (4, &[], &[]),
            (0xa0, &[], &[]),
            (48, &kind, &[]),
            (48, &before, &behind),
            (0xa0, &[], &[]),
            (48, &outer, &[]),
        ];
        Ok(match content {
            Some(own) => ber::around(own, &layers),
            None => ber::around(&[], &layers[2..]),
        })
    }
    fn resign(&self) -> Result<()> {
        let hands = self.hands()?;
        let more = self.more()?;
        let message = self.message()?;
        let Some(older) = message.signed() else {
            return end(3, "The message is not signed");
        };
        // What the others signed says what the content is.
        let kind = hands.first().map_or(digests::SHA256, |own| own.digest);
        let mut had = older.signers.iter().filter(|own| {
            let own = signed::digest(own.digest);
            own.is_some_and(|own| own.name == kind.name)
        });
        let Some(hashed) = had.find_map(signed::Signer::hashed) else {
            return end(3, "No signer of the message has a digest of this kind");
        };
        let digest = |_| hashed.to_vec();
        let manner = self.manner()?;
        let raw = self.seal_signed(
            older.kind,
            older.content,
            &hands,
            &manner,
            more,
            digest,
            Some(&older),
        )?;
        self.put(&raw, message.content.as_deref())
    }
    fn sign_receipt(&self) -> Result<()> {
        let hands = self.hands()?;
        let more = self.more()?;
        let message = self.message()?;
        let Some(asked) = message.signed() else {
            return end(3, "The message is not signed");
        };
        let mut signers = asked.signers.iter();
        let Some(hand) = hands.first() else {
            return fail("");
        };
        let manner = self.manner()?;
        let own = signers.find_map(|own| {
            let own = signed::receipt(own, asked.kind, hand, &manner);
            own.transpose()
        });
        let Some(own) = own else {
            return end(3, "No signer of the message asks for a receipt");
        };
        let [text, signer] = with(3, own)?;
        let mut certificates = more;
        if !self.own.has("nocerts") {
            certificates.push(hand.certificate.clone());
        }
        let digest = signed::told_digest(hand.digest, false)?;
        let (before, behind) = signed::around(
            signed::RECEIPT,
            &[digest],
            &certificates,
            &[],
            &[signer],
            false,
        );
        let content = value(0xa0, &value(4, &text));
        let content = sequence(&[&value(6, signed::RECEIPT), &content]);
        let raw = info(signed::SIGNED, &sequence(&[&before, &content, &behind]));
        self.put(&raw, None)
    }

    /// The certificates of those who signed this, and whether what they signed besides the content
    /// is theirs. The error says what is wrong.
    fn signers(
        &self,
        own: &Signed,
        hashed: impl Fn(Kind) -> Vec<u8>,
    ) -> Result<(Vec<Vec<u8>>, Option<&'static str>)> {
        let more = self.more()?;
        let mut trust =
            Trust::read(self.own, &[], &[], &[]).map_err(|own| Fault { status: 2, ..own })?;
        let mut found = Vec::new();
        if own.signers.is_empty() {
            return end(4, "The message has no signer");
        }
        for one in &own.signers {
            let inner = own.certificates.iter().map(|own| own.to_vec());
            let inner = inner.filter(|_| !self.own.has("nointern"));
            let mut all = more.iter().cloned().chain(inner);
            match all.find(|raw| one.who.is(raw)) {
                Some(raw) => found.push(raw),
                None => return end(4, "The certificate of a signer is missing"),
            }
        }
        if !self.own.has("noverify") {
            let alone = self.is_older() && self.own.has("nochain");
            let links = own.certificates.iter().filter(|_| !alone);
            trust.others.extend(more);
            trust.others.extend(links.map(|own| own.to_vec()));
            trust.revoke(&own.lists);
            trust.purpose = trust.purpose.or(Some(Purpose::SignMail));
            for raw in &found {
                let answer = trust.examine(raw);
                let code = match &answer {
                    None => return end(4, "The certificate of a signer is damaged"),
                    Some(own) => own.events.iter().find(|own| own.0 != 0),
                };
                if let Some((code, _)) = code {
                    return end(4, format!("The signer is not trusted: {}", explain(*code)));
                }
            }
        }
        let checks = |option| !self.own.has("nosigs") && !self.is(option);
        let mut wrong = None;
        for (one, raw) in own.signers.iter().zip(&found) {
            let Some(kind) = signed::digest(one.digest) else {
                return end(4, "A signer used a digest that is not built");
            };
            if !own.announces(one) {
                return end(4, "The message does not announce the digest of a signer");
            }
            let digest = hashed(kind);
            let is_made = || one.is_made_by(raw, &digest);
            if one.signed.is_some() {
                if checks("no_attr_verify") && !is_made() {
                    return end(4, "A signature is not that of its signer");
                }
                if checks("no_content_verify") && !one.is_of(own.kind, &digest) {
                    wrong = Some("The content is not the one that was signed");
                }
            } else if checks("no_content_verify") && !is_made() {
                wrong = Some("A signature is not that of its signer, or of another content");
            }
            if self.is("cades") && one.names(raw) != Some(true) {
                return end(4, "A signature does not name the certificate of its signer");
            }
        }
        Ok((found, wrong))
    }
    fn verify(&self) -> Result<()> {
        let title = match self.dialect {
            Dialect::Smime => "Verification",
            Dialect::Cms if self.is("cades") => "CAdES Verification",
            Dialect::Cms => "CMS Verification",
        };
        let failed = |own: Fault| {
            let coded = self.is("verify_retcode") && own.status == 4;
            let (name, text) = (self.own.name, own.text);
            Fault {
                text: match own.status {
                    4 => format!("{title} failure\n{name}: {text}"),
                    _ => text,
                },
                status: if coded { 32 } else { own.status },
            }
        };
        let message = self.message()?;
        let beside = match self.own.value("content") {
            None => None,
            Some(path) => {
                let own = files::read_most(Some(path), LIMIT);
                let name = path.to_string_lossy();
                let own = own.or_else(|_| end(2, format!("Can't read content file {name}")));
                Some(own?)
            }
        };
        let mut out = self.out()?;
        let own = message.signed();
        self.certificates(own.as_ref())?;
        let missing = |text| failed(end::<()>(4, text).unwrap_err());
        let own = own.ok_or_else(|| missing("The message is not signed"))?;
        // What came beside it counts more than what is inside of it.
        let beside = beside.as_ref().or(message.content.as_ref());
        let made;
        let content = match beside {
            Some(raw) if !self.is_older() => {
                let how = match self.how() {
                    Text::Lines if own.kind == signed::ASCII => Text::Ascii,
                    own => own,
                };
                made = canonical(raw.clone(), how);
                Some(&made[..])
            }
            Some(raw) => Some(&raw[..]),
            None => own.content,
        };
        let content = content.ok_or_else(|| missing("The content is not in the message"))?;
        let text = self.bare(content, "The content is no plain text");
        let (found, wrong) = self
            .signers(&own, |own| own.of(&[content]))
            .map_err(&failed)?;
        let text = text.map_err(&failed)?;
        out.direct(text)?;
        out.close()?;
        if let Some(text) = wrong {
            return Err(missing(text));
        }
        bu_sys::eprintln!("{title} successful");
        if let Some(path) = self.own.value("signer") {
            let write = || {
                let mut out = Out::open("", Some(path))?;
                for own in &found {
                    out.add(pem::encode("CERTIFICATE", own));
                }
                out.close()
            };
            if let Err(why) = write() {
                let name = path.to_string_lossy();
                return end(5, format!("Error writing signers to {name}\n{}", why.text));
            }
        }
        if self.is("receipt_request_print") {
            for (at, one) in own.signers.iter().enumerate() {
                bu_sys::eprint!("Signer {}:\n{}", at + 1, asked(one.signed));
            }
        }
        Ok(())
    }
    fn verify_receipt(&self) -> Result<()> {
        let message = self.message()?;
        let path = self.own.value("verify_receipt");
        let raw = files::read_most(path, LIMIT).or_else(|e| {
            let (name, why) = (keys::shown(path), bu_diag::file_error(&e));
            end(2, format!("Can't open \"{name}\" for reading, {why}"))
        })?;
        let form = self.form("rctform")?;
        let Some(receipt) = Message::read(raw, form, Dialect::Cms) else {
            return end(2, "Error reading SMIME Content Info");
        };
        let check = || {
            let (Some(asked), Some(own)) = (message.signed(), receipt.signed()) else {
                return end(4, "One of the messages is not signed");
            };
            let Some(text) = own.content.filter(|_| own.kind == signed::RECEIPT) else {
                return end(4, "The file has no receipt");
            };
            let (_, wrong) = self.signers(&own, |own| own.of(&[text]))?;
            if let Some(text) = wrong {
                return end(4, text);
            }
            let mut signers = own.signers.iter();
            match signers.all(|own| signed::answers(text, own, &asked)) {
                true => Ok(()),
                false => end(4, "The receipt is for another message"),
            }
        };
        match check() {
            Ok(()) => {
                bu_sys::eprintln!("Verification successful");
                Ok(())
            }
            Err(own) if own.status == 4 => {
                end(4, format!("Verification failure\ncms: {}", own.text))
            }
            Err(own) => Err(own),
        }
    }
    /// Write the certificates of a message where -certsout says.
    fn certificates(&self, own: Option<&Signed>) -> Result<()> {
        let Some(path) = self.newer("certsout") else {
            return Ok(());
        };
        let mut out = with(5, Out::open("", Some(path)))?;
        for own in own.iter().flat_map(|own| &own.certificates) {
            out.add(pem::encode("CERTIFICATE", own));
        }
        with(5, out.close())
    }

    fn cipher(&self) -> Result<Option<Cipher>> {
        with(3, Cipher::chosen(&self.own.others))
    }
    fn failed(&self, own: Fault) -> Fault {
        let what = match self.dialect {
            Dialect::Cms => "Error creating CMS structure",
            Dialect::Smime => "Error creating PKCS#7 structure",
        };
        Fault {
            text: format!("{what}\n{}: {}", self.own.name, own.text),
            status: 3,
        }
    }
    fn encrypt(&self) -> Result<()> {
        let secret = self.hex("secretkey", "key")?;
        let id = self.hex("secretkeyid", "id")?;
        let password = self.newer("pwri_password").map(|own| {
            use std::os::unix::ffi::OsStrExt;
            Secret(own.as_bytes().to_vec())
        });
        let wrap = match self.newer("wrap").map(OsStr::to_string_lossy) {
            None => {
                let all = ["aes128-wrap", "aes192-wrap", "aes256-wrap", "des3-wrap"];
                let own = (!self.is_older()).then(|| self.own.last(&all)).flatten();
                own.and_then(Wrap::named)
            }
            Some(name) => match Wrap::named(&name) {
                Some(own) => Some(own),
                None if super::ciphers::is(&name) => {
                    return end(3, format!("{name} wraps no keys"));
                }
                None => {
                    let what = format!("Unknown option or cipher: {name}");
                    return Err(self.own.wrong(&what));
                }
            },
        };
        let mut pairs = self.pairs("recip")?;
        pairs.extend(self.own.rest.iter().map(|own| Pair {
            certificate: own,
            key: None,
            options: Vec::new(),
        }));
        if pairs.is_empty() && secret.is_none() && password.is_none() {
            bu_sys::eprintln!("No recipient(s) certificate(s) specified");
            return Err(self.own.usage());
        }
        if self.newer("originator").is_some() {
            return end(3, "A message cannot come from the key of a certificate");
        }
        let kind = self.kind(signed::DATA)?;
        let cipher = self.cipher()?.unwrap_or(Cipher::USUAL);
        if self.is_older() && matches!(cipher, Cipher::Counted(_)) {
            let why = fault("The older format has no such cipher");
            return Err(self.failed(why));
        }
        let mut all = Vec::new();
        for own in &pairs {
            let what = "recipient certificate file";
            let certificate = keys::certificate(Some(own.certificate), None, None, what);
            let mut manner = sealed::Manner::default();
            let mut options = own.options.iter();
            with(3, options.try_for_each(|own| manner.take(own)))?;
            all.push(For::Holder {
                certificate: with(2, certificate)?,
                keyid: self.is("keyid"),
                manner,
            });
        }
        if let Some(key) = secret {
            let Some(id) = id else {
                return end(2, "No secret key id");
            };
            all.push(For::Shared(key, id.0.clone()));
        }
        all.extend(password.map(For::Password));
        let text = self.text()?;
        let own = sealed::seal(text, &kind, cipher, wrap, &all, self.is_older());
        let own = own.map_err(|own| self.failed(own))?;
        self.put(&self.joined(&own), None)
    }
    fn decrypt(&self) -> Result<()> {
        let secret = self.hex("secretkey", "key")?;
        let id = self.hex("secretkeyid", "id")?;
        let phrase = self.newer("pwri_password");
        let own = self.own;
        let [certificate, key] = ["recip", "inkey"].map(|name| own.value(name));
        if certificate.is_none() && key.is_none() && secret.is_none() && phrase.is_none() {
            bu_sys::eprintln!("No recipient certificate or key specified");
            return Err(own.usage());
        }
        let password = self.password()?;
        let read = |path, what| keys::certificate(Some(path), None, password.as_ref(), what);
        let who = certificate.map(|path| with(2, read(path, "recipient certificate file")));
        let who = who.transpose()?;
        let key = key.or(certificate);
        let key = key.map(|path| self.private(path, password.as_ref()));
        let key = key.transpose()?;
        let sender = self.newer("originator");
        let sender = sender.map(|path| with(2, read(path, "originator certificate file")));
        let sender: Vec<_> = sender.transpose()?.into_iter().collect();
        let message = self.message()?;
        let whole = match self.dialect {
            Dialect::Cms => "Error decrypting CMS structure",
            Dialect::Smime => "Error decrypting PKCS#7 structure",
        };
        let stuck = |with: &str| match self.dialect {
            Dialect::Cms => end(4, format!("Error decrypting CMS using {with}")),
            Dialect::Smime => end(4, whole),
        };
        let kind = signed::kind(&message.raw).and_then(|(kind, own)| Envelope::read(kind, own?));
        let (all, sealed) = kind.map_or_else(
            || (Vec::new(), None),
            |own| (own.recipients, Some(own.sealed)),
        );
        // The key of the content, and whether a recipient was found that has none for this key.
        let mut found: Option<Secret> = None;
        let mut fits = false;
        if let Some(with) = &secret {
            found = all.iter().find_map(|own| match own {
                Recipient::Shared(name, how, own) => {
                    let named = id.as_ref().is_none_or(|own| own.0 == *name);
                    named.then(|| sealed::shared(*how, &with.0, own)).flatten()
                }
                _ => None,
            });
            if found.is_none() {
                return stuck("secret key");
            }
        }
        if let Some(key) = &key {
            for own in &all {
                let own = match (own, key) {
                    (Recipient::Transport(name, how, own), Private::Rsa(key)) => {
                        if who.as_ref().is_some_and(|raw| !name.is(raw)) {
                            continue;
                        }
                        fits = true;
                        sealed::transported(key, *how, own)
                    }
                    (Recipient::Agree(own), Private::Curve(..)) => {
                        let mut names = own.keys.iter();
                        if who
                            .as_ref()
                            .is_some_and(|raw| !names.any(|own| own.0.is(raw)))
                        {
                            continue;
                        }
                        fits = true;
                        sealed::agreed(own, key, who.as_deref(), &sender)
                    }
                    _ => continue,
                };
                // Each is tried, so that the time does not tell which one it was.
                found = found.or(own);
            }
            if !fits && found.is_none() {
                return stuck("private key");
            }
        }
        if let Some(password) = phrase {
            use std::os::unix::ffi::OsStrExt;
            let own = all.iter().find_map(|own| match own {
                Recipient::Password(derive, how, own) => {
                    sealed::by_password(*derive, *how, own, password.as_bytes())
                }
                _ => None,
            });
            match own {
                Some(own) => found = Some(own),
                None => return stuck("password"),
            }
        }
        let Some(sealed) = sealed else {
            return end(4, whole);
        };
        // A key that is not there and one that is wrong end in the same way after the same work.
        // Who sends many messages must not learn which it was (RFC 3218 section 2.3.2).
        let size = sealed.cipher().map_or(32, Cipher::key);
        let random = Secret(
            bu_cipher::random::<32>()
                .map_err(|_| make::no_random())?
                .to_vec(),
        );
        let good = found.filter(|own| own.0.len() == size);
        let key = good
            .as_ref()
            .map_or(&random.0[..size.min(32)], |own| &own.0);
        let text = sealed.open(key).map(Secret);
        match text.filter(|_| good.is_some()) {
            Some(own) => self.give(&own.0, whole),
            None => end(4, whole),
        }
    }
    fn encrypt_with_key(&self) -> Result<()> {
        let key = self.hex("secretkey", "key")?;
        let kind = self.kind(signed::DATA)?;
        let cipher = self.cipher()?.unwrap_or(Cipher::USUAL);
        let Some(key) = key else {
            return Err(self.failed(fault("No key is given")));
        };
        let own = sealed::encrypt(self.text()?, &kind, cipher, &key.0);
        let own = own.map_err(|own| self.failed(own))?;
        self.put(&self.joined(&own), None)
    }
    fn decrypt_with_key(&self) -> Result<()> {
        let key = self.hex("secretkey", "key")?;
        let message = self.message()?;
        let own = message
            .inside(sealed::ENCRYPTED)
            .and_then(Sealed::encrypted);
        let Some(own) = own else {
            return end(4, "cms: The message is not encrypted with a key alone");
        };
        let Some(key) = key else {
            return end(4, "cms: No key is given");
        };
        match own.open(&key.0).map(Secret) {
            Some(own) => self.give(&own.0, "cms: The content is no plain text"),
            None => end(4, "cms: The key is not that of the message"),
        }
    }

    fn digest_create(&self) -> Result<()> {
        if self.own.has("digest") {
            return end(2, "Cannot use -digest for non-signing operation");
        }
        let name = self.own.text("md").unwrap_or("sha1".into());
        let digest = match digests::named(&name) {
            Some(own) => own,
            None => {
                let name = format!("Unknown option or message digest: {name}");
                return Err(self.own.wrong(&name));
            }
        };
        let kind = self.kind(signed::DATA)?;
        let text = self.text()?;
        let version = if kind == signed::DATA { 0 } else { 2 };
        let own = sequence(&[
            &der::integer(&[version]),
            &with(3, signed::identifier(digest, false))?,
            &sequence(&[&value(6, &kind), &value(0xa0, &value(4, &text))]),
            &value(4, &digest.of(&[&text])),
        ]);
        self.put(&info(DIGESTED, &own), None)
    }
    fn digest_verify(&self) -> Result<()> {
        let message = self.message()?;
        let own = message.inside(DIGESTED).and_then(holding);
        let beside = match self.own.value("content") {
            None => None,
            Some(path) => {
                let name = path.to_string_lossy();
                let own = files::read_most(Some(path), LIMIT);
                Some(own.or_else(|_| end(2, format!("Can't read content file {name}")))?)
            }
        };
        let read = || {
            let (how, _, content, mut rest) = own?;
            let text = beside.as_deref().or(content)?;
            Some((signed::digest(how)?, text, rest.read(4)?))
        };
        let Some((digest, text, told)) = read() else {
            return end(4, "Verification failure\ncms: The message has no digest");
        };
        self.give(
            text,
            "Verification failure\ncms: The content is no plain text",
        )?;
        if digest.of(&[text]) != told {
            return end(
                4,
                "Verification failure\ncms: The content is not the one of the digest",
            );
        }
        bu_sys::eprintln!("Verification successful");
        Ok(())
    }
    fn compress(&self) -> Result<()> {
        let kind = self.kind(signed::DATA)?;
        let text = self.text()?;
        let mut small = Vec::new();
        let zlib = bu_flate::Format::Zlib;
        bu_flate::encode(&mut &text[..], &mut small, zlib, 6, None, 0)
            .map_err(|own| fault(own.to_string()))?;
        let own = sequence(&[
            &der::integer(&[0]),
            &sequence(&[&value(6, ZLIB)]),
            &sequence(&[&value(6, &kind), &value(0xa0, &value(4, &small))]),
        ]);
        self.put(&info(COMPRESSED, &own), None)
    }
    fn uncompress(&self) -> Result<()> {
        let message = self.message()?;
        let own = message.inside(COMPRESSED).and_then(holding);
        let text = match own {
            Some((how, _, Some(own), _)) if { how }.oid() == Some(ZLIB) => unpacked(own, LIMIT),
            _ => return end(4, "cms: The message is not compressed"),
        };
        match text {
            Some(own) => self.give(&own, "cms: The content is no plain text"),
            None => end(4, "cms: The compressed content is damaged or too large"),
        }
    }

    fn pk7out(&self) -> Result<()> {
        let message = self.message()?;
        let mut out = self.out()?;
        out.direct(&mime::block("PKCS7", &message.raw))?;
        out.close()
    }
    fn show(&self) -> Result<()> {
        let message = self.message()?;
        self.certificates(message.signed().as_ref())?;
        if self.own.has("print") {
            let (text, whole) = show::message(&message.raw, trust::look(self.own)?);
            let mut out = self.out()?;
            out.direct(&text)?;
            out.close()?;
            return match whole {
                true => Ok(()),
                false => end(4, "cms: The rest of the message is damaged"),
            };
        }
        match self.own.has("noout") {
            true => Ok(()),
            false => self.put(&message.raw, message.content.as_deref()),
        }
    }
}
/// What a stream of zlib holds, up to so many bytes.
fn unpacked(raw: &[u8], most: u64) -> Option<Vec<u8>> {
    struct Room(Vec<u8>, u64);
    impl std::io::Write for Room {
        fn write(&mut self, own: &[u8]) -> std::io::Result<usize> {
            if (self.0.len() + own.len()) as u64 > self.1 {
                return Err(std::io::ErrorKind::FileTooLarge.into());
            }
            self.0.extend(own);
            Ok(own.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut out = Room(Vec::new(), most);
    let mut raw = raw;
    let zlib = bu_flate::Format::Zlib;
    bu_flate::decode(&mut raw, &mut out, zlib, &mut Work::default()).ok()?;
    Some(out.0)
}
/// What a signer asks for, line by line.
fn asked(set: Option<&[u8]>) -> String {
    let own = set.and_then(|own| signed::attribute(own, signed::RECEIPT_REQUEST));
    let Some(own) = own.and_then(Request::read) else {
        return "  No Receipt Request\n".into();
    };
    let id = super::text::dump(own.id, 16, 4);
    let mut out = format!("  Signed Content ID:\n{id}  Receipts From");
    let names = |all: &[&[u8]]| -> String {
        let one = |own: &&[u8]| {
            let mut own = Der(own);
            let tag = own.peek()?;
            let raw = own.read(tag)?;
            let name = match tag {
                0x81 => "email",
                0x82 => "DNS",
                0x86 => "URI",
                _ => "other",
            };
            let raw = String::from_utf8_lossy(&bu_tls::printable(raw)).into_owned();
            Some(format!("    {name}:{raw}\n"))
        };
        all.iter().filter_map(one).collect()
    };
    out += &match &own.from {
        Ok(0) => ": All\n".to_string(),
        Ok(1) => ": First Tier\n".to_string(),
        Ok(own) => format!(" Unknown ({own})\n"),
        Err(all) => format!(" List:\n{}", names(all)),
    };
    out += &format!("  Receipts To:\n{}", names(&own.to));
    out
}

#[test]
fn compressed_content_has_an_end() {
    let mut small = Vec::new();
    let zlib = bu_flate::Format::Zlib;
    bu_flate::encode(&mut &[0; 5000][..], &mut small, zlib, 6, None, 0).unwrap();
    assert_eq!(unpacked(&small, 5000), Some(vec![0; 5000]));
    assert_eq!(unpacked(&small, 4999), None);
    assert_eq!(unpacked(&small[..small.len() - 1], 5000), None);
}
