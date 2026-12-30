//! `openssl crl` (openssl-crl(1ssl)): lists of revoked certificates, shown and checked.
use super::{
    args::{Any, Args, Asked, Flag, Form, Format, Missing, Rest, Row, SOURCES},
    digests, fail,
    files::Out,
    keys, names, text, trust, Result,
};
use bu_tls::x509::{Listing, View};
use std::ffi::{OsStr, OsString};

const OPTIONS: &[Row] = &[
    (
        "in",
        Any("FILE"),
        "read the list from this file, and not from standard input",
    ),
    (
        "inform",
        Form,
        "the format of that: PEM or DER; any of them without this",
    ),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    ("outform", Form, "the format to write: PEM or DER"),
    ("noout", Flag, "do not write the list"),
    ("text", Flag, "show the list as text"),
    ("issuer", Flag, "show who made it"),
    ("lastupdate", Flag, "show when it was made"),
    ("nextupdate", Flag, "show when the next one is due"),
    ("crlnumber", Flag, "show its number"),
    (
        "hash",
        Flag,
        "show the hash of the issuer, by which a folder names its files",
    ),
    ("hash_old", Flag, "show the hash that version 0.9.8 had"),
    (
        "fingerprint",
        Flag,
        "show its digest, which is SHA-1 unless an option names another one",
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
    (
        "verify",
        Flag,
        "check who signed it, as an option for authorities does too",
    ),
    ("gendelta", Missing, ""),
    ("key", Missing, ""),
    ("keyform", Missing, ""),
    ("badsig", Missing, ""),
];
const LIST: &[&[u8]] = &[b"X509 CRL"];
/// The lists in a file, which is read to the end only for all of them.
pub fn lists(
    path: Option<&OsStr>,
    form: Option<Format>,
    what: &str,
    all: bool,
) -> Result<Vec<Vec<u8>>> {
    let raw = match all {
        true => keys::load(path, what)?,
        false => keys::load_first(path, form, LIST, |own| Listing::read(own).is_some(), what)?,
    };
    let mut own = keys::blocks(&raw.0, form, LIST);
    own.retain(|own| Listing::read(own).is_some());
    match own.is_empty() {
        true => fail(format!("Could not find {what} from {}", keys::shown(path))),
        false => Ok(own),
    }
}

pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[OPTIONS, trust::STORES, SOURCES];
    let own = match Args::read("crl", tables, Rest::Digest, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Show or check a list of revoked certificates. The name of a digest, such \
                         as\n-sha256, chooses that of -fingerprint.";
            return super::help("crl [OPTION]...", about, tables);
        }
    };
    let look = trust::look(&own)?;
    let iso = match own.text("dateopt").as_deref() {
        None | Some("rfc_822") => false,
        Some("iso_8601") => true,
        Some(text) => return fail(format!("Invalid date format: {text}")),
    };
    let digest = digests::chosen(&own.others)?.unwrap_or(digests::SHA1);
    let raw = lists(own.value("in"), own.told_form("inform"), "CRL", false)?.swap_remove(0);
    let Some(list) = Listing::read(&raw) else {
        return fail("");
    };
    if ["verify", "CAfile", "CApath", "CAstore"]
        .iter()
        .any(|option| own.has(option))
    {
        check(&list, &trust::stores(&own)?)?;
    }
    let mut out = Out::open("", own.value("out"))?;
    let time = |raw: Option<&[u8]>| raw.map_or("NONE".into(), |raw| text::time(raw, iso));
    for (option, _) in &own.given {
        match *option {
            "issuer" => out.line(look.titled("issuer=", list.issuer, 0)),
            "lastupdate" => out.line(format!("lastUpdate={}", time(Some(list.from)))),
            "nextupdate" => out.line(format!("nextUpdate={}", time(list.until))),
            "crlnumber" => {
                let own = list.extensions.iter().find(|own| own.oid == [85, 29, 20]);
                let own = own.and_then(|own| bu_cipher::der::Der(own.value).read(2));
                out.line(match own {
                    Some(own) => {
                        let (negative, own) = bu_tls::x509::integer(own);
                        let sign = if negative { "-" } else { "" };
                        format!("crlNumber={sign}0x{}", text::capitals(&own, ""))
                    }
                    None => "crlNumber=<NONE>".into(),
                });
            }
            "hash" => out.line(format!("issuer name hash={}", names::hash(list.issuer))),
            "hash_old" => {
                out.line(format!(
                    "issuer name old hash={}",
                    names::older_hash(list.issuer)
                ));
            }
            "fingerprint" => {
                let own = text::capitals(&digest.of(&[&raw]), ":");
                out.line(format!("{} Fingerprint={own}", digest.shown));
            }
            _ => {}
        }
    }
    if own.has("text") {
        out.add(text::listing(&list, look));
    }
    if !own.has("noout") {
        let der = match own.form("outform") {
            Format::Pem => false,
            Format::Der => true,
            _ => return fail("bad output format specified for outfile"),
        };
        keys::put(&mut out, der, "X509 CRL", &raw);
    }
    out.close()
}
/// Whether an authority with the name of the issuer signed it.
fn check(list: &Listing, trusted: &[Vec<u8>]) -> Result<()> {
    let views = trusted.iter().filter_map(|raw| View::read(raw));
    let named: Vec<_> = views.filter(|own| own.subject == list.issuer).collect();
    if named.is_empty() {
        return fail("Error getting CRL issuer certificate");
    }
    // Of two with one name, either can be the one.
    match named
        .iter()
        .any(|own| list.signed.made_by(own.info) == Some(true))
    {
        true => {
            bu_sys::eprintln!("verify OK");
            Ok(())
        }
        false => fail("verify failure"),
    }
}
