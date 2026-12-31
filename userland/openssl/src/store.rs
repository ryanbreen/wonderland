//! `openssl storeutl` (openssl-storeutl(1ssl)): what a file or a folder has, whatever its form is.
use super::{
    args::{Any, Args, Asked, Flag, Rest, Row, SOURCES},
    digests, fail, fault,
    files::{self, Out},
    keys::{self, Public, Secret, Thing},
    names::{self, Strings},
    rehash::Hashed,
    text, Result,
};
use bu_cipher::pem;
use bu_tls::x509::{Listing, View};
use std::{
    ffi::{OsStr, OsString},
    fs::Metadata,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
};

const OPTIONS: &[Row] = &[
    ("certs", Flag, "only the certificates"),
    ("keys", Flag, "only the private keys"),
    ("crls", Flag, "only the lists of revoked certificates"),
    (
        "subject",
        Any("NAME"),
        "in a folder that rehash made: what has this name, such as /O=Example/CN=a",
    ),
    ("issuer", Any("NAME"), ""),
    ("serial", Any("NUMBER"), ""),
    ("fingerprint", Any("DIGITS"), ""),
    ("alias", Any("NAME"), ""),
    ("r", Flag, "read what a folder names too"),
    (
        "passin",
        Any("SOURCE"),
        "where the password of the keys comes from",
    ),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    ("text", Flag, "show each thing as text"),
    ("noout", Flag, "do not write the things themselves"),
];
/// More folders inside of each other than any that somebody made.
const DEEPEST: usize = 100;

pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[OPTIONS, SOURCES];
    let own = match Args::read("storeutl", tables, Rest::Digest, usize::MAX, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Show the certificates, keys, lists, and parameters of a file, or the \
                         names in a folder.";
            let shown = &[&OPTIONS[..4], &OPTIONS[8..], SOURCES];
            return super::help("storeutl [OPTION]... FILE", about, shown);
        }
    };
    digests::chosen(&own.others)?;
    let path = match &own.rest[..] {
        [] => return Err(own.wrong("Missing argument: URI")),
        [path] => path,
        [_, extra, ..] => {
            let extra = extra.to_string_lossy();
            return Err(own.wrong(&format!("Extra argument after URI: \"{extra}\"")));
        }
    };
    let several = |names: &[&str]| {
        own.given
            .iter()
            .filter(|own| names.contains(&own.0))
            .count()
    };
    if several(&["certs", "keys", "crls"]) > 1 {
        return fail("storeutl: only one search type can be given.");
    }
    let pair = [own.has("issuer"), own.has("serial")];
    let searches = several(&["subject", "fingerprint", "alias"]) + usize::from(pair != [false; 2]);
    if searches > 1 || several(&["issuer"]) > 1 || several(&["serial"]) > 1 {
        return fail("storeutl: criterion already given.");
    }
    if pair == [true, false] || pair == [false, true] {
        return fail("storeutl: both -issuer and -serial must be given.");
    }
    if searches > 0 && !own.has("subject") {
        return fail("storeutl: a file and a folder can be searched by -subject alone.");
    }
    let subject = match own.text("subject") {
        Some(own) => {
            let own = names::subject("storeutl", &own, true, Strings::Utf8)?;
            Some(names::hash(&own))
        }
        None => None,
    };
    let [password, _] = files::passwords(own.text("passin").as_deref(), None)?;
    let is_file = own.value("out").is_some_and(|own| own != "-");
    let mut show = Show {
        only: own.last(&["certs", "keys", "crls"]),
        subject,
        password,
        deep: own.has("r"),
        text: own.has("text"),
        plain: !own.has("noout"),
        out: Out::open("storeutl", own.value("out"))?,
        lines: is_file.then(Out::standard),
        around: Vec::new(),
        bad: 0,
    };
    let count = show.all(path)?;
    if count > 0 {
        show.out.line(format!("Total found: {count}"));
    }
    show.out.close()?;
    show.lines.map_or(Ok(()), Out::close)?;
    match show.bad {
        0 => Ok(()),
        bad => {
            let mut own = fault("");
            own.status = bad.min(255) as u8;
            Err(own)
        }
    }
}

/// The file that a name stands for, which can be a URI as in RFC 8089.
fn file(name: &OsStr) -> std::io::Result<(OsString, Metadata)> {
    let raw = name.as_bytes();
    if raw.len() > 5 && raw[..5].eq_ignore_ascii_case(b"file:") {
        let mut path = &raw[5..];
        if let Some(own) = path.strip_prefix(b"//") {
            let end = own.iter().position(|b| *b == b'/').unwrap_or(own.len());
            let host = &own[..end];
            // Another machine has other files.
            path = match host.is_empty() || host.eq_ignore_ascii_case(b"localhost") {
                true => &own[end..],
                false => b"",
            };
        }
        if path.starts_with(b"/") {
            let path = OsStr::from_bytes(path);
            return Ok((path.into(), std::fs::metadata(path)?));
        }
    }
    Ok((name.into(), std::fs::metadata(name)?))
}

struct Show {
    only: Option<&'static str>,
    /// The hash of the subject to look for.
    subject: Option<String>,
    password: Option<Secret>,
    deep: bool,
    text: bool,
    plain: bool,
    out: Out,
    /// Where the kinds go when the things go to a file.
    lines: Option<Out>,
    /// The folders around this one.
    around: Vec<(u64, u64)>,
    bad: usize,
}
impl Show {
    fn line(&mut self, text: &str) {
        let level = 2 * self.around.len();
        let out = self.lines.as_mut().unwrap_or(&mut self.out);
        out.line(format!("{:level$}{text}", ""));
    }
    fn failed(&mut self, text: &str) {
        bu_sys::eprintln!("storeutl: {text}");
        self.bad += 1;
    }
    /// Show what a name stands for, and count it.
    fn all(&mut self, name: &OsStr) -> Result<usize> {
        let shown = name.to_string_lossy();
        let unread = |e: &std::io::Error| {
            let why = bu_diag::file_error(e);
            format!("Couldn't open file or uri {shown}\nstoreutl: {why}")
        };
        let (path, about) = match file(name) {
            Ok(own) => own,
            Err(e) if self.around.is_empty() => return fail(unread(&e)),
            Err(e) => {
                self.failed(&unread(&e));
                return Ok(0);
            }
        };
        if about.is_dir() {
            return match std::fs::read_dir(&path) {
                Ok(own) => self.folder(name, own, (about.dev(), about.ino())),
                Err(e) => {
                    self.failed(&unread(&e));
                    Ok(0)
                }
            };
        }
        if !self.around.is_empty() && !about.is_file() {
            self.failed(&format!("{shown} is no file"));
            return Ok(0);
        }
        if self.around.is_empty() && self.subject.is_some() {
            return fail(format!("storeutl: {shown} is no folder to search"));
        }
        let raw = match files::read(Some(&path)) {
            Ok(own) => Secret(own),
            Err(e) => {
                self.failed(&unread(&e));
                return Ok(0);
            }
        };
        let things = keys::things(&raw.0, name, self.password.as_ref());
        let (things, shut) = match things {
            Ok(own) => own,
            Err(own) => {
                bu_sys::eprintln!("{}", own.text);
                (Vec::new(), 1)
            }
        };
        if shut > 0 {
            bu_sys::eprintln!("storeutl: {shut} of the keys and packages in {shown} did not open");
            self.bad += shut;
        }
        let mut count = 0;
        for own in &things {
            let fits = match own {
                Thing::Certificate(_) => self.only.is_none_or(|own| own == "certs"),
                Thing::List(_) => self.only.is_none_or(|own| own == "crls"),
                Thing::Private(_) => self.only.is_none_or(|own| own == "keys"),
                Thing::Public(_) | Thing::Parameters(_) => self.only.is_none(),
            };
            if fits {
                self.thing(count, own)?;
                count += 1;
            }
        }
        Ok(count)
    }
    fn folder(
        &mut self,
        name: &OsStr,
        entries: std::fs::ReadDir,
        own: (u64, u64),
    ) -> Result<usize> {
        if self.around.contains(&own) || self.around.len() == DEEPEST {
            let shown = name.to_string_lossy();
            self.failed(&format!("{shown} is a folder around itself, or too deep"));
            return Ok(0);
        }
        let fits = |name: &OsString| match &self.subject {
            Some(hash) => Hashed::read(name).is_some_and(|own| {
                own.hash == *hash
                    && match self.only {
                        Some("certs") => !own.is_list,
                        Some("crls") => own.is_list,
                        only => only.is_none(),
                    }
            }),
            None => true,
        };
        let all = entries.flatten().map(|own| own.file_name());
        let mut all: Vec<_> = all.filter(fits).collect();
        all.sort();
        for (at, file) in all.iter().enumerate() {
            let mut whole = name.to_owned();
            if !whole.as_bytes().ends_with(b"/") {
                whole.push("/");
            }
            whole.push(file);
            self.line(&format!("{at}: Name: {}", whole.to_string_lossy()));
            if self.deep {
                self.around.push(own);
                let count = self.all(&whole);
                let level = 2 * self.around.len();
                self.around.pop();
                let count = count?;
                self.out.line(format!("{:level$}Total found: {count}", ""));
            }
        }
        Ok(all.len())
    }
    fn thing(&mut self, at: usize, own: &Thing) -> Result<()> {
        let kind = match own {
            Thing::Certificate(_) => "Certificate",
            Thing::List(_) => "CRL",
            Thing::Private(_) => "Pkey",
            Thing::Public(_) => "Public key",
            Thing::Parameters(_) => "Parameters",
        };
        self.line(&format!("{at}: {kind}"));
        let out = &mut self.out;
        if self.text {
            match own {
                Thing::Certificate(raw) => {
                    let own = View::read(raw);
                    let own = own.map(|own| text::certificate(&own, text::Parts::default(), None));
                    out.add(own.unwrap_or_default());
                }
                Thing::List(raw) => {
                    let own = Listing::read(raw).map(|own| text::listing(&own, names::USUAL));
                    out.add(own.unwrap_or_default());
                }
                Thing::Private(key) => out.secret(&keys::text(key, false)?.0),
                Thing::Public(raw) => {
                    out.add(Public::read(raw).map_or(String::new(), |own| own.text()));
                }
                Thing::Parameters(own) => out.add(own.text()),
            }
        }
        if self.plain {
            match own {
                Thing::Certificate(raw) => out.add(pem::encode("CERTIFICATE", raw)),
                Thing::List(raw) => out.add(pem::encode("X509 CRL", raw)),
                Thing::Private(key) => out.secret(&keys::Save::default().bytes(key)?.0),
                Thing::Public(raw) => out.add(pem::encode("PUBLIC KEY", raw)),
                Thing::Parameters(own) => own.put(out, false),
            }
        }
        Ok(())
    }
}
