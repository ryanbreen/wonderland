//! Whom to trust, and what to look at in a certificate: the options that `openssl verify`,
//! `s_client`, and `s_server` have in common (openssl-verification-options(1ssl)).
use super::{
    args::{Any, Args, Flag, Missing, Number, Row},
    fail, fault, files, keys, make,
    names::Look,
    Fault, Result,
};
use bu_cipher::{der::Der, pem};
use bu_tls::{
    x509::{self, Lists, Purpose, Question, View},
    Revocations,
};
use std::{ffi::OsStr, net::IpAddr, path::Path};

/// Whose word counts.
pub const STORES: &[Row] = &[
    ("CAfile", Any("FILE"), "trust the certificates of this file"),
    (
        "no-CAfile",
        Flag,
        "do not trust the certificates of the system's file",
    ),
    (
        "CApath",
        Any("DIR"),
        "trust those of this directory, whose names are hashes",
    ),
    (
        "no-CApath",
        Flag,
        "do not trust the certificates of the system's directory",
    ),
    (
        "CAstore",
        Any("FILE"),
        "trust the certificates of this file or directory",
    ),
    (
        "no-CAstore",
        Flag,
        "do not trust the certificates of the system's store",
    ),
];
/// What is looked at.
pub const LOOKS: &[Row] = &[
    (
        "attime",
        Number,
        "judge the dates at this time, in seconds since 1970",
    ),
    ("no_check_time", Flag, "do not look at the dates"),
    (
        "purpose",
        Any("WORD"),
        "what the certificate has to be for, such as sslserver",
    ),
    (
        "verify_hostname",
        Any("HOST"),
        "the host that the certificate has to name",
    ),
    (
        "verify_ip",
        Any("ADDRESS"),
        "the address that the certificate has to name",
    ),
    (
        "verify_email",
        Any("ADDRESS"),
        "the address for mail that it has to name",
    ),
    (
        "verify_depth",
        Number,
        "how many authorities may stand between the two ends",
    ),
    (
        "auth_level",
        Number,
        "how strong keys and signatures have to be, from 0 to 5",
    ),
    (
        "partial_chain",
        Flag,
        "any trusted certificate ends the chain",
    ),
    (
        "trusted_first",
        Flag,
        "look for issuers among the trusted ones first, as always",
    ),
    (
        "no_alt_chains",
        Flag,
        "nothing, since no other chain is tried",
    ),
    (
        "ignore_critical",
        Flag,
        "pass over critical extensions that are not known",
    ),
    (
        "crl_check",
        Flag,
        "look for the certificate in a list of revoked ones",
    ),
    (
        "crl_check_all",
        Flag,
        "do so for each certificate of the chain",
    ),
    (
        "issuer_checks",
        Flag,
        "nothing, since issuers are always checked",
    ),
    (
        "check_ss_sig",
        Flag,
        "look at the signature of a certificate that vouches for itself too",
    ),
    ("x509_strict", Missing, ""),
    ("allow_proxy_certs", Missing, ""),
    ("explicit_policy", Missing, ""),
    ("extended_crl", Missing, ""),
    ("inhibit_any", Missing, ""),
    ("inhibit_map", Missing, ""),
    ("policy", Missing, ""),
    ("policy_check", Missing, ""),
    ("policy_print", Missing, ""),
    ("suiteB_128", Missing, ""),
    ("suiteB_128_only", Missing, ""),
    ("suiteB_192", Missing, ""),
    ("use_deltas", Missing, ""),
    ("verify_name", Missing, ""),
];

/// A certificate, and what it is trusted for and not for, if anything behind it says so.
pub fn told(raw: &[u8]) -> Option<(&[u8], [Vec<&[u8]>; 2])> {
    let mut own = Der(raw);
    let (certificate, _) = own.element(48)?;
    let mut uses = [Vec::new(), Vec::new()];
    if own.peek().is_some() {
        let mut more = own.seq()?;
        for (tag, uses) in [0x30, 0xa0].into_iter().zip(&mut uses) {
            if more.peek() == Some(tag) {
                let mut list = Der(more.read(tag)?);
                while list.peek().is_some() {
                    uses.push(list.oid()?);
                }
            }
        }
    }
    own.end()?;
    View::read(certificate)?;
    Some((certificate, uses))
}
/// The roots of -CAfile that the file itself trusts for this use.
pub fn roots_for(own: &Args, wanted: &[u8]) -> Vec<Vec<u8>> {
    let raw = own.value("CAfile").map(|path| files::read(Some(path)));
    let raw = raw.and_then(std::io::Result::ok).unwrap_or_default();
    let all = keys::blocks(&raw, None, &[b"TRUSTED CERTIFICATE"]);
    let fits = all.iter().filter_map(|raw| told(raw));
    let fits = fits.filter(|(_, [good, bad])| good.contains(&wanted) && !bad.contains(&wanted));
    fits.map(|own| own.0.to_vec()).collect()
}
/// The certificates of a file, for messages that name no more than the file. One that the file
/// trusts for some uses alone counts for the command `ocsp`, if that is one of them.
fn anchors(path: &OsStr, name: &str) -> Result<Vec<Vec<u8>>> {
    let raw = files::read(Some(path)).unwrap_or_default();
    let own = keys::blocks(
        &raw,
        None,
        &[b"CERTIFICATE", b"X509 CERTIFICATE", b"TRUSTED CERTIFICATE"],
    );
    let counts = |[good, bad]: &[Vec<&[u8]>; 2]| {
        let can = name == "ocsp" && good.contains(&super::ocsp::SIGNING);
        bad.is_empty() && (good.is_empty() || can)
    };
    // A file with one that cannot be read gives none at all.
    let own: Option<Vec<_>> = own.iter().map(|raw| told(raw)).collect();
    let own = own.filter(|_| raw.first() == Some(&48) || pem::is_whole(&raw));
    let own = own.unwrap_or_default().into_iter();
    let own = own.filter(|own| counts(&own.1));
    let own: Vec<_> = own.map(|own| own.0.to_vec()).collect();
    match own.is_empty() {
        true => fail(format!("Error loading file {}", path.to_string_lossy())),
        false => Ok(own),
    }
}
/// The files of a directory whose names are hashes with these letters behind the period, which
/// is how c_rehash(1ssl) names them: none for certificates, and r for lists of revoked ones.
fn hashed(path: &Path, letters: &str) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let fits = name
            .to_str()
            .and_then(|own| own.split_once('.'))
            .is_some_and(|(hash, own)| {
                let own = own.strip_prefix(letters);
                hash.len() == 8
                    && hash.bytes().all(|b| b.is_ascii_hexdigit())
                    && own.is_some_and(|own| {
                        !own.is_empty() && own.bytes().all(|b| b.is_ascii_digit())
                    })
            });
        if !fits {
            continue;
        }
        let raw = files::read(Some(entry.path().as_os_str())).unwrap_or_default();
        out.extend(keys::blocks(&raw, None, &[b"CERTIFICATE", b"X509 CRL"]));
    }
    out
}

/// What the options add up to.
pub struct Trust {
    pub trusted: Vec<Vec<u8>>,
    pub others: Vec<Vec<u8>>,
    revoked: Option<Revocations>,
    /// The lists that this has.
    raws: Vec<Vec<u8>>,
    lists: Lists,
    now: Option<i64>,
    pub partial: bool,
    whole: bool,
    pub depth: Option<usize>,
    pub level: usize,
    pub purpose: Option<Purpose>,
    lenient: bool,
    hosts: Vec<Vec<u8>>,
    mail: Option<Vec<u8>>,
    address: Option<IpAddr>,
}
/// The files that the values of an option name.
type Paths<'a> = [std::borrow::Cow<'a, str>];
impl Trust {
    /// `trusted` are files that count alone, `others` those with certificates that may stand
    /// between, and `lists` those with lists of revoked ones.
    pub fn read(own: &Args, trusted: &Paths, others: &Paths, lists: &Paths) -> Result<Self> {
        let mut more = Vec::new();
        for path in others {
            let path = Some(OsStr::new(&path[..]));
            more.extend(keys::certificates(
                path,
                None,
                None,
                "untrusted certificates",
            )?);
        }
        let mut raws = Vec::new();
        for path in lists {
            let own = super::crl::lists(Some(OsStr::new(&path[..])), None, "CRLs", true)?;
            raws.extend(own);
        }
        let mut all = Vec::new();
        for path in trusted {
            let path = Some(OsStr::new(&path[..]));
            all.extend(keys::certificates(
                path,
                None,
                None,
                "trusted certificates",
            )?);
        }
        if trusted.is_empty() {
            all = stores(own)?;
        }
        let looks = own.has("crl_check") || own.has("crl_check_all");
        if let Some(path) = own.value("CApath").filter(|_| looks) {
            raws.extend(hashed(path.as_ref(), "r"));
        }
        Self::over(own, all, more, raws)
    }
    /// The same over certificates and lists that were read already.
    pub fn over(
        own: &Args,
        trusted: Vec<Vec<u8>>,
        others: Vec<Vec<u8>>,
        raws: Vec<Vec<u8>>,
    ) -> Result<Self> {
        let wrong = |what: &str, value: &str| -> Fault {
            fault(format!("{}: Invalid {what} {value}", own.name))
        };
        let purpose = match own.text("purpose") {
            None => None,
            Some(word) => {
                let found = Purpose::ALL.iter().find(|own| own.1 == word);
                Some(found.ok_or_else(|| wrong("purpose", &word))?.0)
            }
        };
        let address = match own.text("verify_ip") {
            None => None,
            Some(text) => Some(text.parse().map_err(|_| wrong("IP address", &text))?),
        };
        let number = |option| own.number(option).and_then(|own| usize::try_from(own).ok());
        Ok(Self {
            trusted,
            others,
            revoked: Revocations::of(raws.clone()),
            raws,
            lists: match own.has("crl_check_all") {
                true => Lists::All,
                false if own.has("crl_check") => Lists::First,
                false => Lists::None,
            },
            // A time that is given counts in any case.
            now: match own.number("attime") {
                None => (!own.has("no_check_time")).then(make::now),
                own => own,
            },
            partial: own.has("partial_chain"),
            whole: own.has("check_ss_sig"),
            depth: number("verify_depth"),
            level: number("auth_level").unwrap_or_default(),
            purpose,
            lenient: own.has("ignore_critical"),
            hosts: own
                .text("verify_hostname")
                .iter()
                .map(|own| own.as_bytes().to_vec())
                .collect(),
            mail: own.text("verify_email").map(|own| own.as_bytes().to_vec()),
            address,
        })
    }
    /// What it takes to find the way to an authority, and no more.
    pub fn simple(own: &Args, others: Option<&OsStr>) -> Result<Self> {
        let what = "untrusted certificates";
        let others = others.map(|path| keys::certificates(Some(path), None, None, what));
        Ok(Self {
            trusted: stores(own)?,
            others: others.transpose()?.unwrap_or_default(),
            revoked: None,
            raws: Vec::new(),
            lists: Lists::None,
            now: Some(make::now()),
            partial: false,
            whole: false,
            depth: None,
            level: 0,
            purpose: None,
            lenient: false,
            hosts: Vec::new(),
            mail: None,
            address: None,
        })
    }
    /// The same for a certificate whose name no option is about.
    pub fn unnamed(mut self) -> Self {
        (self.hosts, self.mail, self.address) = (Vec::new(), None, None);
        self
    }
    /// The same for one that has to name this host, which can be an address.
    pub fn host(mut self, name: &str) -> Self {
        match name.parse() {
            Ok(own) => self.address = Some(own),
            Err(_) => self.hosts = vec![name.as_bytes().to_vec()],
        }
        self
    }
    /// The same with other certificates that may stand between.
    pub fn with(&self, others: &[Vec<u8>]) -> Self {
        Self {
            trusted: self.trusted.clone(),
            others: others.to_vec(),
            revoked: Revocations::of(self.raws.clone()),
            raws: self.raws.clone(),
            hosts: self.hosts.clone(),
            mail: self.mail.clone(),
            ..*self
        }
    }
    /// Take these lists of revoked certificates too.
    pub fn revoke(&mut self, more: &[&[u8]]) {
        if !more.is_empty() {
            self.raws.extend(more.iter().map(|own| own.to_vec()));
            self.revoked = Revocations::of(self.raws.clone());
        }
    }
    pub fn examine(&self, raw: &[u8]) -> Option<x509::Answer> {
        let question = Question {
            trusted: &self.trusted,
            others: &self.others,
            revoked: self.revoked.as_ref(),
            lists: self.lists,
            now: self.now,
            partial: self.partial,
            whole: self.whole,
            depth: self.depth,
            level: self.level,
            purpose: self.purpose,
            lenient: self.lenient,
            hosts: &self.hosts,
            mail: self.mail.as_deref(),
            address: self.address,
        };
        x509::examine(raw, &question)
    }
}
/// Those of the options, or the system's when no option names any.
pub fn stores(own: &Args) -> Result<Vec<Vec<u8>>> {
    let mut all = Vec::new();
    let mut named = false;
    if let Some(path) = own.value("CAfile") {
        all.extend(anchors(path, own.name)?);
        named = true;
    }
    if let Some(path) = own.value("CApath") {
        all.extend(hashed(path.as_ref(), ""));
        named = true;
    }
    if let Some(path) = own.value("CAstore") {
        match Path::new(path).is_dir() {
            true => all.extend(hashed(path.as_ref(), "")),
            false => all.extend(anchors(path, own.name)?),
        }
        named = true;
    }
    if !named {
        all = usual(!own.has("no-CAfile"), !own.has("no-CApath"));
    }
    Ok(all)
}
/// Those that the system trusts, or the ones that the environment names in their place
/// (openssl-env(7ssl)), from a file and from a directory. Each option closes its own of them.
fn usual(files: bool, directories: bool) -> Vec<Vec<u8>> {
    let named = |name| std::env::var_os(name).filter(|own| !own.is_empty());
    let (file, directory) = (named("SSL_CERT_FILE"), named("SSL_CERT_DIR"));
    if file.is_none() && directory.is_none() {
        // The system has one or the other.
        let open = if cfg!(target_os = "macos") {
            files
        } else {
            directories
        };
        return match open {
            true => x509::anchors().unwrap_or_default(),
            false => Vec::new(),
        };
    }
    let mut all = Vec::new();
    if let Some(path) = file.filter(|_| files) {
        all = anchors(&path, "").unwrap_or_default();
    }
    if let Some(path) = directory.filter(|_| directories) {
        all.extend(std::env::split_paths(&path).flat_map(|path| hashed(&path, "")));
    }
    all
}
/// The holder of a certificate, for messages about it.
pub fn holder(raw: &[u8], look: Look) -> Vec<u8> {
    View::read(raw)
        .map(|own| look.show(own.subject, 0))
        .unwrap_or_default()
}
/// The option for the way that names are shown.
pub fn look(own: &Args) -> Result<Look> {
    match own.text("nameopt") {
        None => Ok(super::names::USUAL),
        Some(text) => match Look::read(&text) {
            Some(own) => Ok(own),
            None => Err(own.wrong(&format!("Invalid value \"{text}\" for option -nameopt"))),
        },
    }
}
