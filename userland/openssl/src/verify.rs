//! `openssl verify` (openssl-verify(1ssl)): whether someone who is trusted vouches for a
//! certificate.
use super::{
    args::{Any, Args, Asked, Flag, Missing, Rest, Row, SOURCES},
    files::Out,
    keys, make,
    names::Look,
    trust::{self, Trust},
    Fault, Result,
};
use bu_tls::x509::explain;
use std::ffi::{OsStr, OsString};

const OPTIONS: &[Row] = &[
    (
        "trusted",
        Any("FILE"),
        "trust the certificates of this file and no others",
    ),
    (
        "untrusted",
        Any("FILE"),
        "certificates that can stand between, but need a voucher",
    ),
    ("CRLfile", Any("FILE"), "lists of revoked certificates"),
    (
        "show_chain",
        Flag,
        "show the way to the trusted certificate",
    ),
    (
        "verbose",
        Flag,
        "nothing more, since all that is wrong is always told",
    ),
    ("nameopt", Any("LIST"), "how names are shown"),
    ("crl_download", Missing, ""),
    (
        "vfyopt",
        Any("NAME:VALUE"),
        "distid or hexdistid, which changes nothing: certificates name no such identifier",
    ),
];

pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[OPTIONS, trust::STORES, trust::LOOKS, SOURCES];
    let own = match Args::read("verify", tables, Rest::None, usize::MAX, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Tell whether someone who is trusted vouches for each certificate.";
            return super::help("verify [OPTION]... [FILE]...", about, tables);
        }
    };
    let look = trust::look(&own)?;
    make::named_signer(&own.all("vfyopt")).map_err(|own| Fault { status: 2, ..own })?;
    let [trusted, others, lists] = ["trusted", "untrusted", "CRLfile"].map(|name| own.all(name));
    let trust = Trust::read(&own, &trusted, &others, &lists)?;
    let mut good = true;
    let files: Vec<Option<&OsStr>> = match own.rest.is_empty() {
        true => vec![None],
        false => {
            let own = own.rest.iter().map(|own| Some(own.as_os_str()));
            own.map(|own| own.filter(|own| *own != "-")).collect()
        }
    };
    for path in files {
        match one(path, &trust, look, own.has("show_chain")) {
            Ok(own) => good &= own,
            Err(own) => {
                bu_sys::eprintln!("{}", own.text);
                good = false;
            }
        }
    }
    match good {
        true => Ok(()),
        false => Err(Fault {
            text: String::new(),
            status: 2,
        }),
    }
}
/// These are said and do not end the examination.
const GOES_ON: [u8; 2] = [10, 18];
fn one(path: Option<&OsStr>, trust: &Trust, look: Look, shows: bool) -> Result<bool> {
    let raw = keys::certificate(path, None, None, "certificate file")?;
    let name = path.map_or("stdin".into(), |own| own.to_string_lossy().into_owned());
    let Some(answer) = trust.examine(&raw) else {
        return super::fail(format!("error {name}: verification failed"));
    };
    let mut good = true;
    for (code, at) in answer.events.iter().filter(|own| own.0 != 0) {
        good = false;
        // One that is missing behind the last one is told with the last one.
        let own = answer.chain.get(*at).or(answer.chain.last());
        let mut line = own
            .map(|own| trust::holder(&own.0, look))
            .unwrap_or_default();
        line.extend(format!("\nerror {code} at {at} depth lookup: {}", explain(*code)).bytes());
        bu_sys::eprintln!("{}", String::from_utf8_lossy(&line));
        if !GOES_ON.contains(code) {
            break;
        }
    }
    if !good {
        return super::fail(format!("error {name}: verification failed"));
    }
    let mut out = Out::standard();
    out.line(format!("{name}: OK"));
    if shows {
        out.line("Chain:");
        for (at, (raw, trusted)) in answer.chain.iter().enumerate() {
            out.add(format!("depth={at}: "));
            out.add(trust::holder(raw, look));
            out.line(if *trusted { "" } else { " (untrusted)" });
        }
    }
    out.close()?;
    Ok(true)
}
