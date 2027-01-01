//! `openssl rehash` (openssl-rehash(1ssl)): links by which programs find the certificates and lists
//! of a folder.
use super::{
    args::{Args, Asked, Flag, Rest, Row, SOURCES},
    fault,
    files::{self, Out},
    names, trust, Result,
};
use bu_cipher::pem;
use bu_tls::x509::{Listing, View};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

const OPTIONS: &[Row] = &[
    ("h", Flag, "show this help"),
    (
        "old",
        Flag,
        "make the names that versions before 1.0.0 look for",
    ),
    ("compat", Flag, "make both kinds of names"),
    ("n", Flag, "leave the links that are there"),
    ("v", Flag, "show each link that is made or removed"),
];

/// A name such as 1b6946b1.0 for a certificate, or 1b6946b1.r0 for a list.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hashed {
    pub hash: String,
    pub is_list: bool,
    number: u32,
}
impl Hashed {
    pub fn read(name: &OsStr) -> Option<Self> {
        let (hash, rest) = name.to_str()?.split_once('.')?;
        let number = rest.strip_prefix('r');
        let digits = number.unwrap_or(rest);
        let good = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
        let fits =
            hash.len() == 8 && hash.bytes().all(good) && digits.bytes().all(|b| b.is_ascii_digit());
        let own = Self {
            hash: hash.into(),
            is_list: number.is_some(),
            number: digits.parse().ok()?,
        };
        fits.then_some(own)
    }
    fn name(&self) -> String {
        let letter = if self.is_list { "r" } else { "" };
        format!("{}.{letter}{}", self.hash, self.number)
    }
}

struct How {
    newer: bool,
    older: bool,
    keeps: bool,
    loud: bool,
}
pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[OPTIONS, SOURCES];
    let own = match Args::read("rehash", tables, Rest::None, usize::MAX, args)? {
        Asked::Run(own) if !own.has("h") => own,
        _ => {
            let about = "Name each certificate and each list of revoked ones in a folder by the \
                         hash of its\\nsubject or issuer, with a link. The files are those that end \
                         with .pem, .crt, .cer, or\\n.crl.";
            let about = about.replace("\\n", "\n");
            return super::help("rehash [OPTION]... [FOLDER]...", &about, tables);
        }
    };
    let kind = own.last(&["old", "compat"]);
    let how = How {
        newer: kind != Some("old"),
        older: kind.is_some(),
        keeps: own.has("n"),
        loud: own.has("v"),
    };
    let mut all = own.rest.clone();
    if all.is_empty() {
        all = match std::env::var_os("SSL_CERT_DIR") {
            Some(own) => {
                let parts = own.as_bytes().split(|b| *b == b':');
                let parts = parts.filter(|own| !own.is_empty());
                parts.map(|own| OsStr::from_bytes(own).into()).collect()
            }
            None => vec!["/etc/ssl/certs".into()],
        };
    }
    let mut out = Out::standard();
    let mut bad = 0;
    for path in &all {
        bad += folder(Path::new(path), &how, &mut out);
    }
    out.close()?;
    match bad {
        0 => Ok(()),
        bad => {
            let mut own = fault("");
            own.status = bad.min(255) as u8;
            Err(own)
        }
    }
}

/// What a file is for: the hash of its name, whether it is a list, and all of it.
struct Found {
    hashes: Vec<String>,
    is_list: bool,
    raw: Vec<u8>,
}
enum Unfit {
    Unread,
    Key,
    Other,
}
fn examine(path: &Path, how: &How) -> std::result::Result<Found, Unfit> {
    let about = std::fs::metadata(path).map_err(|_| Unfit::Unread)?;
    // Anything else could have no end.
    if !about.is_file() {
        return Err(Unfit::Other);
    }
    let text = files::read(Some(path.as_os_str())).map_err(|_| Unfit::Unread)?;
    let mut all = Vec::new();
    let mut is_key = false;
    for (label, body) in pem::texts(&text) {
        is_key |= label.ends_with(b"PRIVATE KEY");
        let is_list = label == b"X509 CRL";
        let known: [&[u8]; 3] = [b"CERTIFICATE", b"X509 CERTIFICATE", b"TRUSTED CERTIFICATE"];
        if !is_list && !known.contains(&label) {
            continue;
        }
        let Some(raw) = pem::inside(body) else {
            continue;
        };
        let name = match is_list {
            true => Listing::read(&raw).map(|own| own.issuer.to_vec()),
            false => trust::told(&raw)
                .and_then(|own| View::read(own.0))
                .map(|own| own.subject.to_vec()),
        };
        // Whatever the file says about its use, it is the same certificate.
        let raw = match is_list {
            true => raw,
            false => trust::told(&raw).map_or(Vec::new(), |own| own.0.to_vec()),
        };
        all.extend(name.map(|name| (name, is_list, raw)));
    }
    match (all.pop(), all.is_empty()) {
        (Some((name, is_list, raw)), true) => {
            let mut hashes = Vec::new();
            if how.newer {
                hashes.push(names::hash(&name));
            }
            if how.older {
                hashes.push(names::older_hash(&name));
            }
            Ok(Found {
                hashes,
                is_list,
                raw,
            })
        }
        (None, _) if is_key => Err(Unfit::Key),
        _ => Err(Unfit::Other),
    }
}
/// Make the links of one folder. The number of its errors comes back.
fn folder(path: &Path, how: &How, out: &mut Out) -> usize {
    let shown = path.to_string_lossy();
    // 2 asks about writing, and 1 about the files inside.
    if bu_sys::check_access(path.as_os_str().as_bytes(), 2 | 1).is_err() {
        bu_sys::eprintln!("Skipping {shown}, can't write");
        return 1;
    }
    let mut all: Vec<OsString> = match std::fs::read_dir(path) {
        Ok(own) => own.flatten().map(|own| own.file_name()).collect(),
        Err(e) => {
            let why = bu_diag::file_error(&e);
            bu_sys::eprintln!("rehash: error: skipping {shown}, {why}");
            return 1;
        }
    };
    all.sort();
    let mut bad = 0;
    // The links with such names, and the names that something else has.
    let (mut links, mut taken) = (BTreeMap::new(), BTreeSet::new());
    let mut wanted: BTreeMap<(String, bool), Vec<(&OsStr, Vec<u8>)>> = BTreeMap::new();
    for name in &all {
        let whole = path.join(name);
        if let Some(own) = Hashed::read(name) {
            match std::fs::read_link(&whole) {
                Ok(target) => {
                    links.insert(own, target);
                }
                Err(_) => {
                    taken.insert(own);
                }
            }
            continue;
        }
        let end = name.as_bytes().rsplit(|b| *b == b'.').next();
        let end = end.unwrap_or_default().to_ascii_lowercase();
        let known: [&[u8]; 4] = [b"pem", b"crt", b"cer", b"crl"];
        if !known.contains(&&end[..]) || !name.as_bytes().contains(&b'.') {
            continue;
        }
        let shown = name.to_string_lossy();
        let found = match examine(&whole, how) {
            Ok(own) => own,
            Err(Unfit::Unread) => {
                bu_sys::eprintln!("rehash: error: skipping {shown}, cannot open file");
                bad += 1;
                continue;
            }
            Err(Unfit::Key) => {
                bu_sys::eprintln!(
                    "rehash: error: skipping {shown}, it has a private key and no certificate"
                );
                bad += 1;
                continue;
            }
            Err(Unfit::Other) => {
                bu_sys::eprintln!(
                    "rehash: warning: skipping {shown}, it does not contain exactly one \
                     certificate or CRL"
                );
                continue;
            }
        };
        for hash in found.hashes {
            let own = wanted.entry((hash, found.is_list)).or_default();
            if own.iter().any(|own| own.1 == found.raw) {
                let what = if found.is_list { "CRL" } else { "certificate" };
                bu_sys::eprintln!("rehash: warning: skipping duplicate {what} in {shown}");
                continue;
            }
            own.push((name, found.raw.clone()));
        }
    }
    if how.loud {
        out.line(format!("Doing {shown}"));
    }
    let mut made = BTreeSet::new();
    for ((hash, is_list), files) in wanted {
        let kept = links
            .iter()
            .filter(|(own, _)| how.keeps && own.hash == hash && own.is_list == is_list);
        let kept: Vec<_> = kept.collect();
        taken.extend(kept.iter().map(|own| own.0.clone()));
        let mut number = 0;
        for (file, _) in files {
            let mut own = Hashed {
                hash: hash.clone(),
                is_list,
                number,
            };
            // One that is there already keeps its number.
            if let Some((had, _)) = kept.iter().find(|own| own.1.as_os_str() == file) {
                own.number = had.number;
            } else {
                while taken.contains(&own) {
                    own.number += 1;
                }
                number = own.number + 1;
            }
            let (name, target) = (own.name(), Path::new(file));
            let shown = file.to_string_lossy();
            if links.get(&own).is_none_or(|had| had != target) {
                if let Err(e) = link(path, target, &name) {
                    let why = bu_diag::file_error(&e);
                    bu_sys::eprintln!("rehash: Can't symlink {shown}, {why}");
                    bad += 1;
                    continue;
                }
            }
            if how.loud {
                out.line(format!("link {shown} -> {name}"));
            }
            made.insert(own);
        }
    }
    // The old ones go last, so that whoever looks meanwhile finds each certificate.
    for own in links.keys().filter(|own| !how.keeps && !made.contains(own)) {
        let name = own.name();
        // A name with zeros in front of its number is not the one that is written here. A file with
        // such a name stays, since it is no link.
        let all = all.iter().filter(|had| {
            Hashed::read(had).as_ref() == Some(own) && path.join(had).read_link().is_ok()
        });
        for had in all {
            if let Err(e) = std::fs::remove_file(path.join(had)) {
                let why = bu_diag::file_error(&e);
                bu_sys::eprintln!("rehash: Can't unlink {shown}/{name}, {why}");
                bad += 1;
            } else if how.loud {
                out.line(format!("unlink {}", had.to_string_lossy()));
            }
        }
    }
    bad
}
/// Make a link beside its place, and move it there.
fn link(path: &Path, target: &Path, name: &str) -> std::io::Result<()> {
    let mut aside = PathBuf::new();
    for turn in 0..100 {
        let own = format!(".{name}.{}.{turn}", std::process::id()).into_bytes();
        aside = path.join(OsString::from_vec(own));
        match std::os::unix::fs::symlink(target, &aside) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            own => own?,
        }
        break;
    }
    std::fs::rename(&aside, path.join(name)).inspect_err(|_| {
        let _ = std::fs::remove_file(&aside);
    })
}

#[test]
fn names_of_links() {
    for (name, own) in [
        ("1b6946b1.0", Some(false)),
        ("1b6946b1.r12", Some(true)),
        ("1B6946B1.0", None),
        ("1b6946b1.R0", None),
        ("1b6946b1.", None),
        ("1b6946b1.r", None),
        ("1b6946b1.1a", None),
        ("1b6946b1.+1", None),
        ("1b6946b.0", None),
    ] {
        let read = Hashed::read(OsStr::new(name));
        assert_eq!(read.as_ref().map(|own| own.is_list), own, "{name}");
        assert!(read.is_none_or(|own| own.name() == name));
    }
}
