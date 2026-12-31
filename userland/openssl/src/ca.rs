//! `openssl ca` (openssl-ca(1ssl)): a small authority, which signs requests as a policy lets it,
//! remembers what it has signed in a text file, and writes lists of what it has revoked.
use super::{
    args::{Any, Args, Asked, Count, Flag, Form, Missing, Number, Rest, Row, SOURCES},
    config::Config,
    digests,
    ext::{self, Context, Issuer, Own},
    fail, fault,
    files::{self, Outs},
    generate, keys,
    make::{self, Dates, Draft, How},
    names::{self, Look, Strings},
    req,
    text::{self, Parts},
    Result,
};
use bu_cipher::{
    der::{sequence, value, Der},
    private::Private,
};
use bu_tls::x509::{long, named, Request, View};
use std::{
    borrow::Cow,
    collections::HashMap,
    ffi::{OsStr, OsString},
    fmt::Write as _,
    fs::File,
    io::ErrorKind,
    os::fd::AsFd,
    path::{Path, PathBuf},
    time::Duration,
};

const OPTIONS: &[Row] = &[
    ("in", Any("FILE"), "sign the request in this file"),
    ("inform", Form, "the format of that: PEM or DER"),
    ("infiles", Flag, "what follows are files with requests"),
    (
        "ss_cert",
        Any("FILE"),
        "sign the key of this certificate, which signs itself",
    ),
    (
        "spkac",
        Any("FILE"),
        "sign the key and the names in this file",
    ),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    (
        "outdir",
        Any("DIR"),
        "also write each certificate into this directory",
    ),
    ("notext", Flag, "write certificates without their text"),
    ("config", Any("FILE"), "read the settings from this file"),
    (
        "name",
        Any("SECTION"),
        "the section with those of the authority",
    ),
    (
        "section",
        Any("SECTION"),
        "the same as the option before it",
    ),
    ("cert", Any("FILE"), "the certificate of the authority"),
    ("certform", Form, "the format of that: PEM, DER, or P12"),
    ("keyfile", Any("FILE"), "its private key"),
    ("keyform", Form, "the format of that: PEM, DER, or P12"),
    (
        "passin",
        Any("SOURCE"),
        "where the password of the key comes from",
    ),
    (
        "key",
        Any("PASSWORD"),
        "the password, for everyone on the machine to see",
    ),
    (
        "selfsign",
        Flag,
        "each request is signed with the key that it has",
    ),
    (
        "policy",
        Any("SECTION"),
        "the section that says which names a request needs",
    ),
    (
        "preserveDN",
        Flag,
        "keep all names of the request in their order",
    ),
    (
        "noemailDN",
        Flag,
        "leave the address for mail out of the subject",
    ),
    (
        "subj",
        Any("NAME"),
        "take this subject, and not that of the request",
    ),
    ("utf8", Flag, "names are in UTF-8, and not in Latin-1"),
    (
        "multivalue-rdn",
        Flag,
        "nothing: a plus sign always joins two parts of a name",
    ),
    (
        "extensions",
        Any("SECTION"),
        "add the extensions of this section",
    ),
    ("extfile", Any("FILE"), "read them from this file"),
    ("md", Any("DIGEST"), "sign with this digest"),
    (
        "sigopt",
        Any("NAME:VALUE"),
        "how to sign, such as rsa_padding_mode:pss",
    ),
    ("days", Number, "how long a certificate counts"),
    (
        "startdate",
        Any("TIME"),
        "when it begins to count: [CC]YYMMDDHHMMSSZ or today",
    ),
    (
        "not_before",
        Any("TIME"),
        "the same as the option before it",
    ),
    ("enddate", Any("TIME"), "when it ends, in the same form"),
    ("not_after", Any("TIME"), "the same as the option before it"),
    (
        "dateopt",
        Any("FORM"),
        "how dates are shown: rfc_822 or iso_8601",
    ),
    (
        "create_serial",
        Flag,
        "begin with a random serial number if there is none yet",
    ),
    (
        "rand_serial",
        Flag,
        "give each certificate a random serial number",
    ),
    ("batch", Flag, "ask nothing"),
    ("verbose", Flag, "tell more"),
    ("quiet", Flag, "tell less, which changes nothing here"),
    ("gencrl", Flag, "write a list of what is revoked"),
    ("crldays", Count, "the days until the next list"),
    ("crlhours", Count, "the hours until then"),
    ("crlsec", Count, "the seconds until then"),
    ("crl_lastupdate", Any("TIME"), "when the list was made"),
    ("crl_nextupdate", Any("TIME"), "when the next one is due"),
    (
        "crlexts",
        Any("SECTION"),
        "add the extensions of this section to the list",
    ),
    ("revoke", Any("FILE"), "revoke the certificate in this file"),
    (
        "crl_reason",
        Any("REASON"),
        "why, such as keyCompromise or superseded",
    ),
    (
        "crl_hold",
        Any("OID"),
        "it is on hold, and what to do with it",
    ),
    (
        "crl_compromise",
        Any("TIME"),
        "its key is known to others since then",
    ),
    ("crl_CA_compromise", Any("TIME"), "that of its authority is"),
    (
        "valid",
        Any("FILE"),
        "add the certificate in this file to what was signed",
    ),
    (
        "status",
        Any("SERIAL"),
        "tell whether the certificate with this number is revoked",
    ),
    ("updatedb", Flag, "mark what has ended"),
    ("msie_hack", Missing, ""),
    ("vfyopt", Missing, ""),
];

pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[OPTIONS, SOURCES];
    let own = match Args::read("ca", tables, Rest::None, usize::MAX, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about =
                "Sign requests for certificates as a small authority, and list what it has \
                         revoked.";
            return super::help("ca [OPTION]... [REQUEST]...", about, tables);
        }
    };
    if let Some(path) = own.value("config") {
        bu_sys::eprintln!("Using configuration from {}", path.to_string_lossy());
    }
    let (config, shown) = req::settings(own.value("config"))?;
    if !own.has("config") {
        bu_sys::eprintln!("Using configuration from {shown}");
    }
    let section = match own.text("name").or(own.text("section")) {
        Some(own) => own.into_owned(),
        None => match config.get("ca", "default_ca") {
            Some(own) => own,
            None => return fail("variable lookup failed for ca::default_ca"),
        },
    };
    config.objects()?;
    Office {
        own: &own,
        config,
        section,
    }
    .run()
}

/// A line of the database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// V for one that counts, R for one that is revoked, and E for one that has ended.
    kind: String,
    /// The times as a certificate has them, without the tag.
    end: String,
    /// When and why it was revoked.
    revoked: String,
    serial: String,
    file: String,
    subject: String,
}
/// The database, and whether two certificates that count can have one subject.
#[derive(Default)]
pub struct Book {
    entries: Vec<Entry>,
    unique: bool,
}
impl Book {
    /// Six fields in each line with tabs between them. A backslash goes ahead of a tab in one.
    pub fn parse(text: &str) -> std::result::Result<Vec<Entry>, String> {
        let mut out = Vec::new();
        for (at, line) in text.lines().enumerate() {
            if line.starts_with('#') || line.is_empty() {
                continue;
            }
            let mut fields = vec![String::new()];
            let mut chars = line.chars().peekable();
            while let Some(c) = chars.next() {
                match (c, chars.peek()) {
                    ('\t', _) => fields.push(String::new()),
                    ('\\', Some('\t')) => {
                        chars.next();
                        if let Some(own) = fields.last_mut() {
                            own.push('\t');
                        }
                    }
                    _ => {
                        if let Some(own) = fields.last_mut() {
                            own.push(c);
                        }
                    }
                }
            }
            let count = fields.len();
            let Ok([kind, end, revoked, serial, file, subject]) = <[String; 6]>::try_from(fields)
            else {
                let at = at + 1;
                return Err(format!(
                    "wrong number of fields on line {at} (looking for field 6, got {count})"
                ));
            };
            let good = match &kind[..] {
                "R" => Revoked::read(&revoked).is_some(),
                "V" | "E" => revoked.is_empty(),
                _ => return Err(format!("entry {}: bad entry type {kind}", at + 1)),
            };
            if !good {
                return Err(format!("entry {}: invalid revocation date", at + 1));
            }
            if moment(&end).is_none() {
                return Err(format!("entry {}: invalid expiry date", at + 1));
            }
            let digits = serial.bytes().all(|b| b.is_ascii_hexdigit());
            if serial.is_empty() || serial.len() % 2 == 1 || !digits {
                let size = serial.len();
                return Err(format!(
                    "entry {}: bad serial number length ({size})",
                    at + 1
                ));
            }
            out.push(Entry {
                kind,
                end,
                revoked,
                serial,
                file,
                subject,
            });
        }
        Ok(out)
    }
    fn text(&self) -> String {
        let mut out = String::new();
        for own in &self.entries {
            let all = [
                &own.kind,
                &own.end,
                &own.revoked,
                &own.serial,
                &own.file,
                &own.subject,
            ];
            let _ = writeln!(
                out,
                "{}",
                all.map(|own| own.replace('\t', "\\\t")).join("\t")
            );
        }
        out
    }
    /// What counts in such a text by its serial number: whether it is revoked, when, and why.
    pub fn known(text: &str) -> std::result::Result<HashMap<String, Option<Revoked>>, String> {
        let entries = Self::parse(text)?.into_iter().filter(|own| own.kind != "E");
        // Someone may have written a number by hand, in small letters or with zeros ahead of it.
        let number = |own: &str| {
            let own = own.to_ascii_uppercase();
            let digits = own.trim_start_matches('0');
            let start = (own.len() - digits.len()) & !1;
            own[start.min(own.len() - 2)..].to_string()
        };
        Ok(entries
            .map(|own| (number(&own.serial), Revoked::read(&own.revoked)))
            .collect())
    }
    fn find(&self, serial: &str) -> Option<usize> {
        self.entries.iter().position(|own| own.serial == serial)
    }
}
/// The time of a line, whose letters are those of UTCTime or GeneralizedTime.
fn moment(text: &str) -> Option<i64> {
    match text.len() {
        13 | 15 => make::moment(text),
        _ => None,
    }
}
/// The digits of a time, without its tag and length.
fn digits(der: &[u8]) -> String {
    let mut own = Der(der);
    let raw = own.peek().and_then(|tag| own.read(tag)).unwrap_or_default();
    String::from_utf8_lossy(raw).into_owned()
}

/// The reasons of RFC 5280 section 5.3.1 with their numbers, and those that take more.
const REASONS: [(&str, u8); 11] = [
    ("unspecified", 0),
    ("keyCompromise", 1),
    ("CACompromise", 2),
    ("affiliationChanged", 3),
    ("superseded", 4),
    ("cessationOfOperation", 5),
    ("certificateHold", 6),
    ("removeFromCRL", 8),
    ("holdInstruction", 6),
    ("keyTime", 1),
    ("CAkeyTime", 2),
];
/// When and why a certificate was revoked, as the database has it: date[,reason[,more]].
pub struct Revoked {
    pub time: i64,
    pub reason: Option<u8>,
    /// What to do with one that is on hold.
    hold: Option<Vec<u8>>,
    /// Since when its key is known to others.
    since: Option<i64>,
}
impl Revoked {
    pub fn read(text: &str) -> Option<Self> {
        let mut parts = text.split(',');
        let mut own = Self {
            time: moment(parts.next()?)?,
            reason: None,
            hold: None,
            since: None,
        };
        let Some(word) = parts.next() else {
            return Some(own);
        };
        let (name, code) = REASONS
            .iter()
            .find(|own| own.0.eq_ignore_ascii_case(word))?;
        own.reason = Some(*code);
        match (*name, parts.next()) {
            ("holdInstruction", Some(more)) => own.hold = Some(named(more)?),
            ("keyTime" | "CAkeyTime", Some(more)) => {
                own.since = Some(moment(more).filter(|_| more.len() == 15)?);
            }
            ("holdInstruction" | "keyTime" | "CAkeyTime", None) => return None,
            _ => {}
        }
        Some(own)
    }
    /// The extensions of an entry in a list (RFC 5280 section 5.3).
    fn extensions(&self) -> Vec<Own> {
        let mut out = Vec::new();
        // Nobody has to say that there is no reason.
        if let Some(code) = self.reason.filter(|own| *own != 0) {
            out.push(Own::new(&ext::oid(21), false, value(10, &[code])));
        }
        out.extend(self.details());
        out
    }
    /// Those besides the reason.
    pub fn details(&self) -> Vec<Own> {
        let mut out = Vec::new();
        if let Some(own) = &self.hold {
            out.push(Own::new(&ext::oid(23), false, value(6, own)));
        }
        if let Some(own) = self.since {
            out.push(Own::new(&ext::oid(24), false, long_time(own)));
        }
        out
    }
}
/// GeneralizedTime for any year, which some fields have to have.
pub fn long_time(seconds: i64) -> Vec<u8> {
    let own = make::time(seconds);
    match own.strip_prefix(&[23, 13]) {
        Some(digits) => {
            let century = if digits[0] < b'5' { "20" } else { "19" };
            value(24, &[century.as_bytes(), digits].concat())
        }
        None => own,
    }
}

/// What a request comes with.
struct Asking {
    subject: Vec<u8>,
    info: Vec<u8>,
    extensions: Vec<Own>,
}
struct Office<'a> {
    own: &'a Args,
    config: Config,
    section: String,
}
impl Office<'_> {
    fn setting(&self, name: &str) -> Option<String> {
        self.config.get(&self.section, name)
    }
    /// An option, or the setting that stands in for it, one of which has to be there.
    fn needed(&self, option: &str, name: &str) -> Result<OsString> {
        let own = self.own.value(option).map(OsStr::to_owned);
        let own = own.or_else(|| self.setting(name).map(OsString::from));
        own.ok_or_else(|| {
            fault(format!(
                "variable lookup failed for {}::{name}",
                self.section
            ))
        })
    }
    fn file(&self, name: &str) -> Result<PathBuf> {
        match self.setting(name) {
            Some(own) => Ok(own.into()),
            None => fail(format!(
                "variable lookup failed for {}::{name}",
                self.section
            )),
        }
    }
    fn yes(&self, name: &str) -> bool {
        let own = self.setting(name);
        own.is_some_and(|own| matches!(own.chars().next(), Some('y' | 'Y' | 't' | 'T' | '1')))
    }
    fn says(&self, text: impl AsRef<str>) {
        if self.own.has("verbose") {
            bu_sys::eprintln!("{}", text.as_ref());
        }
    }

    fn run(&self) -> Result<()> {
        let own = self.own;
        if let Some(serial) = own.text("status") {
            return self.status(&serial);
        }
        let key_path = self.needed("keyfile", "private_key")?;
        let [password, _] = match own.text("key") {
            Some(text) => [Some(keys::secret(text.as_bytes().to_vec())), None],
            None => files::passwords(own.text("passin").as_deref(), None)?,
        };
        let form = own.told_form("keyform");
        let key = keys::private(Some(&key_path), form, password.as_ref(), "CA private key")?;
        let mut raw = Vec::new();
        if !own.has("selfsign") || own.has("spkac") || own.has("ss_cert") || own.has("gencrl") {
            let path = self.needed("cert", "certificate")?;
            let form = own.told_form("certform");
            raw = keys::certificate(Some(&path), form, password.as_ref(), "CA certificate")?;
        }
        let signer = View::read(&raw);
        if signer.as_ref().is_some_and(|own| own.info != key.public()) {
            return fail("CA certificate and CA private key do not match");
        }
        let _alone = self.alone()?;
        let mut book = self.book()?;
        if own.has("updatedb") {
            self.expire(&mut book)?;
        }
        let has_files = ["in", "ss_cert", "spkac"].iter().any(|name| own.has(name));
        if has_files || !own.rest.is_empty() {
            return self.certify(&key, signer.as_ref(), &mut book);
        }
        if let (true, Some(signer)) = (own.has("gencrl"), &signer) {
            self.listing(&key, signer, &book)?;
        }
        for (option, revokes) in [("revoke", true), ("valid", false)] {
            if let Some(path) = own.value(option) {
                let what = if revokes {
                    "certificate to be revoked"
                } else {
                    "valid certificate"
                };
                let form = own.told_form("certform");
                let raw = keys::certificate(Some(path), form, password.as_ref(), what)?;
                if let Some(view) = View::read(&raw) {
                    self.revoke(&mut book, &view, revokes)?;
                    let mut outs = Outs::default();
                    self.save(&book, &mut outs)?;
                    outs.close()?;
                    bu_sys::eprintln!("Database updated");
                }
                return Ok(());
            }
        }
        Ok(())
    }

    /// One run at a time reads the list and the numbers and writes new ones: this waits for the
    /// others. The lock is on the folder of the list, and ends when the file is closed.
    fn alone(&self) -> Result<Option<File>> {
        let path = self.file("database")?;
        let target = files::behind(&path);
        let Some(folder) = target.as_deref().and_then(Path::parent) else {
            return Ok(None);
        };
        let stuck = |e: &std::io::Error| {
            let why = bu_diag::file_error(e);
            fault(format!("ca: Cannot lock {}, {why}", folder.display()))
        };
        let own = match File::open(folder) {
            // Without a folder there is no list, and that is told soon.
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            own => own.map_err(|e| stuck(&e))?,
        };
        let mut waited = 0;
        loop {
            match bu_sys::lock_exclusive(own.as_fd()) {
                Ok(()) => return Ok(Some(own)),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() != ErrorKind::WouldBlock => return Err(stuck(&e)),
                Err(_) => {}
            }
            waited += 1;
            if waited == 100 {
                let folder = folder.display();
                bu_sys::eprintln!("ca: Waiting for another run that uses {folder}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    fn book(&self) -> Result<Book> {
        let path = self.file("database")?;
        let shown = path.display();
        let read = |path: &Path| {
            files::read(Some(path.as_os_str()))
                .map(|own| String::from_utf8_lossy(&own).into_owned())
        };
        let stuck = |why: String| {
            fault(format!(
                "{why}\nProblem with index file: {shown} (could not load/parse file)"
            ))
        };
        let text =
            read(&path).map_err(|e| stuck(format!("{shown}: {}", bu_diag::file_error(&e))))?;
        let entries = Book::parse(&text).map_err(stuck)?;
        self.says(format!(
            "{} entries loaded from the database\ngenerating index",
            entries.len()
        ));
        // What the last run left counts ahead of what the settings say.
        let left = read(&beside(&path, ".attr"))
            .ok()
            .and_then(|text| Config::parse(&text).ok()?.get("default", "unique_subject"));
        let unique = left.or_else(|| self.setting("unique_subject"));
        let unique = unique
            .is_none_or(|own| !matches!(own.chars().next(), Some('n' | 'N' | 'f' | 'F' | '0')));
        Ok(Book { entries, unique })
    }
    /// The database goes to its file, and what that had to one beside it.
    fn save(&self, book: &Book, outs: &mut Outs) -> Result<()> {
        let path = self.file("database")?;
        let attributes = beside(&path, ".attr");
        let rule = format!(
            "unique_subject = {}\n",
            if book.unique { "yes" } else { "no" }
        );
        replaced(outs, &path, &book.text())?;
        replaced(outs, &attributes, &rule)
    }
    /// Mark what has ended.
    fn expire(&self, book: &mut Book) -> Result<()> {
        let now = make::now();
        let mut changes = false;
        for own in book.entries.iter_mut().filter(|own| own.kind == "V") {
            if moment(&own.end).is_some_and(|end| end < now) {
                own.kind = "E".into();
                changes = true;
                bu_sys::eprintln!("{}=Expired", own.serial);
            }
        }
        if changes {
            let mut outs = Outs::default();
            self.save(book, &mut outs)?;
            outs.close()?;
        }
        Ok(())
    }
    fn status(&self, serial: &str) -> Result<()> {
        let book = self.book()?;
        let odd = if serial.len() % 2 == 1 { "0" } else { "" };
        let number = format!("{odd}{serial}").to_ascii_uppercase();
        let Some(at) = book.find(&number) else {
            return fail(format!(
                "Serial {number} not present in db.\nError verifying serial {serial}!"
            ));
        };
        let kind = &book.entries[at].kind;
        let word = match &kind[..] {
            "V" => "Valid",
            "R" => "Revoked",
            _ => "Expired",
        };
        bu_sys::eprintln!("{number}={word} ({kind})");
        // Scripts read the line above, and the status is always this one.
        fail("")
    }

    /// Mark a certificate as revoked, or only add it to the database.
    fn revoke(&self, book: &mut Book, view: &View, revokes: bool) -> Result<()> {
        let own = self.own;
        let serial = number(view.serial);
        let found = book.find(&serial);
        if !revokes && found.is_some() {
            return fail(format!("ERROR:Already present, serial number {serial}"));
        }
        let at = match found {
            Some(at) if book.entries[at].subject != line(view.subject) => {
                return fail(format!("ERROR:name does not match {}", line(view.subject)));
            }
            Some(at) => at,
            None => {
                let subject = line(view.subject);
                bu_sys::eprintln!("Adding Entry with serial number {serial} to DB for {subject}");
                book.entries.push(Entry {
                    kind: "V".into(),
                    end: digits(view.end),
                    revoked: String::new(),
                    serial: serial.clone(),
                    file: "unknown".into(),
                    subject,
                });
                book.entries.len() - 1
            }
        };
        if !revokes {
            return Ok(());
        }
        if book.entries[at].kind == "R" {
            return fail(format!("ERROR:Already revoked, serial number {serial}"));
        }
        bu_sys::eprintln!("Revoking Certificate {serial}.");
        let wrong = |text: String| fail(format!("{text}\nError in revocation arguments"));
        let mut why = digits(&make::time(make::now()));
        let (word, more) = match own.last(&[
            "crl_reason",
            "crl_hold",
            "crl_compromise",
            "crl_CA_compromise",
        ]) {
            Some("crl_reason") => {
                let text = own.text("crl_reason").unwrap_or_default();
                let known = REASONS[..8]
                    .iter()
                    .find(|own| own.0.eq_ignore_ascii_case(&text));
                match known {
                    Some(own) => (own.0, None),
                    None => return wrong(format!("Unknown CRL reason {text}")),
                }
            }
            Some("crl_hold") => {
                let text = own.text("crl_hold").unwrap_or_default();
                if named(&text).is_none() {
                    return wrong(format!("Invalid object identifier {text}"));
                }
                ("holdInstruction", Some(text))
            }
            Some(option) => {
                let text = own.text(option).unwrap_or_default();
                if moment(&text).is_none() || text.len() != 15 {
                    return wrong(format!("Invalid time format {text}. Need YYYYMMDDHHMMSSZ"));
                }
                (
                    if option == "crl_compromise" {
                        "keyTime"
                    } else {
                        "CAkeyTime"
                    },
                    Some(text),
                )
            }
            None => ("", None),
        };
        for part in [Some(Cow::from(word)).filter(|own| !own.is_empty()), more]
            .into_iter()
            .flatten()
        {
            why += &format!(",{part}");
        }
        let entry = &mut book.entries[at];
        (entry.kind, entry.revoked) = ("R".into(), why);
        Ok(())
    }

    /// The digest and the padding of the signatures.
    fn how(&self, key: &Private) -> Result<How> {
        let name = self
            .own
            .text("md")
            .map(Cow::into_owned)
            .or_else(|| self.setting("default_md"));
        let digest = match name.as_deref() {
            Some("default") => None,
            Some(name) => match digests::named(name) {
                Some(own) => Some(own),
                None => return fail(format!("ca: Unknown option or message digest: {name}")),
            },
            None if matches!(key, Private::Edwards(..) | Private::Quantum(_)) => None,
            None => {
                return fail(format!(
                    "variable lookup failed for {}::default_md",
                    self.section
                ))
            }
        };
        How::read(digest, &self.own.all("sigopt"))
    }
    /// The list of what is revoked (RFC 5280 section 5.1).
    fn listing(&self, key: &Private, signer: &View, book: &Book) -> Result<()> {
        let own = self.own;
        let how = self.how(key)?;
        let when = |option: &str, what: &str| match own.text(option) {
            Some(text) => match make::moment(&text) {
                Some(own) => Ok(Some(own)),
                None => fail(format!("error setting CRL {what}")),
            },
            None => Ok(None),
        };
        let from = when("crl_lastupdate", "lastUpdate")?.unwrap_or_else(make::now);
        let span = |option: &str, unit: i64| own.number(option).map(|own| own.saturating_mul(unit));
        let told = [("crldays", make::DAY), ("crlhours", 3600), ("crlsec", 1)];
        let mut spans: Vec<i64> = told
            .iter()
            .filter_map(|(name, unit)| span(name, *unit))
            .collect();
        if spans.is_empty() {
            for (name, unit) in [("default_crl_days", make::DAY), ("default_crl_hours", 3600)] {
                let own = self
                    .setting(name)
                    .and_then(|own| own.trim().parse::<i64>().ok());
                spans.extend(own.map(|own| own.saturating_mul(unit)));
            }
        }
        let next = when("crl_nextupdate", "nextUpdate")?;
        let total = spans.iter().fold(0i64, |all, own| all.saturating_add(*own));
        if next.is_none() && total == 0 {
            return fail("cannot lookup how long until the next CRL is issued");
        }
        let until = next.unwrap_or_else(|| make::now().saturating_add(total));

        let mut entries: Vec<(Vec<u8>, Revoked)> = Vec::new();
        for own in book.entries.iter().filter(|own| own.kind == "R") {
            let serial = generate::hex(&own.serial).unwrap_or_default();
            let revoked =
                Revoked::read(&own.revoked).ok_or_else(|| fault("invalid revocation date"))?;
            entries.push((signed(&serial), revoked));
        }
        entries.sort_by(|a, b| (a.0.len(), &a.0).cmp(&(b.0.len(), &b.0)));
        let mut list = Vec::new();
        let mut details = false;
        for (serial, revoked) in &entries {
            let more = revoked.extensions();
            details |= !more.is_empty();
            let more = if more.is_empty() {
                Vec::new()
            } else {
                ext::der(&more)
            };
            list.extend(sequence(&[
                &value(2, serial),
                &make::time(revoked.time),
                &more,
            ]));
        }

        let public = key.public();
        let context = Context {
            config: &self.config,
            subject: signer.subject,
            info: &public,
            issuer: Some(Issuer::of(signer)),
        };
        let mut all = Vec::new();
        let section = own.text("crlexts").map(Cow::into_owned);
        let section = section.or_else(|| self.setting("crl_extensions"));
        if let Some(name) = &section {
            all = context.section(name).or_else(|why| {
                fail(format!(
                    "{why}\nError checking CRL extension config section {name}"
                ))
            })?;
        }
        let mut outs = Outs::default();
        let counter = self.setting("crlnumber").map(PathBuf::from);
        if let Some(path) = counter {
            let number = self.count(&path)?.ok_or_else(|| {
                fault(format!(
                    "{}: No such file or directory\nerror while loading CRL number",
                    path.display()
                ))
            })?;
            all.push(Own::new(&ext::oid(20), false, value(2, &signed(&number))));
            replaced(
                &mut outs,
                &path,
                &format!("{}\n", text::capitals(&after(&number), "")),
            )?;
            // The next number is safe before anyone sees a list with this one.
            outs.then();
        }
        let version = if section.is_some() || !all.is_empty() || details {
            value(2, &[1])
        } else {
            Vec::new()
        };
        let more = if all.is_empty() {
            Vec::new()
        } else {
            value(0xa0, &ext::der(&all))
        };
        let list = if list.is_empty() {
            list
        } else {
            value(48, &list)
        };
        let (from, until) = (make::time(from), make::time(until));
        let scheme = how.scheme(key)?;
        let parts = [
            &version[..],
            &scheme,
            signer.subject,
            &from,
            &until,
            &list,
            &more,
        ];
        let raw = how.sign(key, sequence(&parts))?;
        let at = outs.open("", own.value("out"))?;
        keys::put(&mut outs[at], false, "X509 CRL", &raw);
        outs.close()
    }
    /// The number in a file, or None if there is no such file.
    fn count(&self, path: &Path) -> Result<Option<Vec<u8>>> {
        let shown = path.display();
        let text = match std::fs::read_to_string(path) {
            Ok(own) => own,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return fail(format!("{shown}: {}", bu_diag::file_error(&e))),
        };
        let digits = text.lines().next().unwrap_or_default().trim();
        let even = format!("{}{digits}", if digits.len() % 2 == 1 { "0" } else { "" });
        match generate::hex(&even).filter(|own| (1..=128).contains(&own.len())) {
            Some(own) => Ok(Some(own)),
            None => fail(format!("Unable to load number from {shown}")),
        }
    }

    fn certify(&self, key: &Private, signer: Option<&View>, book: &mut Book) -> Result<()> {
        let own = self.own;
        let folder = self.needed("outdir", "new_certs_dir")?;
        if !Path::new(&folder).is_dir() {
            return fail(format!(
                "ca: {} is not a directory",
                folder.to_string_lossy()
            ));
        }
        let how = self.how(key)?;
        if let Some(own) = &how.digest {
            self.says(format!("message digest is {}", own.name));
        }
        let policy = self
            .needed("policy", "policy")?
            .to_string_lossy()
            .into_owned();
        self.says(format!("policy is {policy}"));
        let path = self.file("serial")?;
        let mut serial = match self.count(&path) {
            _ if own.has("rand_serial") || self.yes("rand_serial") => make::serial()?,
            Ok(Some(own)) => own,
            Ok(None) if own.has("create_serial") => make::serial()?,
            Ok(None) => {
                return fail(format!(
                    "{}: No such file or directory\nerror while loading serial number",
                    path.display()
                ))
            }
            Err(e) if !own.has("create_serial") => {
                return fail(format!("{}\nerror while loading serial number", e.text));
            }
            Err(_) => make::serial()?,
        };
        self.says(match serial.iter().all(|b| *b == 0) {
            true => "next serial number is 00".into(),
            false => format!("next serial number is {}", number(&serial)),
        });
        if own.last(&["enddate", "not_after"]).is_some() && own.has("days") {
            bu_sys::eprintln!("Warning: -enddate or -not_after option overriding -days option");
        }
        let work = Work::new(self, key, signer, how, &policy)?;
        let mut done: Vec<(String, Vec<u8>)> = Vec::new();
        let mut total = 0;
        let mut given: Vec<(&str, &OsStr)> = Vec::new();
        for option in ["spkac", "ss_cert", "in"] {
            given.extend(own.value(option).map(|path| (option, path)));
        }
        given.extend(own.rest.iter().map(|path| ("in", path.as_os_str())));
        for (option, path) in given {
            total += 1;
            let Some(asking) = work.asking(option, path)? else {
                continue;
            };
            if own.has("rand_serial") {
                serial = make::serial()?;
            }
            let digits = number(&serial);
            let Some(raw) = work.sign(book, asking, &serial, &digits)? else {
                continue;
            };
            serial = after(&serial);
            done.push((digits, raw));
        }
        if done.is_empty() {
            return Ok(());
        }
        if !own.has("batch") {
            bu_sys::eprint!(
                "\n{} out of {total} certificate requests certified, commit? [y/n]",
                done.len()
            );
            if !agreed() {
                bu_sys::eprintln!("CERTIFICATION CANCELED");
                return Ok(());
            }
        }
        // The next number is on the disk before anything has this one, so that no two get the same,
        // and the list before the certificates, so that it names each of them.
        bu_sys::eprintln!("Write out database with {} new entries", done.len());
        let mut outs = Outs::default();
        replaced(
            &mut outs,
            &path,
            &format!("{}\n", text::capitals(&serial, "")),
        )?;
        outs.then();
        self.save(book, &mut outs)?;
        outs.then();
        self.says("writing new certificates");
        let is_der = own.has("spkac") && own.has("out");
        for (digits, raw) in &done {
            let path = Path::new(&folder).join(format!("{digits}.pem"));
            self.says(format!("writing {}", path.display()));
            let at = outs.open("", Some(path.as_os_str()))?;
            self.write(&mut outs[at], raw, false);
            let at = outs.open("", own.value("out"))?;
            self.write(&mut outs[at], raw, is_der);
        }
        outs.close()?;
        bu_sys::eprintln!("Database updated");
        Ok(())
    }
    fn write(&self, out: &mut files::Out, raw: &[u8], der: bool) {
        if der {
            return out.add(raw);
        }
        if let Some(view) = View::read(raw).filter(|_| !self.own.has("notext")) {
            let mut parts = Parts::default();
            parts.look = names::CAPITALS;
            out.add(text::certificate(&view, parts, None));
        }
        keys::put(out, false, "CERTIFICATE", raw);
    }
}

/// What a field of the subject has to be.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rule {
    Match,
    Supplied,
    Optional,
}
/// What is the same for all requests of a run.
struct Work<'a, 'b> {
    office: &'a Office<'a>,
    key: &'a Private,
    signer: Option<&'a View<'b>>,
    how: How,
    policy: Vec<(Vec<u8>, Rule)>,
    extensions: (Option<Config>, Option<String>),
    /// Which extensions of a request come along, if any do, and whether they replace others.
    copies: Option<bool>,
    parts: Parts,
    /// The name of the certificate is shown in the old way.
    older: bool,
    iso: bool,
}
impl<'a, 'b> Work<'a, 'b> {
    fn new(
        office: &'a Office,
        key: &'a Private,
        signer: Option<&'a View<'b>>,
        how: How,
        policy: &str,
    ) -> Result<Self> {
        let own = office.own;
        let Some(all) = office.config.all(policy) else {
            return fail(format!("unable to find 'section' for {policy}"));
        };
        let mut rules = Vec::new();
        for (name, rule) in all {
            let Some(oid) = named(names::field(name).0) else {
                return fail(format!(
                    "{name}:unknown object type in 'policy' configuration"
                ));
            };
            let rule = match &rule[..] {
                "match" => Rule::Match,
                "supplied" => Rule::Supplied,
                "optional" => Rule::Optional,
                own => return fail(format!("{own}:invalid type in 'policy' configuration")),
            };
            rules.push((oid, rule));
        }
        let file = match own.value("extfile") {
            Some(path) => {
                let file = Config::read(Path::new(path))?;
                let shown = path.to_string_lossy();
                office.says(format!("Successfully loaded extensions file {shown}"));
                Some(file)
            }
            None => None,
        };
        let section = own.text("extensions").map(Cow::into_owned);
        let section = section.or_else(|| match &file {
            Some(own) => Some(own.get("default", "extensions").unwrap_or("default".into())),
            None => office.setting("x509_extensions"),
        });
        if let Some(name) = &section {
            let config = file.as_ref().unwrap_or(&office.config);
            if let Err(why) = Context::trial(config, true).section(name) {
                return fail(format!(
                    "{why}\nError checking certificate extension config section {name}"
                ));
            }
        }
        let copies = match office.setting("copy_extensions").as_deref() {
            None | Some("none") => None,
            Some("copy") => Some(false),
            Some("copyall") => Some(true),
            Some(own) => return fail(format!("Invalid extension copy option: \"{own}\"")),
        };
        let mut parts = Parts::default();
        let (look, shown) = (office.setting("name_opt"), office.setting("cert_opt"));
        if let Some(text) = &look {
            match Look::read(text) {
                Some(own) => parts.look = own,
                None => return fail(format!("Invalid name options: \"{text}\"")),
            }
        }
        if let Some(text) = &shown {
            if !parts.choose(text) {
                return fail(format!("Invalid certificate options: \"{text}\""));
            }
        }
        // There is no signature yet when this is shown.
        parts.choose("no_signame,no_sigdump");
        let iso = match own.text("dateopt").as_deref() {
            None | Some("rfc_822") => false,
            Some("iso_8601") => true,
            Some(own) => return fail(format!("Invalid date format: {own}")),
        };
        Ok(Self {
            office,
            key,
            signer,
            how,
            policy: rules,
            extensions: (file, section),
            copies,
            parts,
            older: look.is_none() && shown.is_none(),
            iso,
        })
    }
    /// Read a request and check that the one who asks has the key. None for one that is passed over.
    fn asking(&self, option: &str, path: &OsStr) -> Result<Option<Asking>> {
        let own = self.office.own;
        let shown = path.to_string_lossy();
        let good = |made: Option<bool>| match made {
            Some(true) => {
                bu_sys::eprintln!("Signature ok");
                Ok(())
            }
            Some(false) => fail("Signature did not match the certificate request"),
            None => fail("Signature verification problems...."),
        };
        let begin = || bu_sys::eprintln!("Check that the request matches the signature");
        match option {
            "spkac" => {
                let (subject, info) = super::spkac::asked(path, own.has("utf8"))?;
                Ok(Some(Asking {
                    subject,
                    info,
                    extensions: Vec::new(),
                }))
            }
            "ss_cert" => {
                let raw = keys::certificate(Some(path), None, None, "certificate")?;
                let view = View::read(&raw).ok_or_else(|| fault("no certificate"))?;
                begin();
                good(view.signed.made_by(view.info))?;
                Ok(Some(Asking {
                    subject: view.subject.to_vec(),
                    info: view.info.to_vec(),
                    extensions: view.extensions.iter().map(Own::of).collect(),
                }))
            }
            _ => {
                let raw = keys::request(Some(path), own.told_form("inform")).or_else(|e| {
                    let why = bu_diag::file_error(&e);
                    fail(format!(
                        "Can't open \"{shown}\" for reading, {why}\nerror: unable to load \
                         certificate request from file '{shown}'"
                    ))
                })?;
                let read = raw.as_ref().and_then(|raw| Request::read(raw));
                let Some(request) = read else {
                    return fail(format!(
                        "error: unable to load certificate request from file '{shown}'"
                    ));
                };
                if own.has("verbose") {
                    let mut parts = self.parts;
                    parts.choose("-no_pubkey,-no_header,-no_version,-no_sigdump");
                    bu_sys::eprint!(
                        "{}",
                        String::from_utf8_lossy(&text::request(&request, parts))
                    );
                }
                begin();
                if own.has("selfsign") && request.info != self.key.public() {
                    bu_sys::eprintln!("Certificate request and CA private key do not match");
                    return Ok(None);
                }
                good(request.signed.made_by(request.info))?;
                Ok(Some(Asking {
                    subject: request.subject.to_vec(),
                    info: request.info.to_vec(),
                    extensions: request
                        .extensions()
                        .unwrap_or_default()
                        .iter()
                        .map(Own::of)
                        .collect(),
                }))
            }
        }
    }
    /// The subject that the policy leaves of a name.
    fn subject(&self, name: &[u8]) -> Result<Vec<u8>> {
        let fields = parts(name);
        let theirs = self
            .signer
            .map_or_else(|| fields.clone(), |own| parts(own.subject));
        let mut out = Vec::new();
        for (oid, rule) in &self.policy {
            let title = long(oid);
            let of = |all: &[Part]| {
                all.iter()
                    .filter(|own| own.oid == *oid)
                    .cloned()
                    .collect::<Vec<_>>()
            };
            let (own, theirs) = (of(&fields), of(&theirs));
            match rule {
                Rule::Supplied if own.is_empty() => {
                    return fail(format!(
                        "The {title} field needed to be supplied and was missing"
                    ));
                }
                Rule::Match if own.is_empty() => {
                    return fail(format!("The mandatory {title} field was missing"));
                }
                Rule::Match if theirs.is_empty() => {
                    return fail(format!(
                        "The {title} field does not exist in the CA certificate,\nthe 'policy' is \
                         misconfigured"
                    ));
                }
                Rule::Match => {
                    let fits = |own: &Part| theirs.iter().any(|other| own.text == other.text);
                    if let Some(other) = own.iter().find(|own| !fits(own)) {
                        return fail(format!(
                            "The {title} field is different between\nCA certificate ({}) and the \
                             request ({})",
                            theirs.last().map_or("NULL".into(), |own| clean(&own.text)),
                            clean(&other.text)
                        ));
                    }
                }
                _ => {}
            }
            out.extend(own);
        }
        if self.office.own.has("preserveDN") || self.office.yes("preserve") {
            return Ok(name.to_vec());
        }
        Ok(value(
            48,
            &out.iter()
                .flat_map(|own| value(49, &own.pair))
                .collect::<Vec<_>>(),
        ))
    }
    /// Make the certificate, and put it into the database. None if the answer is no.
    fn sign(
        &self,
        book: &mut Book,
        asking: Asking,
        serial: &[u8],
        digits: &str,
    ) -> Result<Option<Vec<u8>>> {
        let own = self.office.own;
        let asked = match own.text("subj") {
            Some(text) => names::subject("ca", &text, own.has("utf8"), Strings::Utf8)?,
            None => asking.subject,
        };
        let mail = !own.has("noemailDN")
            && self
                .office
                .setting("email_in_dn")
                .is_none_or(|own| own != "no");
        if self.older {
            bu_sys::eprintln!("The Subject's Distinguished Name is as follows");
        }
        for part in parts(&asked) {
            let kind = match part.tag {
                19 => "PRINTABLE:".into(),
                20 => "T61STRING:".into(),
                22 => "IA5STRING:".into(),
                28 => "UNIVERSALSTRING:".into(),
                tag => format!("ASN.1 {tag:2}:"),
            };
            if self.older {
                bu_sys::eprintln!("{:<22}:{kind}'{}'", long(&part.oid), clean(&part.text));
            }
        }
        let whole = self.subject(&asked)?;
        let subject = match mail {
            true => whole.clone(),
            false => without_mail(&whole),
        };
        self.office.says(
            "Everything appears to be ok, creating and signing the certificate\nThe subject name \
             appears to be ok, checking database for clashes",
        );
        let shown = line(&subject);
        let clash = |own: &&Entry| {
            own.kind == "V" && own.subject == shown && shown != "/" && !shown.is_empty()
        };
        if let Some(entry) = book.entries.iter().find(clash).filter(|_| book.unique) {
            return fail(format!(
                "ERROR:There is already a certificate for {shown}\n{}",
                told(entry)
            ));
        }
        if let Some(at) = book.find(digits) {
            return fail(format!(
                "ERROR:Serial number {digits} has already been issued,\n      check the \
                 database and the file with the serial number\n{}",
                told(&book.entries[at])
            ));
        }

        let setting = |option: &[&str], name: &str| {
            let option = own.last(option).and_then(|option| own.text(option));
            option
                .map(Cow::into_owned)
                .or_else(|| self.office.setting(name))
        };
        let start = setting(&["startdate", "not_before"], "default_startdate");
        let end = setting(&["enddate", "not_after"], "default_enddate");
        let usual = self
            .office
            .setting("default_days")
            .and_then(|own| own.trim().parse().ok());
        let days = own.number("days").or(usual);
        if days.is_none() && end.is_none() {
            return fail("cannot lookup how many days to certify for");
        }
        let dates = Dates::read(start.as_deref(), end.as_deref(), days)?;
        let public = self.key.public();
        let (file, section) = &self.extensions;
        let issuer = match self.signer.filter(|_| !own.has("selfsign")) {
            Some(own) => Issuer::of(own),
            None => Issuer {
                name: &subject,
                serial,
                key_id: Some(keys::identifier(&public)),
                others: None,
                info: &public,
                own: public == asking.info,
            },
        };
        let context = Context {
            config: file.as_ref().unwrap_or(&self.office.config),
            subject: &whole,
            info: &asking.info,
            issuer: Some(issuer),
        };
        let mut all = Vec::new();
        if let Some(name) = section {
            all = context.section(name).or_else(|why| {
                fail(format!(
                    "{why}\nError adding certificate extensions from section {name}"
                ))
            })?;
        }
        if let Some(replaces) = self.copies {
            for one in asking.extensions {
                let had = all.iter().any(|own| own.oid == one.oid);
                if !had || replaces {
                    ext::add(&mut all, Some(one));
                }
            }
        }
        // What the two names of keys below say is no news to anyone.
        let told: Vec<_> = all.iter().map(|own| own.oid.clone()).collect();
        context.identify(&mut all).or_else(fail)?;
        let draft = Draft {
            serial: &signed(serial),
            issuer: match self.signer.filter(|_| !own.has("selfsign")) {
                Some(own) => own.subject,
                None => &subject,
            },
            subject: &subject,
            dates: &dates.der(),
            info: &asking.info,
            extensions: &all,
        };
        let raw = draft.signed(self.key, self.how)?;
        let view = View::read(&raw);
        let mut view = view.ok_or_else(|| fault("The certificate does not hold"))?;
        view.extensions
            .retain(|own| told.iter().any(|oid| oid == own.oid));
        if !self.older {
            let shown = text::certificate(&view, self.parts, None);
            bu_sys::eprint!("Certificate Details:\n{}", String::from_utf8_lossy(&shown));
        }
        let left = (dates.end - make::now()).max(0) / make::DAY;
        let until = text::time(view.end, self.iso);
        bu_sys::eprintln!("Certificate is to be certified until {until} ({left} days)");
        if !own.has("batch") {
            bu_sys::eprint!("Sign the certificate? [y/n]:");
            if !agreed() {
                bu_sys::eprintln!("CERTIFICATE WILL NOT BE CERTIFIED");
                return Ok(None);
            }
        }
        bu_sys::eprintln!();
        book.entries.push(Entry {
            kind: "V".into(),
            end: self::digits(view.end),
            revoked: String::new(),
            serial: digits.into(),
            file: "unknown".into(),
            // Without a name the number stands for it.
            subject: Some(shown)
                .filter(|own| !own.is_empty())
                .unwrap_or(digits.into()),
        });
        Ok(Some(raw))
    }
}
fn told(entry: &Entry) -> String {
    let kind = match &entry.kind[..] {
        "V" => "Valid",
        "R" => "Revoked",
        _ => "Expired",
    };
    let mut out = format!("The matching entry has the following details\nType          :{kind}\n");
    if entry.kind == "R" {
        let when = entry.revoked.split(',').next().unwrap_or_default();
        out += &format!("Was revoked on:{when}\n");
    }
    out += &format!("Expires on    :{}\n", entry.end);
    let Entry {
        serial,
        file,
        subject,
        ..
    } = entry;
    out + &format!("Serial Number :{serial}\nFile name     :{file}\nSubject Name  :{subject}")
}

/// One attribute of a name.
#[derive(Clone)]
struct Part {
    oid: Vec<u8>,
    tag: u8,
    text: String,
    /// The whole of it.
    pair: Vec<u8>,
}
fn parts(name: &[u8]) -> Vec<Part> {
    let mut out = Vec::new();
    let mut own = Der::sequence(name).unwrap_or(Der(&[]));
    while let Some(raw) = own.read(49) {
        let mut set = Der(raw);
        while let Some((pair, inside)) = set.element(48) {
            let mut inside = Der(inside);
            let read = inside.oid().zip(inside.peek());
            let Some((oid, tag)) = read else {
                continue;
            };
            let text = bu_tls::x509::text(tag, inside.read(tag).unwrap_or_default());
            out.push(Part {
                oid: oid.into(),
                tag,
                text,
                pair: pair.into(),
            });
        }
    }
    out
}
fn without_mail(name: &[u8]) -> Vec<u8> {
    const MAIL: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x01";
    let mut out = Vec::new();
    let mut own = Der::sequence(name).unwrap_or(Der(&[]));
    while let Some(raw) = own.read(49) {
        let one = value(48, &value(49, raw));
        let left: Vec<u8> = parts(&one)
            .into_iter()
            .filter(|own| own.oid != MAIL)
            .flat_map(|own| own.pair)
            .collect();
        if !left.is_empty() {
            out.extend(value(49, &left));
        }
    }
    value(48, &out)
}
/// What someone else wrote, without what a terminal takes for a command.
fn clean(text: &str) -> String {
    String::from_utf8_lossy(&bu_tls::printable(text.as_bytes())).into_owned()
}
/// A name as /C=US/CN=name, the form of the database.
fn line(name: &[u8]) -> String {
    String::from_utf8_lossy(&names::SLASHES.show(name, 0)).into_owned()
}
/// The digits of a serial number, two for each byte.
fn number(raw: &[u8]) -> String {
    let zeros = raw.iter().take_while(|b| **b == 0).count();
    match raw[zeros..].is_empty() {
        true => "00".into(),
        false => text::capitals(&raw[zeros..], ""),
    }
}
/// What an INTEGER holds for a number above zero.
fn signed(raw: &[u8]) -> Vec<u8> {
    Der(&bu_cipher::der::integer(raw))
        .read(2)
        .unwrap_or(&[0])
        .to_vec()
}
/// The number after this one, without a sign.
fn after(raw: &[u8]) -> Vec<u8> {
    let own = super::x509::after(&[&[0], raw].concat());
    let zeros = own
        .iter()
        .take_while(|b| **b == 0)
        .count()
        .min(own.len() - 1);
    own[zeros..].to_vec()
}
fn beside(path: &Path, end: &str) -> PathBuf {
    let mut own = path.as_os_str().to_owned();
    own.push(end);
    own.into()
}
/// New content for a file, whose old content goes into one beside it.
fn replaced(outs: &mut Outs, path: &Path, text: &str) -> Result<()> {
    if let Ok(old) = files::read(Some(path.as_os_str())) {
        let at = outs.open("", Some(beside(path, ".old").as_os_str()))?;
        outs[at].add(old);
    }
    let at = outs.open("", Some(path.as_os_str()))?;
    outs[at].add(text);
    Ok(())
}
/// Whether the answer on standard input is yes.
fn agreed() -> bool {
    let own = bu_sys::stdin_file().and_then(files::line);
    own.is_ok_and(|own| matches!(own.0 .0.first(), Some(b'y' | b'Y')))
}

#[test]
fn lines_of_the_database() {
    let text = "V\t271230195019Z\t\t1000\tunknown\t/O=a\\\tb/CN=c\n\
                R\t20510101000000Z\t261230195033Z,keyTime,20260101000000Z\t0ABC\tunknown\t/CN=d\n";
    let entries = Book::parse(text).unwrap();
    assert_eq!(entries[0].subject, "/O=a\tb/CN=c");
    assert_eq!(
        Book {
            entries,
            unique: true
        }
        .text(),
        text
    );
    let own = Revoked::read("261230195033Z,holdInstruction,1.2.3").unwrap();
    assert_eq!(
        (own.reason, own.hold.as_deref()),
        (Some(6), Some(&[42, 3][..]))
    );
    for bad in [
        "V\t271230195019Z\t\t1000\tunknown",
        "X\t271230195019Z\t\t1000\tunknown\t/",
        "V\tnever\t\t1000\tunknown\t/",
        "V\t271230195019Z\t\t100\tunknown\t/",
        "V\t271230195019Z\t\t10zz\tunknown\t/",
        "R\t271230195019Z\t\t1000\tunknown\t/",
        "R\t271230195019Z\t271230195019Z,why\t1000\tunknown\t/",
        "R\t271230195019Z\t271230195019Z,keyTime\t1000\tunknown\t/",
    ] {
        assert!(Book::parse(bad).is_err(), "{bad}");
    }
    assert_eq!(
        [after(&[0x10, 0xff]), after(&[0x7f]), after(&[0xff])],
        [vec![0x11, 0], vec![0x80], vec![1, 0]]
    );
    assert_eq!(long_time(0), b"\x18\x0f19700101000000Z");
}

/// A run that ends when only so many of its files have their new content leaves an authority that
/// goes on: no number is given out twice, and the list knows each certificate.
#[test]
fn an_end_in_the_middle() {
    let folder = std::env::temp_dir().join(format!("openssl-ends-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    let files = bu_case::Fixture::parse(include_str!("../suite/fixtures/office.json"));
    files.unwrap().materialize(&folder).unwrap();
    let at = |name: &str| folder.join(name);
    let read = |name: &str| std::fs::read_to_string(at(name)).unwrap();
    // The names in the settings are those of files in the folder.
    let mut settings = read("ca.cnf");
    for name in [
        "index.txt",
        "ca.pem",
        "ca.key",
        "new\n",
        "serial\n",
        "crlnumber\n",
    ] {
        let whole = format!("= {}/{name}", folder.display());
        settings = settings.replace(&format!("= {name}"), &whole);
    }
    std::fs::write(at("ca.cnf"), settings).unwrap();
    // The command, which ends after so many files.
    let run = |most: usize, line: &str| {
        let args = format!("-config {0}/ca.cnf {line}", folder.display());
        let args = args.replace("@", &format!("{}/", folder.display()));
        let args: Vec<_> = args.split(' ').map(OsString::from).collect();
        files::LEFT.set(most);
        let own = main(&args);
        files::LEFT.set(usize::MAX);
        own.is_ok()
    };
    let list = || Book::parse(&read("index.txt")).unwrap();

    // The certificates that anyone can have seen, by the file or by its number in the folder.
    let mut seen: Vec<String> = Vec::new();
    let mut most = 0;
    let mut turn = 0;
    loop {
        turn += 1;
        let line =
            format!("-batch -notext -in @user.csr -subj /O=Example/CN=n{turn} -out @out{turn}.pem");
        let good = run(most, &line);
        // The one after it has nothing to put right.
        turn += 1;
        let next =
            format!("-batch -notext -in @user.csr -subj /O=Example/CN=n{turn} -out @out{turn}.pem");
        let next = format!("-updatedb {next}");
        assert!(run(usize::MAX, &next), "after {most} files");
        for turn in [turn - 1, turn] {
            let raw = keys::certificate(
                Some(at(&format!("out{turn}.pem")).as_os_str()),
                None,
                None,
                "certificate",
            );
            if let Ok(raw) = raw {
                seen.push(number(View::read(&raw).unwrap().serial));
            }
        }
        if good {
            break;
        }
        most += 1;
    }
    assert!(most >= 8, "{most} files");
    let entries = list();
    let numbers = |all: &[String]| all.iter().collect::<std::collections::HashSet<_>>().len();
    assert_eq!(numbers(&seen), seen.len());
    let listed: Vec<_> = entries.iter().map(|own| own.serial.clone()).collect();
    assert_eq!(numbers(&listed), listed.len());
    let named = std::fs::read_dir(at("new")).unwrap();
    let named = named.map(|own| own.unwrap().path());
    seen.extend(named.map(|own| own.file_stem().unwrap().to_str().unwrap().to_string()));
    assert!(seen.iter().all(|own| listed.contains(own)));

    // The same for lists, whose numbers go up.
    let mut last = 0;
    for most in 0.. {
        let good = run(most, "-gencrl -out @a.crl");
        assert!(run(usize::MAX, "-gencrl -out @b.crl"));
        for name in ["a.crl", "b.crl"] {
            let Ok(raw) = files::read(Some(at(name).as_os_str())) else {
                continue;
            };
            let raw = bu_cipher::pem::blocks(&raw).remove(0).1.unwrap();
            let list = bu_tls::x509::Listing::read(&raw).unwrap();
            let own = list.extensions.iter().find(|own| own.oid == ext::oid(20));
            let own = Der(own.unwrap().value).number().unwrap();
            assert!(own > last, "{name} after {most} files: {own}");
            last = own;
            std::fs::remove_file(at(name)).unwrap();
        }
        if good {
            break;
        }
    }
    // And for what changes the list alone: that is the old one or the new one.
    for line in ["-updatedb", "-revoke @ann.pem"] {
        let before = read("index.txt").replace("E\t210101000000Z\t\t0E", "V\t210101000000Z\t\t0E");
        for most in 0.. {
            std::fs::write(at("index.txt"), &before).unwrap();
            let good = run(most, line);
            let now = list();
            let had = |own: &Entry| now.iter().any(|new| new.serial == own.serial);
            assert!(entries.iter().all(had));
            let changed = read("index.txt") != before;
            assert!(changed || !good && run(usize::MAX, line), "{line} {most}");
            if good {
                break;
            }
        }
    }
    std::fs::remove_dir_all(&folder).unwrap();
}
