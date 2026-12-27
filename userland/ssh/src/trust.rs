//! Whether the key that a host has shown is the right one. The files of known hosts say so, and
//! for a new host the user does.
use crate::{
    ask::ask,
    config::absent,
    log,
    options::{Exit, Plan},
    reach::Peer,
};
use bu_ssh::{
    certificate::{self, Certificate},
    config::shown,
    key::{encode, fingerprint, old_fingerprint, title},
    kind,
    known::{hashed, Line, Mark},
    revoked, rsa_bits, Kind,
};
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// A line of a file of known hosts, and where it is.
struct Entry {
    line: Line,
    file: PathBuf,
    at: usize,
    /// The file is one of the user's.
    own: bool,
}
/// What a server has beside the keys in the user's files: keys that it says it has, and lines
/// about keys that it has no more.
pub struct News {
    pub keys: Vec<Vec<u8>>,
    gone: Vec<(PathBuf, usize)>,
}
impl News {
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty() && self.gone.is_empty()
    }
}
/// All that the files say.
#[derive(Default)]
pub struct Book {
    entries: Vec<Entry>,
    /// The name of the host in the files, with its port unless that is the usual one, and the
    /// name alone.
    whole: String,
    bare: String,
    /// Where new keys go. "none" is no file.
    first: Option<PathBuf>,
}
/// What the files say about one key.
enum Found<'a> {
    Known(&'a Entry),
    /// The host has another key.
    Changed(&'a Entry),
    Unknown,
    Revoked,
}
/// The host is the right one, or the user wants to go on all the same.
#[derive(Default)]
pub struct Trusted {
    /// The host may ask for passwords. One that could be an impostor may not.
    pub sure: bool,
    /// The key is one that the user's file has for this very host, so that the host can say which
    /// other keys it has.
    pub updates: bool,
}
const SURE: Trusted = Trusted {
    sure: true,
    updates: false,
};

fn failed() -> Exit {
    log::error("Host key verification failed.");
    Exit(255)
}
/// A fingerprint with the hash of FingerprintHash.
pub fn print(plan: &Plan, key: &[u8]) -> String {
    let name = plan.settings.text("fingerprinthash");
    let bits = match &*name {
        "MD5" => return old_fingerprint(key),
        "SHA256" => return fingerprint(key),
        "SHA1" => 160,
        "SHA384" => 384,
        _ => 512,
    };
    let text = encode(&bu_cipher::hash(bits, key));
    let text = String::from_utf8_lossy(&text);
    format!("{name}:{}", text.trim_end_matches('='))
}

impl Book {
    pub fn read(plan: &Plan) -> Self {
        let settings = &plan.settings;
        let name = match settings.some("hostkeyalias") {
            Some(alias) => alias,
            None => settings.word("hostname"),
        };
        let bare = String::from_utf8_lossy(name).to_ascii_lowercase();
        let port = settings.number("port");
        let whole = match port == 22 || settings.some("hostkeyalias").is_some() {
            true => bare.clone(),
            false => format!("[{bare}]:{port}"),
        };
        let usual = settings.word("globalknownhostsfile").to_vec();
        let global: Vec<Vec<u8>> = match settings.has("globalknownhostsfile") {
            true => settings.all("globalknownhostsfile").to_vec(),
            false => usual.split(|b| *b == b' ').map(<[u8]>::to_vec).collect(),
        };
        let paths = |list: &[Vec<u8>]| -> Vec<PathBuf> {
            let list = list.iter().filter(|name| *name != b"none");
            list.map(|name| PathBuf::from(bu_sys::os_str(name)))
                .collect()
        };
        let own = paths(settings.all("userknownhostsfile"));
        let mut entries = Vec::new();
        let global = paths(&global);
        let all = own.iter().map(|file| (file, true));
        for (file, own) in all.chain(global.iter().map(|file| (file, false))) {
            match fs::read(file) {
                Ok(text) => entries.extend(lines(file, own, &text)),
                Err(error) => {
                    let why = bu_diag::file_error(&error);
                    let line = format!("known hosts: {}: {why}", file.display());
                    match absent(&error) {
                        true => log::debug(&line),
                        false => log::error(&line),
                    }
                }
            }
        }
        Self {
            entries,
            whole,
            bare,
            first: own.into_iter().next(),
        }
    }
    /// The entries about a name, without those that only take keys away.
    fn about(&self, name: &str) -> Vec<&Entry> {
        let all = self.entries.iter();
        all.filter(|entry| entry.line.mark != Mark::Revoked && entry.line.names(name))
            .collect()
    }
    /// The names of signatures in the order in which to ask for them: those first for which a key
    /// of the host is known, so that a host with several shows that one.
    pub fn order(&self, all: Vec<&'static str>) -> Vec<&'static str> {
        let mut about = self.about(&self.whole);
        if about.is_empty() {
            about = self.about(&self.bare);
        }
        let signs = about.iter().any(|entry| entry.line.mark == Mark::Authority);
        let plain = about
            .iter()
            .filter(|entry| entry.line.mark == Mark::None)
            .filter_map(|entry| kind(&entry.line.key));
        let kinds: Vec<Kind> = plain.collect();
        let known = |name: &&str| match name.ends_with(certificate::MARK) {
            true => signs,
            false => kinds
                .iter()
                .any(|kind| kind.algorithms().split(',').any(|own| own == *name)),
        };
        let (mut first, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(known);
        first.extend(rest);
        first
    }
    /// Look for a key with this mark under one name.
    fn look(&self, name: &str, key: &[u8], mark: Mark) -> Found<'_> {
        let gone = |entry: &&Entry| {
            entry.line.mark == Mark::Revoked && entry.line.key == key && entry.line.names(name)
        };
        if self.entries.iter().any(|entry| gone(&entry)) {
            return Found::Revoked;
        }
        let about = self.about(name);
        let about: Vec<_> = about
            .into_iter()
            .filter(|entry| entry.line.mark == mark)
            .collect();
        if let Some(own) = about.iter().find(|entry| entry.line.key == key) {
            return Found::Known(own);
        }
        // One of the same kind says more about what changed.
        let like = about.iter().find(|e| kind(&e.line.key) == kind(key));
        match like.or(about.first()) {
            Some(other) if mark == Mark::None => Found::Changed(other),
            _ => Found::Unknown,
        }
    }
    /// The same under the name with the port, and then under the one without. A host that only the
    /// second one says something about can be another one, so that no key of it is wrong there.
    fn search(&self, key: &[u8], mark: Mark) -> Found<'_> {
        match self.look(&self.whole, key, mark) {
            Found::Unknown if self.whole != self.bare => {
                log::debug("checking without port identifier");
                match self.look(&self.bare, key, mark) {
                    Found::Changed(_) => Found::Unknown,
                    found => found,
                }
            }
            found => found,
        }
    }
    /// Whether an entry of the user has the name of this host, and no pattern that others fit too.
    fn exact(&self, entry: &Entry) -> bool {
        let hosts = &entry.line.hosts;
        let same = |name: &[u8]| name.eq_ignore_ascii_case(self.whole.as_bytes());
        entry.own
            && entry.line.names(&self.whole)
            && (hosts.starts_with(b"|") || hosts.split(|b| *b == b',').any(same))
    }
    /// The other places where the files have this key.
    fn others(&self, plan: &Plan, key: &[u8]) -> Vec<String> {
        let home = Path::new(bu_sys::os_str(&plan.facts.home));
        let same = |entry: &&Entry| entry.line.mark == Mark::None && entry.line.key == key;
        let all = self.entries.iter().filter(same).map(|entry| {
            let file = match entry.file.strip_prefix(home) {
                Ok(rest) => format!("~/{}", rest.display()),
                Err(_) => entry.file.display().to_string(),
            };
            let hosts = match entry.line.hosts.starts_with(b"|") {
                true => "[hashed name]".into(),
                false => shown(&entry.line.hosts),
            };
            format!("{file}:{}: {hosts}", entry.at)
        });
        all.collect()
    }

    /// Put keys behind the others in the user's first file. One write at its end does it: other
    /// programs add their lines without our lock, and those stay.
    pub fn add(&self, plan: &Plan, keys: &[&[u8]]) -> io::Result<()> {
        let Some(file) = &self.first else {
            return Err(io::ErrorKind::NotFound.into());
        };
        let home = Path::new(bu_sys::os_str(&plan.facts.home)).join(".ssh");
        if file.starts_with(&home) && !home.exists() {
            DirBuilder::new().mode(0o700).create(&home)?;
        }
        let mut options = File::options();
        let options = options.read(true).append(true).create(true).mode(0o644);
        let mut open = locked(file, options)?;
        let mut before = Vec::new();
        open.read_to_end(&mut before)?;
        let mut text = Vec::new();
        if before.last().is_some_and(|b| *b != b'\n') {
            text.push(b'\n');
        }
        // Another ssh to this host can have been faster.
        let there = lines(file, true, &before);
        let has = |key: &[u8]| {
            let mut own = there.iter().filter(|entry| self.exact(entry));
            own.any(|entry| entry.line.mark == Mark::None && entry.line.key == key)
        };
        for key in keys.iter().filter(|key| !has(key)) {
            text.extend(self.entry(plan, key)?);
        }
        open.write_all(&text)
    }
    /// Compare the keys that a server says it has with those that the user's files have for it.
    pub fn news(&self, plan: &Plan, offered: &[&[u8]]) -> News {
        let least = plan.settings.number("requiredrsasize") as usize;
        let allowed = plan.settings.list("hostkeyalgorithms");
        let good = |key: &&[u8]| {
            let kind = kind(key);
            let known = kind.is_some_and(|kind| {
                let mut own = kind.algorithms().split(',');
                own.any(|name| allowed.contains(&name))
            });
            let revoked = matches!(self.search(key, Mark::None), Found::Revoked);
            known && !revoked && rsa_bits(key).is_none_or(|bits| bits >= least)
        };
        let own = self.entries.iter().filter(|entry| self.exact(entry));
        // A mark of the user for this very host is about more than its keys of today.
        if own.clone().any(|entry| entry.line.mark != Mark::None) {
            return News {
                keys: Vec::new(),
                gone: Vec::new(),
            };
        }
        let has = |key: &[u8]| own.clone().any(|entry| entry.line.key == key);
        let mut keys: Vec<Vec<u8>> = Vec::new();
        for key in offered.iter().filter(|key| good(key) && !has(key)) {
            if !keys.iter().any(|own| own == key) {
                keys.push(key.to_vec());
            }
        }
        // A line that other hosts have too stays.
        let alone = own.filter(|entry| !entry.line.hosts.contains(&b','));
        let gone = alone.filter(|entry| !offered.contains(&&entry.line.key[..]));
        News {
            keys,
            gone: gone.map(|entry| (entry.file.clone(), entry.at)).collect(),
        }
    }
    /// Take the old lines out of the user's files, and put the new keys in.
    pub fn learn(&self, plan: &Plan, news: &News) -> io::Result<()> {
        let mut files: Vec<&PathBuf> = news.gone.iter().map(|(file, _)| file).collect();
        files.dedup();
        for file in files {
            let whole = fs::canonicalize(file)?;
            // Another ssh can have changed the file in the meantime, so the lines are looked for.
            let old = |line: &[u8]| {
                Line::read(line).is_some_and(|line| {
                    self.entries.iter().any(|entry| {
                        news.gone
                            .iter()
                            .any(|(own, at)| *own == entry.file && *at == entry.at)
                            && entry.file == *file
                            && entry.line.hosts == line.hosts
                            && entry.line.key == line.key
                            && entry.line.mark == line.mark
                    })
                })
            };
            // What others add from here on waits until the new file is there.
            let mut open = locked(&whole, File::options().read(true))?;
            let mut text = Vec::new();
            open.read_to_end(&mut text)?;
            let kept = text.split_inclusive(|b| *b == b'\n');
            let kept: Vec<u8> = kept.filter(|line| !old(line)).collect::<Vec<_>>().concat();
            let status = open.metadata()?;
            let mut name = whole.clone().into_os_string();
            name.push(format!(
                ".{:016x}",
                u64::from_ne_bytes(bu_cipher::random::<8>()?)
            ));
            let done = File::options()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&name)
                .and_then(|mut new| {
                    new.write_all(&kept)?;
                    new.set_permissions(status.permissions())?;
                    new.sync_all()?;
                    // The original adds lines without the lock. The old keys stay for now then.
                    // One that comes between this look and the new name is lost, as ssh(1) says.
                    match fs::read(&whole)? == text {
                        true => fs::rename(&name, &whole),
                        false => Err(io::ErrorKind::ResourceBusy.into()),
                    }
                });
            if done.is_err() {
                let _ = fs::remove_file(&name);
            }
            done?;
        }
        if news.keys.is_empty() {
            return Ok(());
        }
        let keys: Vec<&[u8]> = news.keys.iter().map(|key| &key[..]).collect();
        self.add(plan, &keys)
    }
    /// The line for a key.
    fn entry(&self, plan: &Plan, key: &[u8]) -> io::Result<Vec<u8>> {
        let name = match plan.settings.yes("hashknownhosts") {
            true => hashed(&self.whole, &bu_cipher::random::<20>()?),
            false => self.whole.clone(),
        };
        let kind = bu_ssh::wire::Fields(key).string().unwrap_or_default();
        Ok([name.as_bytes(), b" ", kind, b" ", &encode(key), b"\n"].concat())
    }
}
/// Open a file of known hosts that no other ssh changes until this one lets go of it.
fn locked(file: &Path, options: &OpenOptions) -> io::Result<File> {
    /// Nobody needs the lock for longer than it takes to write the file.
    const MOST: Duration = Duration::from_secs(10);
    let since = Instant::now();
    loop {
        let open = options.open(file)?;
        match bu_sys::lock_exclusive(open.as_fd()) {
            Ok(()) => {
                // The one that had it can have put another file in the place of this one.
                let (own, now) = (open.metadata()?, fs::metadata(file));
                if now.is_ok_and(|now| (now.dev(), now.ino()) == (own.dev(), own.ino())) {
                    return Ok(open);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            // Some file systems have no locks.
            Err(_) => return Ok(open),
        }
        if since.elapsed() > MOST {
            return Err(io::ErrorKind::ResourceBusy.into());
        }
        sleep(Duration::from_millis(5));
    }
}
fn lines(file: &Path, own: bool, text: &[u8]) -> Vec<Entry> {
    let all = text.split(|b| *b == b'\n').enumerate();
    all.filter_map(|(at, text)| {
        Some(Entry {
            line: Line::read(text)?,
            file: file.to_path_buf(),
            at: at + 1,
            own,
        })
    })
    .collect()
}

/// Why a certificate is not good for this host.
fn flaw(plan: &Plan, book: &Book, certificate: &Certificate) -> Option<&'static str> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |now| now.as_secs());
    let allowed = plan.settings.list("casignaturealgorithms");
    let signed = certificate
        .algorithm()
        .map(|name| allowed.iter().any(|own| own.as_bytes() == name));
    // One without names is for every host.
    let listed = certificate.principals.is_empty() || certificate.names(book.bare.as_bytes());
    Some(match signed {
        None => "Certificate invalid: its signature is wrong",
        Some(false) => "Certificate signed with disallowed algorithm",
        _ if !certificate.host => "Certificate invalid: not a host certificate",
        _ if now < certificate.after => "Certificate invalid: not yet valid",
        _ if now >= certificate.before => "Certificate invalid: expired",
        _ if !certificate.limits.is_empty() => "Certificate contains unsupported critical options",
        _ if !listed => "Certificate invalid: name is not a listed principal",
        _ => return None,
    })
}

/// Look at the key that a host signed the exchange with.
pub fn check(plan: &Plan, book: &Book, peer: &Peer, key: &[u8]) -> Result<Trusted, Exit> {
    let settings = &plan.settings;
    let certificate = match Certificate::is(key) {
        true => Some(Certificate::read(key).map_err(|_| failed())?),
        false => None,
    };
    let plain = certificate.as_ref().map_or(key, |own| &own.key);
    log::debug(&format!(
        "Server host key: {} {}",
        title(key),
        print(plan, plain)
    ));
    if rsa_bits(plain).is_some_and(|bits| bits < settings.number("requiredrsasize") as usize) {
        log::error("Bad server host key: Invalid key length");
        return Err(Exit(255));
    }
    if let Some(name) = settings.some("revokedhostkeys") {
        let file = Path::new(bu_sys::os_str(name));
        let host = format!("host key {} {}", title(plain), print(plan, plain));
        let list = fs::read(file).map_err(|error| bu_diag::file_error(&error).to_string());
        let holds =
            |list: Vec<u8>| revoked::holds(&list, plain, certificate.as_ref()).map_err(Into::into);
        match list.and_then(holds) {
            Ok(false) => {}
            Ok(true) => {
                let host = host.replacen('h', "H", 1);
                log::error(&format!("{host} revoked by file {}", file.display()));
                return Err(failed());
            }
            Err(why) => {
                let file = file.display();
                log::error(&format!(
                    "Error checking {host} in revoked keys file {file}: {why}"
                ));
                return Err(failed());
            }
        }
    }
    let near = peer
        .address
        .is_some_and(|address| address.ip().to_canonical().is_loopback());
    if near && settings.yes("nohostauthenticationforlocalhost") {
        log::debug("Forcing accepting of host key for loopback/localhost.");
        return Ok(SURE);
    }
    let strict = settings.word("stricthostkeychecking");
    let loose = strict == b"false";

    let mut made = plain;
    if let Some(certificate) = &certificate {
        match book.search(certificate.authority, Mark::Authority) {
            Found::Revoked => made = key,
            Found::Known(entry) => match flaw(plan, book, certificate) {
                None if !matches!(book.search(plain, Mark::None), Found::Revoked) => {
                    log::debug(&format!(
                        "Host '{}' is known and matches the {} host certificate.",
                        book.whole,
                        title(key)
                    ));
                    log::debug(&format!(
                        "Found CA key in {}:{}",
                        entry.file.display(),
                        entry.at
                    ));
                    return Ok(SURE);
                }
                None => {}
                Some(why) => {
                    log::error(why);
                    if !loose {
                        return Err(failed());
                    }
                }
            },
            _ => log::debug("No matching CA found. Retry with plain key"),
        }
    }
    let found = match made == plain {
        true => book.search(plain, Mark::None),
        false => Found::Revoked,
    };
    let name = &book.whole;
    let kind = title(made);
    match found {
        Found::Known(entry) => {
            log::debug(&format!(
                "Host '{name}' is known and matches the {kind} host key."
            ));
            log::debug(&format!(
                "Found key in {}:{}",
                entry.file.display(),
                entry.at
            ));
            Ok(Trusted {
                sure: true,
                updates: book.exact(entry),
            })
        }
        Found::Unknown => new(plan, book, peer, plain),
        Found::Changed(entry) => {
            changed(plan, book, plain, entry);
            untrusted(plan, loose, || {
                format!("Host key for {name} has changed and you have requested strict checking.")
            })
        }
        Found::Revoked => {
            for line in [
                BAR,
                "@       WARNING: REVOKED HOST KEY DETECTED!               @",
                BAR,
                &format!("The {kind} host key for {name} is marked as revoked."),
                "This could mean that a stolen key is being used to",
                "impersonate this host.",
            ] {
                log::error(line);
            }
            untrusted(plan, loose, || {
                format!(
                    "{kind} host key for {name} was revoked and you have requested strict checking."
                )
            })
        }
    }
}
const BAR: &str = "@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@";

/// Tell the user that the host has another key now.
fn changed(plan: &Plan, book: &Book, key: &[u8], entry: &Entry) {
    let file = entry.file.display();
    for line in [
        BAR,
        "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @",
        BAR,
        "IT IS POSSIBLE THAT SOMEONE IS DOING SOMETHING NASTY!",
        "Someone could be eavesdropping on you right now (man-in-the-middle attack)!",
        "It is also possible that a host key has just been changed.",
        &format!(
            "The fingerprint for the {} key sent by the remote host is\n{}.",
            title(key),
            print(plan, key)
        ),
        "Please contact your system administrator.",
        &format!("Add correct host key in {file} to get rid of this message."),
        &format!(
            "Offending {} key in {file}:{}",
            title(&entry.line.key),
            entry.at
        ),
        "  remove with:",
        &format!("  ssh-keygen -f '{file}' -R '{}'", book.whole),
    ] {
        log::error(line);
    }
}
/// Go on with a host that is not to be trusted only if the user wants that, and then without
/// telling it any secret.
fn untrusted(plan: &Plan, loose: bool, why: impl Fn() -> String) -> Result<Trusted, Exit> {
    if !loose {
        log::error(&why());
        return Err(failed());
    }
    let settings = &plan.settings;
    for (name, what) in [
        ("passwordauthentication", "Password authentication"),
        (
            "kbdinteractiveauthentication",
            "Keyboard-interactive authentication",
        ),
    ] {
        if settings.yes(name) {
            log::error(&format!(
                "{what} is disabled to avoid man-in-the-middle attacks."
            ));
        }
    }
    if settings.yes("forwardagent") || settings.word("forwardagent").len() > 3 {
        log::error("Agent forwarding is disabled to avoid man-in-the-middle attacks.");
    }
    if !settings.forwards.is_empty() {
        log::error("Port forwarding is disabled to avoid man-in-the-middle attacks.");
    }
    if settings.word("updatehostkeys") != b"false" {
        log::error("UpdateHostkeys is disabled because the host key is not trusted.");
    }
    Ok(Trusted::default())
}

/// A host that the files say nothing about.
fn new(plan: &Plan, book: &Book, peer: &Peer, key: &[u8]) -> Result<Trusted, Exit> {
    let settings = &plan.settings;
    let (name, kind) = (&book.whole, title(key));
    let mut trusted = SURE;
    match settings.word("stricthostkeychecking") {
        b"true" => {
            log::error(&format!(
                "No {kind} host key is known for {name} and you have requested strict checking."
            ));
            return Err(failed());
        }
        b"ask" => {
            if settings.yes("batchmode") || !confirmed(plan, book, peer, key) {
                return Err(failed());
            }
            trusted.updates = true;
        }
        _ => {}
    }
    let Some(file) = &book.first else {
        return Err(failed());
    };
    match book.add(plan, &[key]) {
        Ok(()) => log::info(&format!(
            "Warning: Permanently added '{name}' ({kind}) to the list of known hosts."
        )),
        Err(_) => {
            trusted.updates = false;
            log::error(&format!(
                "Failed to add the host to the list of known hosts ({}).",
                file.display()
            ));
        }
    }
    Ok(trusted)
}
/// Ask the user whether this is the key of the host.
fn confirmed(plan: &Plan, book: &Book, peer: &Peer, key: &[u8]) -> bool {
    /// How many other names are shown.
    const SHOWN: usize = 8;
    if book.first.is_none() {
        return false;
    }
    let port = plan.settings.number("port");
    let address = match peer.address {
        Some(address) if port != 22 => format!("[{}]:{port}", address.ip()),
        Some(address) => address.ip().to_string(),
        None => "<no hostip for proxy command>".into(),
    };
    let print = print(plan, key);
    let others = book.others(plan, key);
    let known = match others.len() {
        0 => "This key is not known by any other names.\n".into(),
        count => {
            let mut text =
                String::from("This host key is known by the following other names/addresses:\n");
            for one in others.iter().take(SHOWN) {
                text += &format!("    {one}\n");
            }
            if count > SHOWN {
                text += &format!("    ({} additional names omitted)\n", count - SHOWN);
            }
            text
        }
    };
    let mut prompt = format!(
        "The authenticity of host '{} ({address})' can't be established.\n\
         {} key fingerprint is {print}.\n{known}\
         Are you sure you want to continue connecting (yes/no/[fingerprint])? ",
        book.whole,
        title(key)
    );
    while let Some(answer) = ask(&prompt, true) {
        let answer = answer.trim_ascii();
        if answer.eq_ignore_ascii_case(b"yes") || answer == print.as_bytes() {
            return true;
        }
        if answer.is_empty() || answer.eq_ignore_ascii_case(b"no") {
            return false;
        }
        prompt = "Please type 'yes', 'no' or the fingerprint: ".into();
    }
    false
}
