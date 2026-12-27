//! Signatures of files (draft-josefsson-sshsig-format): what makes them, and what checks them by a
//! list of allowed signers. The words of the errors are the original's.
use crate::{
    certify::{self, moment, told, Authority, By},
    fatal, load, make,
    options::Options,
    print, shown, why, Exit, Result,
};
use bu_cipher::pem;
use bu_ssh::{
    certificate::Certificate,
    config, file, granted,
    key::{self, encode, fingerprint, title, Key},
    log, patterns, revoked,
    wire::{Fields, Put},
    Kind,
};
use std::{
    ffi::OsStr,
    fs,
    io::{self, Read},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

/// What -Y asks for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Task {
    Sign,
    /// Check a signature, and whether its signer is allowed.
    Verify,
    /// Check a signature alone.
    Check,
    /// Tell for whom the signer of a signature may sign.
    Find,
    /// Tell which lines of the list are about a name.
    Match,
}
impl Task {
    pub fn named(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"sign" => Self::Sign,
            b"verify" => Self::Verify,
            b"check-novalidate" => Self::Check,
            b"find-principals" => Self::Find,
            b"match-principals" => Self::Match,
            _ => return None,
        })
    }
}

const LABEL: &str = "SSH SIGNATURE";
const MAGIC: &[u8] = b"SSHSIG";
const VERSION: u32 = 1;
/// More than any signature needs, as nobody knows yet who made it.
const MOST: u64 = 1 << 20;
/// How the original ends when -Y match-principals finds none, or cannot look.
const NONE: u8 = 210;
const CLOSED: u8 = 232;
const OPTION: u8 = 246;
const FORM: u8 = 252;

pub fn run(options: &Options, task: Task) -> Result<()> {
    let wish = &options.wish;
    let few = |what: &str| {
        log::error(&format!("Too few arguments for {what}"));
        Exit(1)
    };
    let signature = Some(&wish.authority).filter(|file| !file.as_os_str().is_empty());
    let namespace = wish.names.as_deref().filter(|name| !name.is_empty());
    match task {
        Task::Sign => {
            let namespace = namespace.ok_or_else(|| few("sign: missing namespace"))?;
            let key = options.file.as_deref();
            sign(
                options,
                namespace,
                key.ok_or_else(|| few("sign: missing key"))?,
            )
        }
        Task::Verify | Task::Check => {
            let name = match task {
                Task::Verify => "verify",
                _ => "check-novalidate",
            };
            let namespace = namespace.ok_or_else(|| few(&format!("{name}: missing namespace")))?;
            let signature =
                signature.ok_or_else(|| few(&format!("{name}: missing signature file")))?;
            let signer = match task {
                Task::Verify => {
                    let list = options.file.as_deref();
                    let list = list.ok_or_else(|| few("verify: missing allowed keys file"))?;
                    let id = wish.id.as_deref();
                    let id = id.ok_or_else(|| few("verify: missing principal identity"))?;
                    Some((list, id))
                }
                _ => None,
            };
            let done = verify(options, namespace, signature, signer);
            if done.is_err() && !options.quiet {
                print("Could not verify signature.\n")?;
            }
            done
        }
        Task::Find => {
            let signature =
                signature.ok_or_else(|| few("find-principals: missing signature file"))?;
            let list = options.file.as_deref();
            let list = list.ok_or_else(|| few("find-principals: missing allowed keys file"))?;
            find(options, signature, list).inspect_err(|_| log::plain("No principal matched."))
        }
        Task::Match => {
            let list = options.file.as_deref();
            let list = list.ok_or_else(|| few("match-principals: missing allowed keys file"))?;
            let id = wish.id.as_deref();
            let id = id.ok_or_else(|| few("match-principals: missing principal ID"))?;
            fits(options, list, id)
        }
    }
}
fn unknown(option: &[u8]) -> Exit {
    fatal(&format!("Invalid option \"{}\"", config::shown(option)))
}

/// What the key signs in place of a message: the namespace, so that a signature for one use is
/// none for another, and the hash of the message.
fn signed(namespace: &[u8], reserved: &[u8], hash: &str, digest: &[u8]) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.string(namespace);
    out.string(reserved);
    out.string(hash.as_bytes());
    out.string(digest);
    out
}
/// The hash of all that an input has.
fn hashed(name: &str, input: &mut dyn Read) -> io::Result<Vec<u8>> {
    let mut hash = bu_hash::new(name, None).ok_or_else(|| io::Error::other("no such hash"))?;
    let mut bytes = vec![0; 1 << 17];
    loop {
        match input.read(&mut bytes) {
            Ok(0) => return Ok(hash.finish()),
            Ok(size) => hash.update(&bytes[..size]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}
/// The hashes that a signature can be of.
fn known(hash: &[u8]) -> Option<&'static str> {
    let mut all = ["sha512", "sha256"].into_iter();
    all.find(|own| own.as_bytes() == hash)
}

/// Whether a file has a private key that a passphrase locks.
fn is_locked(path: &Path) -> bool {
    let text = fs::read(path).map(file::File::new);
    text.is_ok_and(|file| file.key().err() == Some(file::Stuck::Passphrase))
}
fn open(options: &Options, private: &Path) -> Result<Key> {
    let own = private.display();
    let prompt = format!("Enter passphrase for \"{own}\": ");
    let failed = format!("Load key \"{own}\"");
    load(private, options.old.as_deref(), &prompt, &failed).map(|(key, _)| key)
}
/// The key that signs, and what stands for it in the signature, which can be its certificate. A key
/// in the agent comes before one in a file, as in the original.
fn signer(options: &Options, path: &Path) -> Result<(Authority, Vec<u8>)> {
    let name = path.display().to_string();
    let mut opened = None;
    let shown = match file::public(path) {
        Ok(Some((key, _))) => key,
        // Only the passphrase shows which key it is.
        Ok(None) if !options.wish.kept && is_locked(path) => {
            let key = open(options, path)?;
            let public = key.public().to_vec();
            opened = Some(key);
            public
        }
        found => {
            let why = found.map_or_else(|error| why(&error), |_| "it has no key".into());
            return Err(fatal(&format!("Couldn't load public key {name}: {why}")));
        }
    };
    let public = key::bare(&shown);
    let agent = match certify::agent() {
        Some(Ok(agent)) => Some(agent),
        _ => None,
    };
    if agent.is_none() && options.wish.kept {
        return Err(fatal("Couldn't get agent socket"));
    }
    if let Some(mut agent) = agent {
        let held = agent.keys().unwrap_or_default();
        let has = |own: &&Vec<u8>| held.iter().any(|(key, _)| key == *own);
        let own = Some(&shown).filter(has).or(Some(&public).filter(has));
        if let Some(own) = own.cloned() {
            let by = By::Agent(agent, own);
            return Ok((Authority { public, by }, shown));
        }
    }
    if options.wish.kept {
        return Err(fatal("Couldn't find key in agent"));
    }
    // The file of a public key has the name of the private one in its own.
    let whole = path.as_os_str().as_bytes();
    let stem = whole.strip_suffix(b".pub");
    let private = stem.map(|stem| stem.strip_suffix(b"-cert").unwrap_or(stem));
    let private = Path::new(OsStr::from_bytes(private.unwrap_or(whole)));
    let none = || {
        let what = if stem.is_some() { "public key " } else { "" };
        fatal(&format!("No private key found for {what}\"{name}\""))
    };
    let mut text = fs::read(private).map_err(|_| none())?;
    let bare = key::lines(&text).any(|line| key::entry(line).is_some());
    bu_sys::wipe(&mut text);
    if bare {
        return Err(none());
    }
    let key = match opened {
        Some(key) => key,
        None => open(options, private)?,
    };
    if key.public() != public {
        let own = private.display();
        let text = format!("Public key {name} doesn't match private {own}");
        return Err(fatal(&text));
    }
    let by = By::Key(Box::new(key));
    Ok((Authority { public, by }, shown))
}

/// Sign each file, and put its signature beside it, or sign standard input.
fn sign(options: &Options, namespace: &[u8], key: &Path) -> Result<()> {
    let mut hash = "sha512";
    for option in &options.extras {
        let name = option
            .strip_prefix(b"hashalg=")
            .ok_or_else(|| unknown(option))?;
        hash = known(name).ok_or_else(|| {
            let name = config::shown(name);
            fatal(&format!("Unsupported hash algorithm \"{name}\""))
        })?;
    }
    let input = |file: &PathBuf| file.as_os_str() == "-";
    let files = &options.wish.files;
    if files.len() > 1 && files.iter().any(input) {
        return Err(fatal("Cannot sign mix of paths and standard input"));
    }
    let (mut signer, shown) = signer(options, key)?;
    let kind = bu_ssh::kind(&signer.public);
    // A key of RSA signs with the same hash as the message has, whatever -t says.
    let algorithm = match (kind, hash) {
        (Some(Kind::Rsa), "sha256") => Some("rsa-sha2-256"),
        (Some(Kind::Rsa), _) => Some("rsa-sha2-512"),
        (kind, _) => kind.and_then(|kind| kind.algorithms().split(',').next()),
    };
    let algorithm = algorithm.ok_or_else(|| fatal("the key is of no kind that signs"))?;
    let say = |text: &str| (!options.quiet).then(|| log::plain(text));
    let mut made = |name: &str, input: &mut dyn Read| {
        let failed = |why: &str| fatal(&format!("Signing {name} failed: {why}"));
        let digest = hashed(hash, input).map_err(|error| failed(&why(&error)))?;
        let signature = signer.sign(algorithm, &signed(namespace, b"", hash, &digest));
        let signature = signature.map_err(|error| failed(&error.to_string()))?;
        let mut out = MAGIC.to_vec();
        out.number(VERSION);
        for field in [&shown, namespace, b"", hash.as_bytes(), &signature] {
            out.string(field);
        }
        Ok(pem::encode_wide(LABEL, &out, 70))
    };
    if files.first().is_none_or(input) {
        say("Signing data on standard input");
        return print(&made("(stdin)", &mut io::stdin().lock())?);
    }
    for file in files {
        let name = file.display().to_string();
        let mut open = fs::File::open(file).map_err(|error| {
            let why = why(&error);
            fatal(&format!("Cannot open {name} for signing: {why}"))
        })?;
        say(&format!("Signing file {name}"));
        let text = made(&name, &mut open)?;
        let own = file::beside(file, ".sig");
        let fresh = own.symlink_metadata().is_err();
        if !fresh && !make::overwrite(&own)? {
            continue;
        }
        make::put(&own, text.as_bytes(), fresh)
            .map_err(|error| fatal(&format!("Cannot open {}: {}", own.display(), why(&error))))?;
        say(&format!("Write signature to {}", own.display()));
    }
    Ok(())
}

/// A signature, whose signer is anybody until its key was looked up.
struct Signature {
    /// The key as the signature has it, which can be a certificate.
    key: Vec<u8>,
    namespace: Vec<u8>,
    reserved: Vec<u8>,
    hash: Vec<u8>,
    own: Vec<u8>,
}
impl Signature {
    fn read(file: &Path) -> Result<Self> {
        let mut text = Vec::new();
        let read = fs::File::open(file).and_then(|file| file.take(MOST).read_to_end(&mut text));
        read.map_err(|error| {
            let why = why(&error);
            fatal(&format!("Couldn't read signature file: {why}"))
        })?;
        // Some mail programs end each line with two characters.
        text.retain(|b| *b != b'\r');
        let parse = |why: &str| fatal(&format!("Couldn't parse signature: {why}"));
        let header = format!("-----BEGIN {LABEL}-----\n");
        let footer = format!("\n-----END {LABEL}-----");
        let body = text.strip_prefix(header.as_bytes());
        let body = body.ok_or_else(|| parse("missing header"))?;
        let end = body.windows(footer.len());
        let end = end.into_iter().position(|own| own == footer.as_bytes());
        let end = end.ok_or_else(|| parse("missing footer"))?;
        let bytes = pem::decode(&body[..end]).ok_or_else(|| parse("invalid base64"))?;
        let form = |why: &str| fatal(&format!("Couldn't verify signature: {why}"));
        let fields = bytes.strip_prefix(MAGIC);
        let mut fields = Fields(fields.ok_or_else(|| form("invalid format"))?);
        match fields.number() {
            Ok(own) if own > VERSION => {
                return Err(fatal(&format!(
                    "Signature version {own} is larger than supported version {VERSION}"
                )));
            }
            _ => {}
        }
        let mut all = || -> bu_ssh::Result<Self> {
            let mut next = || fields.string().map(<[u8]>::to_vec);
            Ok(Self {
                key: next()?,
                namespace: next()?,
                reserved: next()?,
                hash: next()?,
                own: next()?,
            })
        };
        let own = all().map_err(|_| form("invalid format"))?;
        if !fields.0.is_empty() {
            return Err(form("invalid format"));
        }
        // What a certificate says counts only when its authority signed it, and not with SHA-1,
        // for which someone else can make a second certificate that fits the signature.
        if Certificate::is(&own.key) {
            let read = Certificate::read(&own.key).map_err(|_| form("invalid format"))?;
            match read.algorithm() {
                None => return Err(form("the certificate has an incorrect signature")),
                Some(b"ssh-rsa") => return Err(form("the certificate is signed with SHA-1")),
                _ => {}
            }
        } else if !key::plain(&own.key) {
            return Err(form("a key of a kind that is not supported"));
        }
        Ok(own)
    }
    fn certificate(&self) -> Option<Certificate<'_>> {
        Certificate::read(&self.key).ok()
    }
    /// Check it for the message on standard input.
    fn check(&self, namespace: &[u8]) -> Result<()> {
        let wrong = |why: &str| fatal(&format!("Couldn't verify signature: {why}"));
        if self.namespace != namespace {
            return Err(wrong("namespace does not match"));
        }
        let Some(hash) = known(&self.hash) else {
            let name = config::shown(&self.hash);
            return Err(wrong(&format!("unsupported hash algorithm \"{name}\"")));
        };
        log::debug(&format!("signature made with hash \"{hash}\""));
        let digest = hashed(hash, &mut io::stdin().lock());
        let digest = digest.map_err(|error| wrong(&why(&error)))?;
        let message = signed(namespace, &self.reserved, hash, &digest);
        match bu_ssh::is_signed(&key::bare(&self.key), &message, &self.own) {
            true => Ok(()),
            false => Err(fatal("Signature verification failed: incorrect signature")),
        }
    }
}

/// What -O says about a check: the time that counts as now, and whether to print the key.
fn how(options: &Options, prints: bool) -> Result<(u64, bool)> {
    let mut now = u64::try_from(bu_utmp::now()).unwrap_or(0);
    let mut key = false;
    for option in &options.extras {
        match option.strip_prefix(b"verify-time=") {
            Some(time) => {
                now = moment(time).ok_or_else(|| fatal("Invalid \"verify-time\" option"))?;
            }
            None if prints && option == b"print-pubkey" => key = true,
            None => return Err(unknown(option)),
        }
    }
    Ok((now, key))
}

/// Check a signature for the message on standard input, and with a list and a name, that this list
/// allows its key to sign under that name.
fn verify(
    options: &Options,
    namespace: &[u8],
    signature: &Path,
    signer: Option<(&Path, &[u8])>,
) -> Result<()> {
    let (now, prints) = how(options, true)?;
    let own = Signature::read(signature)?;
    own.check(namespace)?;
    let mark = fingerprint(&key::bare(&own.key));
    log::debug(&format!("Valid (unverified) signature from key {mark}"));
    if let Some(list) = &options.revoked {
        let name = list.display();
        let failed = |why: &str| fatal(&format!("Cannot read revoked keys \"{name}\": {why}"));
        let list = fs::read(list).map_err(|error| failed(&why(&error)))?;
        let own = revoked::holds(&list, &key::bare(&own.key), own.certificate().as_ref());
        if own.map_err(failed)? {
            log::at(log::Level::Debug3, "Key is revoked");
            return Err(Exit(255));
        }
    }
    let mut whose = String::new();
    if let Some((list, id)) = signer {
        let mut found = false;
        for line in Lines::read(list)?.all() {
            let allowed = |line: &Line| line.allows(&own, id, namespace, now);
            match line.about(Some(id)).and_then(|line| allowed(&line)) {
                Ok(true) => {
                    log::debug(&format!("{}: matched key", line.place));
                    found = true;
                    break;
                }
                Ok(false) => {}
                Err(why) => line.wrong(&why),
            }
        }
        if !found {
            return Err(Exit(255));
        }
        whose = format!(" for {}", shown(id));
    }
    if !options.quiet {
        let (namespace, title) = (shown(namespace), title(&own.key));
        print(&format!(
            "Good \"{namespace}\" signature{whose} with {title} key {mark}\n"
        ))?;
    }
    if prints {
        let kind = Fields(&own.key).string().unwrap_or_default();
        let key = [kind, b" ", &encode(&own.key)].concat();
        print(&format!("{}\n", shown(&key)))?;
    }
    Ok(())
}

/// Print the names under which a list lets the key of a signature sign. The signature itself is
/// not checked.
fn find(options: &Options, signature: &Path, list: &Path) -> Result<()> {
    let (now, _) = how(options, false)?;
    let own = Signature::read(signature)?;
    for line in Lines::read(list)?.all() {
        let names = |line: Line| -> std::result::Result<Option<String>, String> {
            let names = line.names(&own, now)?;
            Ok(names.map(|all| all.iter().map(|name| shown(name) + "\n").collect()))
        };
        match line.about(None).and_then(names) {
            Ok(Some(names)) => {
                log::debug(&format!("{}: matched key", line.place));
                return print(&names);
            }
            Ok(None) => {}
            Err(why) => line.wrong(&why),
        }
    }
    Err(Exit(255))
}

/// Print the names of each line of a list that is about this one.
fn fits(options: &Options, list: &Path, id: &[u8]) -> Result<()> {
    if let Some(option) = options.extras.first() {
        unknown(option);
        return Err(Exit(OPTION));
    }
    let none = |status| {
        log::plain("No principal matched.");
        Err(Exit(status))
    };
    let Ok(lines) = Lines::read(list) else {
        return none(CLOSED);
    };
    let mut found = String::new();
    let mut last = Ok(());
    for line in lines.all() {
        match line.about(Some(id)) {
            Ok(own) if own.is_for(id) => found += &(shown(own.names) + "\n"),
            Ok(_) => {}
            Err(why) => {
                line.wrong(&why);
                last = Err(());
            }
        }
    }
    match last {
        // What the line would have said is not known, and it could be the one that matters.
        Err(()) => none(FORM),
        Ok(()) if found.is_empty() => none(NONE),
        Ok(()) => print(&found),
    }
}

/// The text of a file of allowed signers.
struct Lines {
    name: String,
    text: Vec<u8>,
}
impl Lines {
    fn read(file: &Path) -> Result<Self> {
        let name = file.display().to_string();
        let text = fs::read(file).map_err(|error| {
            let why = why(&error);
            fatal(&format!(
                "Unable to open allowed keys file \"{name}\": {why}"
            ))
        })?;
        Ok(Self { name, text })
    }
    /// The lines that are not empty, and no comments.
    fn all(&self) -> impl Iterator<Item = Raw<'_>> {
        let lines = self.text.split(|b| *b == b'\n').map(<[u8]>::trim_ascii);
        let lines = lines.enumerate();
        let lines = lines.filter(|(_, line)| !line.is_empty() && !line.starts_with(b"#"));
        lines.map(|(at, text)| Raw {
            place: format!("{}:{}", self.name, at + 1),
            text,
        })
    }
}
/// A line as it is.
struct Raw<'a> {
    place: String,
    text: &'a [u8],
}
impl<'a> Raw<'a> {
    fn wrong(&self, why: &str) {
        log::error(&format!("{}: {why}", self.place));
    }
    /// What the line says. With a name, the rest of a line that is not about that name is of no
    /// interest, also when it is wrong: it has no key then.
    fn about(&self, id: Option<&[u8]>) -> std::result::Result<Line<'a>, String> {
        let (names, rest) = match self.text.strip_prefix(b"\"") {
            Some(text) => {
                let end = text.iter().position(|b| *b == b'"');
                let end = end.ok_or("invalid line")?;
                (&text[..end], &text[end + 1..])
            }
            None => {
                let end = self.text.iter().position(|b| b" \t\"".contains(b));
                self.text.split_at(end.unwrap_or(self.text.len()))
            }
        };
        let mut line = Line {
            names,
            key: Vec::new(),
            authority: false,
            namespaces: None,
            after: None,
            before: None,
        };
        if id.is_some_and(|id| !line.is_for(id)) {
            return Ok(line);
        }
        let rest = rest.trim_ascii();
        if rest.is_empty() {
            return Err("missing key".into());
        }
        if let Some((key, _)) = key::entry(rest) {
            line.key = key;
            return Ok(line);
        }
        let (options, rest) = granted::split(rest);
        if rest.is_empty() {
            let quotes = granted::options(options) == Err("missing end quote");
            let why = if quotes {
                "invalid options"
            } else {
                "missing key"
            };
            return Err(why.into());
        }
        let (key, _) = key::entry(rest).ok_or("invalid key")?;
        line.key = key;
        let read = line.options(options);
        read.map_err(|why| format!("bad options: {why}"))?;
        Ok(line)
    }
}
/// What a line allows: a key, or an authority whose certificates count, for some names.
struct Line<'a> {
    names: &'a [u8],
    /// None is empty, and no key is that.
    key: Vec<u8>,
    authority: bool,
    namespaces: Option<Vec<u8>>,
    after: Option<u64>,
    before: Option<u64>,
}
impl Line<'_> {
    fn options(&mut self, text: &[u8]) -> std::result::Result<(), String> {
        for (name, value) in granted::options(text)? {
            let name = name.to_ascii_lowercase();
            let name = std::str::from_utf8(&name).unwrap_or_default();
            let time = |old: Option<u64>, value: &[u8]| match old {
                Some(_) => Err(format!("multiple \"{name}\" clauses")),
                None => moment(value)
                    .map(Some)
                    .ok_or_else(|| format!("invalid \"{name}\" time")),
            };
            match (name, value) {
                ("cert-authority", None) => self.authority = true,
                ("namespaces", Some(value)) => {
                    if self.namespaces.replace(value).is_some() {
                        return Err("multiple \"namespaces\" clauses".into());
                    }
                }
                ("valid-after", Some(value)) => self.after = time(self.after, &value)?,
                ("valid-before", Some(value)) => self.before = time(self.before, &value)?,
                _ => return Err("unknown key option".into()),
            }
        }
        if self.before.is_some_and(|before| Some(before) <= self.after) {
            return Err("\"valid-before\" time is before \"valid-after\"".into());
        }
        Ok(())
    }
    fn is_for(&self, id: &[u8]) -> bool {
        patterns::list(self.names, id)
    }
    /// Whether the line is about the key of a signature, or about the authority of its certificate.
    /// It can have the certificate itself for a key, and then nothing else about that counts.
    fn is_about(&self, own: &Signature) -> bool {
        match (self.authority, own.certificate()) {
            (true, Some(certificate)) => self.key == certificate.authority,
            (true, None) => false,
            (false, _) => self.key == own.key,
        }
    }
    fn timely(&self, now: u64) -> std::result::Result<(), String> {
        let at = told(now);
        if let Some(after) = self.after.filter(|after| now < *after) {
            let after = told(after);
            return Err(format!(
                "key is not yet valid: verify time {at} < valid-after {after}"
            ));
        }
        if let Some(before) = self.before.filter(|before| now > *before) {
            let before = told(before);
            return Err(format!(
                "key has expired: verify time {at} > valid-before {before}"
            ));
        }
        Ok(())
    }
    /// Whether the key of a signature may sign for a name, or why not.
    fn allows(
        &self,
        own: &Signature,
        id: &[u8],
        namespace: &[u8],
        now: u64,
    ) -> std::result::Result<bool, String> {
        if !self.is_for(id) || !self.is_about(own) {
            return Ok(false);
        }
        if let Some(certificate) = own.certificate().filter(|_| self.authority) {
            let refusal = refusal(&certificate, now).or_else(|| {
                let named = certificate.names(id);
                (!named).then_some("Certificate invalid: name is not a listed principal".into())
            });
            if let Some(why) = refusal {
                return Err(format!("certificate not authorized: {why}"));
            }
        }
        let list = self.namespaces.as_ref();
        if list.is_some_and(|list| !patterns::list(list, namespace)) {
            let namespace = shown(namespace);
            return Err(format!(
                "key is not permitted for use in signature namespace \"{namespace}\""
            ));
        }
        self.timely(now).map(|()| true)
    }
    /// The names for which the key of a signature may sign, or None for another key. With a
    /// certificate, they are those of its names that the line has too, and does not take out.
    fn names<'a>(
        &'a self,
        own: &'a Signature,
        now: u64,
    ) -> std::result::Result<Option<Vec<&'a [u8]>>, String> {
        if !self.is_about(own) {
            return Ok(None);
        }
        self.timely(now)?;
        let names = self.names.split(|b| *b == b',');
        let Some(certificate) = own.certificate().filter(|_| self.authority) else {
            return Ok(Some(names.take_while(|name| !name.is_empty()).collect()));
        };
        let own = &certificate.principals;
        let fit = |name| own.iter().filter(move |own| patterns::matches(name, own));
        let fit = |name| fit(name).filter(|own| self.is_for(own));
        let found: Vec<_> = names.flat_map(fit).copied().collect();
        match refusal(&certificate, now).is_some() || found.is_empty() {
            true => Err("no valid principals found".into()),
            false => Ok(Some(found)),
        }
    }
}
/// Why a certificate is good for no name now.
fn refusal(certificate: &Certificate, now: u64) -> Option<String> {
    // Those that are known say who may log in, and how.
    let known: [&[u8]; 3] = [b"force-command", b"source-address", b"verify-required"];
    let mut limits = certificate.limits.iter();
    if let Some((name, _)) = limits.find(|(name, _)| !known.contains(name)) {
        let name = shown(name);
        return Some(format!(
            "Certificate has the unknown critical option {name}"
        ));
    }
    let why = match () {
        () if !certificate.user => "Certificate invalid: not a user certificate",
        () if now < certificate.after => "Certificate invalid: not yet valid",
        () if now >= certificate.before => "Certificate invalid: expired",
        () if certificate.principals.is_empty() => "Certificate lacks principal list",
        () => return None,
    };
    Some(why.into())
}
