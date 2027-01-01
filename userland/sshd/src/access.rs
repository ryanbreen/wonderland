//! Who may log in: the accounts that sshd_config(5) allows and denies, and
//! the public keys that it finds for one.
use crate::{
    file::{address, Config, Connection},
    grant::Grant,
    keys::{encode, fingerprint, rsa_bits},
    patterns,
};
use bu_ssh::{
    certificate::{plain, Certificate},
    config::shown,
    granted,
    key::{self, lines, title},
    log::debug,
    revoked,
    wire::Fields,
};
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::Read,
    net::SocketAddr,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// The largest file of an account that is read, and the largest one that the configuration names.
const MAX_KEYS: u64 = 64 << 10;
const MAX_LIST: u64 = 64 << 20;

/// Why the lists of users and groups keep a user out, as the log says it.
pub fn refusal(config: &Config, to: &Connection) -> Option<String> {
    let user = to.user.as_deref().unwrap_or_default();
    let listed = |name| {
        let entries: Vec<_> = config.every(name, Some(to)).into_iter().flatten().collect();
        let fits = |entry: &&Vec<u8>| {
            let (name, host) = patterns::split(entry);
            let client = |list| patterns::client(list, to.host(), to.address);
            patterns::list(name, user) && host.is_none_or(client)
        };
        (!entries.is_empty()).then(|| entries.iter().any(fits))
    };
    let member = |name| {
        let entries: Vec<_> = config.every(name, Some(to)).into_iter().flatten().collect();
        let fits = |entry: &&Vec<u8>| patterns::any(entry, &to.groups);
        (!entries.is_empty()).then(|| entries.iter().any(fits))
    };
    let why = if listed("denyusers") == Some(true) {
        "listed in DenyUsers"
    } else if listed("allowusers") == Some(false) {
        "not listed in AllowUsers"
    } else if member("denygroups") == Some(true) {
        "a group is listed in DenyGroups"
    } else if member("allowgroups") == Some(false) {
        "none of user's groups are listed in AllowGroups"
    } else {
        return None;
    };
    let from = to
        .host()
        .map(shown)
        .or_else(|| to.address.map(|a| a.to_string()));
    let (user, from) = (shown(user), from.unwrap_or_default());
    Some(format!("User {user} from {from} not allowed because {why}"))
}

/// The account that a file belongs to.
pub struct Owner<'a> {
    pub name: &'a str,
    pub uid: u32,
    pub home: &'a str,
}
impl Owner<'_> {
    /// A path with the tokens %%, %h, %U, and %u. Another one has no meaning,
    /// so that the path has none.
    pub fn path(&self, text: &[u8]) -> Result<PathBuf, String> {
        let path = expand(text, |letter| self.token(letter))?;
        Ok(PathBuf::from(OsString::from_vec(path)))
    }
    fn token(&self, letter: u8) -> Option<Vec<u8>> {
        Some(match letter {
            b'h' => self.home.into(),
            b'U' => self.uid.to_string().into_bytes(),
            b'u' => self.name.into(),
            _ => return None,
        })
    }
}
/// A text with what `token` says in the place of each `%` and its letter.
fn expand(text: &[u8], token: impl Fn(u8) -> Option<Vec<u8>>) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut bytes = text.iter();
    while let Some(byte) = bytes.next() {
        if *byte != b'%' {
            out.push(*byte);
            continue;
        }
        let known = match bytes.next() {
            Some(b'%') => Some(b"%".to_vec()),
            letter => letter.and_then(|letter| token(*letter)),
        };
        out.extend(known.ok_or_else(|| format!("{}: unknown token", shown(text)))?);
    }
    Ok(out)
}

/// Refuse a path that someone other than the owners could change: each part
/// of it, from the root down, must be theirs, writable by no one else, and no
/// symbolic link. A user's own group, with nobody else in it, may write to
/// what is the user's.
pub fn check_path(path: &Path, owners: [u32; 2], directory: bool) -> Result<(), String> {
    let mut full = PathBuf::new();
    let mut parts = path.components().peekable();
    if parts.peek() != Some(&Component::RootDir) {
        return Err(format!("{} is not an absolute path", path.display()));
    }
    while let Some(part) = parts.next() {
        if !matches!(part, Component::RootDir | Component::Normal(_)) {
            return Err(format!("{} is not a plain path", path.display()));
        }
        full.push(part);
        let name = full.display();
        let found = fs::symlink_metadata(&full);
        let meta = found.map_err(|e| format!("{name}: {}", bu_diag::file_error(&e)))?;
        let last = parts.peek().is_none();
        let kind = if directory || !last {
            meta.is_dir()
        } else {
            meta.is_file()
        };
        if !kind {
            return Err(format!("{name} is not the right kind of file"));
        }
        let shared = match meta.uid() {
            0 => meta.mode() & 0o022 != 0,
            _ => !bu_sys::tight(&full, &meta),
        };
        if !owners.contains(&meta.uid()) || shared {
            return Err(format!("bad ownership or modes for {name}"));
        }
    }
    Ok(())
}

/// The key of a line, and what it is good for. None when the line has no key, or an option
/// that this server does not know.
fn granted(line: &[u8]) -> Option<(Vec<u8>, Grant)> {
    if let Some(key) = key::line(line) {
        return Some((key, Grant::default()));
    }
    let (options, rest) = granted::split(line);
    Some((key::line(rest)?, Grant::read(options)?))
}

/// The text of a file. That of a user can be no link.
fn read(path: &Path, most: u64, of_user: bool) -> Result<Vec<u8>, String> {
    let name = path.display();
    let reason = |e: std::io::Error| format!("{name}: {}", bu_diag::file_error(&e));
    // The path was checked: nothing may take its place, or keep the server
    // waiting.
    let mut flags = bu_sys::OpenFlags::NONBLOCK;
    if of_user {
        flags |= bu_sys::OpenFlags::NOFOLLOW;
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags as i32)
        .open(path)
        .map_err(reason)?;
    if !file.metadata().map_err(reason)?.is_file() {
        return Err(format!("{name} is not a regular file"));
    }
    let mut text = Vec::new();
    file.take(most + 1).read_to_end(&mut text).map_err(reason)?;
    if text.len() as u64 > most {
        return Err(format!("{name} is larger than {most} bytes"));
    }
    Ok(text)
}

/// The time as 14 digits, in UTC or in the zone of the system.
fn now(utc: bool) -> String {
    let zone = match utc {
        true => bu_time::Zone::utc(),
        false => bu_utmp::zone(),
    };
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let seconds = since.map_or(0, |since| since.as_secs() as i64);
    bu_utmp::date(&zone, seconds, "%Y%m%d%H%M%S")
}

/// A key that a client offers to log in with.
pub struct Offered<'a> {
    /// The name of the signature that is to come.
    pub algorithm: &'a [u8],
    /// The key as the client sent it, which can be a certificate, and the key alone.
    pub sent: &'a [u8],
    pub key: Vec<u8>,
    pub certificate: Option<Certificate<'a>>,
}
impl<'a> Offered<'a> {
    pub fn read(algorithm: &'a [u8], sent: &'a [u8]) -> Result<Self, String> {
        let certificate = match Certificate::is(sent) {
            true => Some(Certificate::read(sent).map_err(|_| "malformed certificate")?),
            false => None,
        };
        // A certificate comes with the name of one for its signature, and nothing else does.
        if certificate.is_some() != (plain(algorithm) != algorithm) {
            return Err("the key is not of the kind that the login names".into());
        }
        let key = certificate.as_ref().map(|c| c.key.clone());
        Ok(Self {
            algorithm,
            sent,
            key: key.unwrap_or_else(|| sent.to_vec()),
            certificate,
        })
    }
    /// What a token of a command stands for, where `principals` says for which of the two.
    fn token(&self, letter: u8, principals: bool) -> Option<Vec<u8>> {
        let name = |key: &[u8]| Fields(key).string().unwrap_or_default().to_vec();
        Some(match letter {
            b'f' => fingerprint(&self.key).into_bytes(),
            b'k' => encode(self.sent),
            b't' => name(self.sent),
            _ if !principals => return None,
            letter => {
                let certificate = self.certificate.as_ref()?;
                match letter {
                    b'F' => fingerprint(certificate.authority).into_bytes(),
                    b'K' => encode(certificate.authority),
                    b'T' => name(certificate.authority),
                    b'i' => certificate.id.to_vec(),
                    b's' => certificate.serial.to_string().into_bytes(),
                    _ => return None,
                }
            }
        })
    }
}

/// A command of the configuration, ready to run.
pub struct Call {
    pub words: Vec<Vec<u8>>,
    pub user: Vec<u8>,
    /// When the login ends without it.
    pub until: Option<Instant>,
}
/// Runs a command, and hands on each line that it writes.
pub type Runner<'a> = &'a dyn Fn(&Call, &mut dyn FnMut(&[u8])) -> Result<(), String>;

/// A login with a key, and all that decides about it.
pub struct Judge<'a> {
    pub config: &'a Config,
    pub to: &'a Connection,
    pub owner: Owner<'a>,
    pub offered: Offered<'a>,
    /// This end of the connection, and the client's.
    pub ends: [SocketAddr; 2],
    pub until: Option<Instant>,
    pub run: Runner<'a>,
}
/// What a line says about a key: nothing, what it is good for, or why it is good for nothing now.
type Said = Option<Result<Grant, String>>;

impl Judge<'_> {
    /// The value of a keyword that is not `none`.
    fn named(&self, name: &str) -> Option<&[u8]> {
        let value = self.config.given(name, Some(self.to))?;
        (!value.eq_ignore_ascii_case(b"none")).then_some(value)
    }

    /// What the key is good for, as the first line that is good for it says: one of the files of
    /// AuthorizedKeysFile, then TrustedUserCAKeys for a certificate, and AuthorizedKeysCommand
    /// last, so that its program keeps nobody out who can log in without it. What kept the key
    /// out is for the log.
    pub fn grant(&self, log: &mut Vec<String>) -> Option<Grant> {
        let usual = [
            b".ssh/authorized_keys".to_vec(),
            b".ssh/authorized_keys2".to_vec(),
        ];
        let named = self.config.values("authorizedkeysfile", Some(self.to));
        for file in named.map_or(&usual[..], Vec::as_slice) {
            if file.eq_ignore_ascii_case(b"none") {
                continue;
            }
            let pattern = match self.owner.path(file) {
                Ok(path) => Path::new(self.owner.home).join(path),
                Err(why) => {
                    log.push(why);
                    continue;
                }
            };
            for path in patterns::files(&pattern) {
                debug(&format!("trying public key file {}", path.display()));
                let text = match self.own_file(&path) {
                    Ok(text) => text,
                    Err(why) => {
                        log.push(why);
                        continue;
                    }
                };
                for said in lines(&text).filter_map(|line| self.about(line)) {
                    match said {
                        Ok(grant) => {
                            let key = &self.offered.key;
                            debug(&format!(
                                "{}: matching key found: {} {}",
                                path.display(),
                                title(key),
                                fingerprint(key)
                            ));
                            return Some(grant);
                        }
                        Err(why) => log.push(format!("{}: {why}", path.display())),
                    }
                }
            }
        }
        match self.trusted(log) {
            Some(Ok(grant)) => return Some(grant),
            Some(Err(why)) => log.push(why),
            None => {}
        }
        let command = self.named("authorizedkeyscommand")?;
        self.command(command, false, &|line| self.about(line), log)
    }
    /// The text of a file that only root and the account can change.
    fn own_file(&self, path: &Path) -> Result<Vec<u8>, String> {
        check_path(path, [0, self.owner.uid], false)?;
        read(path, MAX_KEYS, true)
    }

    /// What a line of an authorized_keys file says about the key.
    fn about(&self, line: &[u8]) -> Said {
        let (known, grant) = granted(line)?;
        let Some(certificate) = &self.offered.certificate else {
            if known != self.offered.key || grant.authority {
                return None;
            }
            // The names are those of certificates, and the line is a mistake: it is not known
            // what it was to say.
            return Some(match grant.principals {
                Some(_) => Err("principals= is for the key of an authority".into()),
                None => self.now(grant),
            });
        };
        if known != certificate.authority || !grant.authority {
            return None;
        }
        // The account's own line can take a certificate for everyone. That of the system cannot.
        let user = self.owner.name.as_bytes();
        let good = match &grant.principals {
            Some(list) => list
                .split(|b| *b == b',')
                .any(|name| certificate.names(name)),
            None => certificate.principals.is_empty() || certificate.names(user),
        };
        Some(match good {
            true => self.now(grant),
            false => Err("the certificate is not for this user".into()),
        })
    }
    /// What is left of a grant for this client and at this time.
    fn now(&self, grant: Grant) -> Result<Grant, String> {
        if let Some(why) = grant.refusal(self.to, now) {
            return Err(why.into());
        }
        match &self.offered.certificate {
            Some(certificate) => grant.within(certificate, self.to.address),
            None => Ok(grant),
        }
    }

    /// What a certificate is good for by an authority of TrustedUserCAKeys. Where the account has
    /// a list of principals, the certificate has to have one of those, and otherwise the name of
    /// the user.
    fn trusted(&self, log: &mut Vec<String>) -> Said {
        let certificate = self.offered.certificate.as_ref()?;
        let path = Path::new(OsStr::from_bytes(self.named("trustedusercakeys")?));
        let text = match read(path, MAX_LIST, false) {
            Ok(text) => text,
            Err(why) => return Some(Err(why)),
        };
        // As in the original, nothing counts from a line on that is not a key.
        let mut known = lines(&text).map_while(key::line);
        if !known.any(|key| key == certificate.authority) {
            return None;
        }
        let file = self.named("authorizedprincipalsfile");
        let command = self.named("authorizedprincipalscommand");
        if file.is_none() && command.is_none() {
            return Some(match certificate.names(self.owner.name.as_bytes()) {
                true => self.now(Grant::of_certificate()),
                false => Err("the certificate is not for this user".into()),
            });
        }
        let line = |line: &[u8]| self.principal(line, certificate);
        if let Some(file) = file {
            let path = self.owner.path(file);
            let path = path.map(|path| Path::new(self.owner.home).join(path));
            match path.and_then(|path| self.own_file(&path)) {
                Ok(text) => match lines(&text).find_map(line) {
                    // The first line that has a principal of the certificate decides for the file.
                    Some(Ok(grant)) => return Some(Ok(grant)),
                    Some(Err(why)) => log.push(why),
                    None => {}
                },
                Err(why) => log.push(why),
            }
        }
        if let Some(command) = command {
            if let Some(grant) = self.command(command, true, &line, log) {
                return Some(Ok(grant));
            }
        }
        Some(Err(
            "the certificate has no principal that is listed for this user".into(),
        ))
    }
    /// What a line of AuthorizedPrincipalsFile says: options as of a key, and a principal. As in
    /// the original, the first # begins a comment, also in quotes.
    fn principal(&self, line: &[u8], certificate: &Certificate) -> Said {
        let line = line.split(|b| *b == b'#').next()?.trim_ascii();
        let at = line.iter().rposition(u8::is_ascii_whitespace);
        let (options, name) = line.split_at(at.map_or(0, |at| at + 1));
        if !certificate.names(name) {
            return None;
        }
        let grant = match options.trim_ascii() {
            b"" => Grant::default(),
            options => Grant::read(options)?,
        };
        Some(match grant.authority || grant.principals.is_some() {
            true => Err("an option of a principal is one for the key of an authority".into()),
            false => self.now(grant),
        })
    }

    /// Run a command, and ask `about` what each line says. The first that says something good
    /// counts, if the command then ends well.
    fn command(
        &self,
        line: &[u8],
        principals: bool,
        about: &dyn Fn(&[u8]) -> Said,
        log: &mut Vec<String>,
    ) -> Option<Grant> {
        let mut found = None;
        let mut each = |line: &[u8]| {
            let line = line.trim_ascii();
            if found.is_some() || line.is_empty() || line.starts_with(b"#") {
                return;
            }
            match about(line) {
                Some(Ok(grant)) => found = Some(grant),
                Some(Err(why)) => log.push(why),
                None => {}
            }
        };
        let done = self
            .call(line, principals)
            .and_then(|call| (self.run)(&call, &mut each));
        if let Err(why) = done {
            log.push(why);
            return None;
        }
        found
    }
    fn call(&self, line: &[u8], principals: bool) -> Result<Call, String> {
        let name = match principals {
            true => "authorizedprincipalscommanduser",
            false => "authorizedkeyscommanduser",
        };
        let user = self.named(name).ok_or("a command has no user to run it")?;
        let token = |letter| match letter {
            // The original has this end of the connection first, unlike its manual page.
            b'C' => {
                let end = |end: SocketAddr| format!("{} {}", address(end.ip()), end.port());
                let [own, peer] = self.ends.map(end);
                Some(format!("{own} {peer}").into_bytes())
            }
            // There are no routing domains.
            b'D' => Some(Vec::new()),
            letter => self
                .owner
                .token(letter)
                .or_else(|| self.offered.token(letter, principals)),
        };
        let words =
            bu_ssh::config::words(line).ok_or("a command with a quote that does not end")?;
        let mut words = words
            .iter()
            .map(|word| expand(word, token))
            .collect::<Result<Vec<_>, _>>()?;
        if words.len() == 1 && !principals {
            words.push(self.owner.name.into());
        }
        Ok(Call {
            words,
            user: expand(user, token)?,
            until: self.until,
        })
    }
}

/// Why no login may use the key, of all the reasons that hold whatever a file says about it.
pub fn unwanted(config: &Config, to: &Connection, offered: &Offered) -> Option<String> {
    let to = Some(to);
    if Fields(&offered.key).string().is_err() {
        return Some("malformed key".into());
    }
    if !config.says_yes("pubkeyauthentication", to) {
        return Some("PubkeyAuthentication is no".into());
    }
    let algorithm = offered.algorithm;
    if !patterns::list(config.word("pubkeyacceptedalgorithms", to), algorithm) {
        return Some(format!(
            "key type {} is not in PubkeyAcceptedAlgorithms",
            shown(algorithm)
        ));
    }
    let least = config.number("requiredrsasize", to) as usize;
    let certificate = offered.certificate.as_ref();
    for key in [Some(&offered.key[..]), certificate.map(|c| c.authority)] {
        if let Some(bits) = key.and_then(rsa_bits).filter(|bits| *bits < least) {
            return Some(format!("RSA key of {bits} bits is under RequiredRSASize"));
        }
    }
    if let Some(certificate) = certificate {
        let algorithms = config.word("casignaturealgorithms", to);
        if let Err(why) = holds(certificate, algorithms) {
            return Some(why);
        }
    }
    let file = config.given("revokedkeys", to)?;
    let path = Path::new(OsStr::from_bytes(file));
    let list = match read(path, MAX_LIST, false) {
        Ok(text) => text,
        // Without the list any key could be one of it.
        Err(why) => return Some(format!("cannot read the revoked keys: {why}")),
    };
    match revoked::holds(&list, &offered.key, certificate) {
        Ok(false) => None,
        Ok(true) => Some("key is revoked".into()),
        Err(why) => Some(format!("{}: {why}", path.display())),
    }
}
/// Whether a certificate is one of a user that its authority signed, and that is good now.
fn holds(certificate: &Certificate, algorithms: &[u8]) -> Result<(), String> {
    if !certificate.user {
        return Err("the certificate is not one of a user".into());
    }
    let algorithm = certificate.algorithm();
    let algorithm = algorithm.ok_or("the certificate has no good signature that is known here")?;
    if !patterns::list(algorithms, algorithm) {
        return Err(format!(
            "the certificate is signed with {}, which is not in CASignatureAlgorithms",
            shown(algorithm)
        ));
    }
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = since.map_or(0, |since| since.as_secs());
    match now {
        _ if now < certificate.after => Err("the certificate is not good yet".into()),
        _ if now >= certificate.before => Err("the certificate has expired".into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn config(text: &str) -> Config {
        let mut config = Config::default();
        config.file(b"c", text.as_bytes()).unwrap();
        config
    }
    fn bob() -> Connection {
        Connection {
            user: Some(b"bob".to_vec()),
            groups: vec![b"staff".to_vec(), b"dev".to_vec()],
            address: Some("10.1.1.1".parse().unwrap()),
            ..Connection::default()
        }
    }

    // Each answer is that of the original to a login of bob, who is in staff
    // and dev.
    #[test]
    fn users_and_groups_are_let_in_or_kept_out() {
        for (text, why) in [
            ("", None),
            ("AllowUsers al bob", None),
            ("AllowUsers al,b*", None),
            ("AllowUsers bob@10.0.0.0/8", None),
            (
                "AllowUsers bob@192.168.0.0/16",
                Some("not listed in AllowUsers"),
            ),
            ("AllowUsers al\nAllowUsers bob", None),
            ("AllowUsers *,!bob", Some("not listed in AllowUsers")),
            ("AllowUsers bob\nDenyUsers b?b", Some("listed in DenyUsers")),
            ("DenyUsers bob@10.1.1.1", Some("listed in DenyUsers")),
            ("DenyUsers bob@10.1.1.2", None),
            ("AllowGroups wheel dev", None),
            (
                "AllowGroups wheel",
                Some("none of user's groups are listed in AllowGroups"),
            ),
            ("DenyGroups st*", Some("a group is listed in DenyGroups")),
            ("AllowUsers al\nMatch Address 10.*\nAllowUsers bob", None),
            (
                "Match Group dev\nDenyUsers bob",
                Some("listed in DenyUsers"),
            ),
        ] {
            let why = why.map(|w| format!("User bob from 10.1.1.1 not allowed because {w}"));
            assert_eq!(refusal(&config(text), &bob()), why, "{text}");
        }
    }

    fn put(out: &mut Vec<u8>, field: &[u8]) {
        out.extend_from_slice(&(field.len() as u32).to_be_bytes());
        out.extend_from_slice(field);
    }
    fn blob(parts: &[&[u8]]) -> Vec<u8> {
        let mut out = Vec::new();
        for part in parts {
            put(&mut out, part);
        }
        out
    }
    /// One of the keys, certificates, and revocation lists that ssh-keygen made.
    pub fn made(name: &str) -> Vec<u8> {
        let text = include_str!("../../crates/bu-ssh/tests/data/certificates.txt");
        let mut lines = text.lines().filter_map(|line| line.split_once(' '));
        let (_, text) = lines.find(|(own, _)| *own == name).expect(name);
        bu_cipher::pem::decode(text.as_bytes()).unwrap()
    }
    /// What the files say about a login of bob with a key or a certificate.
    fn grant(
        text: &str,
        owner: Owner,
        to: &Connection,
        sent: &[u8],
        log: &mut Vec<String>,
    ) -> Option<Grant> {
        let name = Fields(sent).string().unwrap();
        let end = SocketAddr::new(to.address.unwrap(), 22);
        let judge = Judge {
            config: &config(text),
            to,
            owner,
            offered: Offered::read(name, sent).unwrap(),
            ends: [end; 2],
            until: None,
            // A command writes its second word, and is only good for a user of its own.
            run: &|call, each| {
                each(call.words.get(1).map_or(b"", |word| &word[..]));
                let known = call.user == b"nobody" && call.until.is_none();
                known.then_some(()).ok_or("failed".into())
            },
        };
        judge.grant(log)
    }
    fn line(key: &[u8]) -> String {
        let kind = String::from_utf8_lossy(Fields(key).string().unwrap()).into_owned();
        let text = String::from_utf8(encode(key)).unwrap();
        format!("{kind} {text} me@here\n")
    }

    #[test]
    fn keys_come_from_files_that_only_the_owner_can_change() {
        // The temporary folder has a link and shared folders above it, so the
        // files are below the working folder.
        let dir = std::env::current_dir()
            .unwrap()
            .join(format!("../target/sshd-access-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let uid = fs::metadata(&dir).unwrap().uid();
        let mode = |name: &str, mode| {
            fs::set_permissions(dir.join(name), fs::Permissions::from_mode(mode)).unwrap();
        };
        let key = blob(&[b"ssh-ed25519", &[7; 32]]);
        let other = blob(&[b"ssh-ed25519", &[8; 32]]);
        fs::create_dir_all(dir.join(".ssh")).unwrap();
        fs::write(dir.join(".ssh/authorized_keys2"), line(&key)).unwrap();
        fs::write(dir.join("bob.keys"), format!("# x\n\n{}", line(&other))).unwrap();
        symlink("bob.keys", dir.join("link")).unwrap();
        for name in ["", ".ssh"] {
            mode(name, 0o755);
        }
        mode("bob.keys", 0o644);
        mode(".ssh/authorized_keys2", 0o600);
        let owner = || Owner {
            name: "bob",
            uid,
            home: dir.to_str().unwrap(),
        };
        let finds = |text: &str, key: &[u8]| {
            let mut log = Vec::new();
            let found = grant(text, owner(), &bob(), key, &mut log);
            (found.is_some(), log.len())
        };
        assert_eq!(finds("", &key), (true, 0));
        assert_eq!(finds("", &other), (false, 0));
        assert_eq!(finds("AuthorizedKeysFile none", &key), (false, 0));
        assert_eq!(finds("AuthorizedKeysFile %u.keys", &other), (true, 0));
        assert_eq!(finds("AuthorizedKeysFile %h/*.keys", &other), (true, 0));
        assert_eq!(finds("AuthorizedKeysFile %x", &other), (false, 1));
        assert_eq!(finds("AuthorizedKeysFile link", &other), (false, 1));
        // A command that fails is no matter to someone whom a file lets in.
        let command = "AuthorizedKeysCommand /x\nAuthorizedKeysCommandUser root";
        assert_eq!(finds(command, &key), (true, 0));
        assert_eq!(finds(command, &other), (false, 1));
        // The first line that is good for the client counts. One with an unknown option is not.
        let limited = ["no-such ", "from=\"192.0.2.1\" ", "command=\"x y\" ", ""];
        let limited: String = limited
            .map(|options| format!("{options}{}", line(&key)))
            .concat();
        fs::write(dir.join("limited"), limited).unwrap();
        mode("limited", 0o644);
        let mut log = Vec::new();
        let grant = grant(
            "AuthorizedKeysFile limited",
            owner(),
            &bob(),
            &key,
            &mut log,
        )
        .unwrap();
        assert_eq!((grant.command, log.len()), (Some(b"x y".to_vec()), 1));
        mode("bob.keys", 0o664);
        assert_eq!(finds("AuthorizedKeysFile bob.keys", &other), (false, 1));
        mode(".ssh", 0o777);
        assert_eq!(finds("", &key), (false, 1));

        let refused = |text: &str, key: &[u8]| {
            let offered = Offered::read(b"ssh-ed25519", key).unwrap();
            unwanted(&config(text), &bob(), &offered).is_some()
        };
        mode("bob.keys", 0o644);
        let list = dir.join("bob.keys");
        let list = format!("RevokedKeys {}", list.display());
        assert!(refused(&list, &other) && !refused(&list, &key));
        assert!(refused("RevokedKeys /none/such", &key));
        fs::write(dir.join("bob.keys"), "not a key\n").unwrap();
        assert!(refused(&list, &key));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_kind_and_size_of_a_key_can_keep_it_out() {
        let small = blob(&[
            b"ssh-rsa",
            &[1, 0, 1],
            &[&[0, 0x80][..], &[0; 255]].concat(),
        ]);
        let ed = blob(&[b"ssh-ed25519", &[7; 32]]);
        let refused = |text: &str, key: &[u8]| {
            let algorithm = match key == small {
                true => &b"rsa-sha2-256"[..],
                false => b"ssh-ed25519",
            };
            let offered = Offered::read(algorithm, key).unwrap();
            unwanted(&config(text), &bob(), &offered).is_some()
        };
        assert!(!refused("", &small) && !refused("", &ed));
        assert!(!refused("RequiredRSASize 2048", &small));
        assert!(refused("RequiredRSASize 2049", &small));
        assert!(!refused("RequiredRSASize 2049", &ed));
        assert!(refused("PubkeyAuthentication no", &ed));
        assert!(refused(
            "PubkeyAcceptedAlgorithms ssh-ed25519,rsa-sha2-512",
            &small
        ));
        assert!(refused("PubkeyAcceptedAlgorithms rsa-sha2-*", &ed));
        assert!(refused("Match User bob\nPubkeyAuthentication no", &ed));
        assert!(!refused("Match User al\nPubkeyAuthentication no", &ed));
        assert!(refused("", b"\0\0"));
    }

    // Each answer is that of the original to the same login.
    #[test]
    fn certificates_are_good_for_what_they_name() {
        let kept = |text: &str, sent: &[u8]| {
            let offered = Offered::read(Fields(sent).string().unwrap(), sent).unwrap();
            unwanted(&config(text), &bob(), &offered)
        };
        for (name, why) in [
            ("ok", None),
            ("byec", None),
            ("host", Some("the certificate is not one of a user")),
            ("old", Some("the certificate has expired")),
            ("new", Some("the certificate is not good yet")),
            (
                "byrsa1",
                Some(
                    "the certificate is signed with ssh-rsa, which is not in CASignatureAlgorithms",
                ),
            ),
        ] {
            assert_eq!(kept("", &made(name)).as_deref(), why, "{name}");
        }
        assert!(kept("CASignatureAlgorithms +ssh-rsa", &made("byrsa1")).is_none());
        let ok = made("ok");
        assert!(kept("CASignatureAlgorithms rsa-sha2-512", &ok).is_some());
        assert!(kept("PubkeyAcceptedAlgorithms ssh-ed25519", &ok).is_some());
        assert!(Offered::read(b"ssh-ed25519", &ok).is_err());
        // Another name than the one that was signed.
        let mut changed = ok.clone();
        let at = ok.windows(3).position(|w| w == b"bob").unwrap();
        changed[at] = b'r';
        assert!(kept("", &changed).is_some());

        let dir = std::env::current_dir().unwrap();
        let dir = dir.join(format!("../target/sshd-principals-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        let uid = fs::metadata(&dir).unwrap().uid();
        let ask_from = |address: &str, text: &str, name: &str| {
            let owner = Owner {
                name: "bob",
                uid,
                home: dir.to_str().unwrap(),
            };
            let text = text.replace("DIR", dir.to_str().unwrap());
            let to = Connection {
                address: Some(address.parse().unwrap()),
                ..bob()
            };
            grant(&text, owner, &to, &made(name), &mut Vec::new())
        };
        let ask = |text: &str, name: &str| ask_from("10.1.1.1", text, name);
        let put = |name: &str, text: &str| {
            fs::write(dir.join(name), text).unwrap();
            fs::set_permissions(dir.join(name), fs::Permissions::from_mode(0o644)).unwrap();
        };
        let ca = line(&made("ca"));
        put("cas", &ca);
        let system = "AuthorizedKeysFile keys\nTrustedUserCAKeys DIR/cas\n";
        for (name, good) in [
            ("ok", true),
            ("two", true),
            ("none", false),
            ("by2", false),
            ("far", true),
            ("crit", false),
            ("ext", true),
            ("u_ed25519", false),
        ] {
            assert_eq!(ask(system, name).is_some(), good, "{name}");
        }
        // Data that is no string does harm only to what is known here.
        put("own", &line(&made("own")));
        for (name, good) in [
            ("x-raw", true),
            ("x-twice", true),
            ("x-ptyraw", false),
            ("x-fcraw", false),
            ("x-fctail", false),
            ("x-fc2", false),
        ] {
            let system = system.replace("cas", "own");
            assert_eq!(ask(&system, name).is_some(), good, "{name}");
        }
        assert!(ask_from("127.0.0.1", system, "far").is_none());
        assert!(ask_from("127.0.0.1", system, "near").is_some());
        // A command says the same as a file, when it ends well.
        let command = |args: &str, user: &str| {
            let text = "AuthorizedKeysFile none\nAuthorizedKeysCommand /x";
            let text = format!("{text} {args}\nAuthorizedKeysCommandUser {user}");
            ask(&text, "u_ed25519").is_some()
        };
        assert!(command("\"%t %k\"", "nobody"));
        assert!(!command("\"%t %k\"", "root"));
        assert!(!command("\"%t %k\" %i", "nobody"));
        let forced = ask(system, "force").unwrap();
        assert!(forced.command.unwrap().starts_with(b"echo by cert"));
        assert!(!ask(system, "nopty").unwrap().terminal);
        assert!(ask(system, "ok").unwrap().terminal);
        // The lines of an account, which can say more, or less, than the list of the system.
        let listed = format!("{system}AuthorizedPrincipalsFile principals");
        for (keys, principals, name, good) in [
            ("", "bob\n", "ok", true),
            ("", "x\n", "ok", false),
            ("", "x\n", "two", true),
            ("", "from=\"192.0.2.1\" bob\nx\n", "two", false),
            ("", "bob # production account\n", "ok", true),
            ("", "no-pty bob#x\n", "ok", true),
            ("", "x # bob\n", "ok", false),
            ("", "cert-authority bob\n", "ok", false),
            ("", "", "ok", false),
            (&ca[..], "", "ok", false),
            (&format!("cert-authority {ca}"), "", "ok", true),
            (&format!("cert-authority {ca}"), "", "none", true),
            (&format!("cert-authority {ca}"), "", "by2", false),
            (
                &format!("cert-authority,principals=\"al,x\" {ca}"),
                "",
                "ok",
                false,
            ),
            (
                &format!("cert-authority,principals=\"al,x\" {ca}"),
                "",
                "two",
                true,
            ),
            (
                &format!("cert-authority,command=\"echo\" {ca}"),
                "",
                "force",
                false,
            ),
            (&format!("cert-authority {ca}"), "", "ca", false),
        ] {
            put("keys", keys);
            put("principals", principals);
            let found = ask(&listed, name).is_some();
            assert_eq!(found, good, "{keys}{principals}{name}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
