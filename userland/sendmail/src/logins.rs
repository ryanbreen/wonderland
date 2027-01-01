//! Who may log in at the mail server: the accounts of this host, and the names in
//! /etc/mail/logins, which have passwords of their own for mail. The process of a client has no
//! rights, so another one, which keeps those of root, hears each login and answers for it.
use crate::{
    address, elevated, said,
    sasl::{self, Exchange, Keys, Lock, Turn, Way},
};
use bu_accounts::{parse::PasswordAge, Database};
use bu_login::{
    input::{Input, Stop},
    session, su,
};
use bu_pam::{Code, Ended, Flags, Handle, Item, Talk};
use bu_sys::{
    accounts::session::Secret,
    shell::{self, Fork},
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, PipeWriter, Read, Write},
    net::IpAddr,
    os::{
        fd::AsFd,
        unix::{
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
            net::UnixStream,
        },
    },
    path::{Path, PathBuf},
    process::exit,
    time::{Duration, Instant},
};

pub const FILE: &str = "/etc/mail/logins";
/// What a wrong login writes to the server that started all of it, and what one that worked does, before
/// the name and the end of the line.
pub const MARK: &[u8] = b"!\n";
pub const GOOD: u8 = b'+';
/// The longest name that a login can have in the file, and that the server remembers.
pub const NAME: usize = 255;
/// The size of the secret that decides about the names that are not in the file.
const SEED: usize = 32;
/// How long each refusal takes at least, and how many of them one connection gets.
const PAUSE: Duration = Duration::from_millis(if cfg!(test) { 50 } else { 3000 });
const FAILURES: usize = 3;
/// How long the process of a client waits for an answer.
const PATIENCE: Duration = Duration::from_secs(120);
/// The largest answer of a client (RFC 4954, section 4), before and after Base64.
pub const LONGEST: usize = 12288;
const PART: usize = LONGEST;
/// Whether the accounts of this system have passwords in files that this program knows.
const PASSWORDS: bool = cfg!(any(target_os = "linux", target_os = "breenix"));

/// The names of the file, and what it keeps for each.
#[derive(Debug, Default)]
pub struct Logins {
    names: Vec<(String, Lock)>,
    /// What decides about the names that are not there. Without it there is no SCRAM.
    seed: Vec<u8>,
}
impl Logins {
    /// The file, or the usual one, and the secret of this server.
    pub fn read(path: Option<&Path>, seed: Vec<u8>) -> Result<Self, String> {
        let file = path.unwrap_or(Path::new(FILE));
        let failed = |e: io::Error| address::named(file, &e).to_string();
        let mut opened = match File::open(file) {
            Err(e) if path.is_none() && e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            opened => opened.map_err(failed)?,
        };
        if !is_closed(&opened.metadata().map_err(failed)?, true) {
            let file = file.display();
            return Err(format!("{file}: other users can read or change the logins (sendmail --login puts it right)"));
        }
        let mut text = Vec::new();
        opened.read_to_end(&mut text).map_err(failed)?;
        Self::parse(&text, seed).map_err(|line| format!("{}: line {line} is wrong", file.display()))
    }
    /// The secret for as long as a server runs, or an empty one while the file has no names. When the
    /// one beside the file cannot be read or made, there is one that only this server has.
    pub fn seed(path: Option<&Path>, log: &dyn Fn(&str)) -> Vec<u8> {
        if Self::read(path, Vec::new()).map_or(true, |logins| logins.names.is_empty()) {
            return Vec::new();
        }
        let beside = secret(path.unwrap_or(Path::new(FILE)));
        seed(&beside).unwrap_or_else(|e| {
            let why = address::named(&beside, &e);
            log(&format!("{why}: the secret for unknown names is in memory until the server ends"));
            sasl::random::<SEED>().map(Vec::from).unwrap_or_default()
        })
    }
    fn parse(text: &[u8], seed: Vec<u8>) -> Result<Self, usize> {
        let mut names = Vec::new();
        for (i, line) in text.split(|&b| b == b'\n').enumerate() {
            let line = line.trim_ascii();
            if line.is_empty() || line.starts_with(b"#") {
                continue;
            }
            let entry = || {
                let (name, lock) = std::str::from_utf8(line).ok()?.split_once(':')?;
                Some((name.to_string(), Lock::parse(lock)?)).filter(|(name, _)| !name.is_empty())
            };
            names.push(entry().ok_or(i + 1)?);
        }
        Ok(Self { names, seed })
    }
    /// Whether there is what SCRAM needs, which only the file has.
    pub fn has_locks(&self) -> bool {
        !self.names.is_empty() && !self.seed.is_empty()
    }
    fn find(&self, name: &str) -> Option<&Lock> {
        self.names.iter().find(|(other, _)| other == name).map(|(_, lock)| lock)
    }
    fn lock(&self, name: &str) -> Lock {
        self.find(name).cloned().unwrap_or_else(|| Lock::nobodys(name, &self.seed, sasl::ROUNDS))
    }
}

/// Whether nobody but root and this server can read a file, or change it. Its group counts as the
/// server if the server runs with it, and `group` says that it may read.
fn is_closed(file: &fs::Metadata, group: bool) -> bool {
    let known = [0, bu_sys::user_ids().1].contains(&file.uid());
    let open = if group && file.gid() == bu_sys::effective_gid() { 0o027 } else { 0o067 };
    known && file.mode() & open == 0
}
/// Where the secret of a file of logins is.
fn secret(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".secret");
    name.into()
}
/// The secret, which is made once. With another one the salts of the names that are not in the file
/// would change, and those of the others would not, which tells who is there.
fn seed(path: &Path) -> io::Result<Vec<u8>> {
    let made = match File::open(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let part = PathBuf::from(format!("{}.{}", path.display(), std::process::id()));
            let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)?;
            let done = file.write_all(&sasl::random::<SEED>()?).and_then(|()| file.sync_all()).and_then(|()| {
                // The process of another client can be faster, and then its secret counts.
                match fs::hard_link(&part, path) {
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
                    done => done,
                }
            });
            let gone = fs::remove_file(&part);
            done.and(gone)?;
            File::open(path)
        }
        found => found,
    };
    let mut file = made?;
    if !is_closed(&file.metadata()?, false) {
        return Err(io::Error::other("other users can read or change it"));
    }
    let mut seed = Vec::new();
    file.read_to_end(&mut seed)?;
    match seed.len() {
        SEED.. => Ok(seed),
        _ => Err(io::Error::other("it is too short for a secret")),
    }
}

/// What the server remembers about a client's address when the client comes.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Past {
    /// Whether too many logins there were wrong.
    pub held: bool,
    /// Who can log in there all the same.
    pub names: Vec<String>,
}

/// The logins of this host.
struct Door {
    logins: Logins,
    past: Past,
    from: Option<IpAddr>,
}

/// A client whom no module can ask anything: there is only the password that came.
struct Typed<'a> {
    password: Option<&'a Secret>,
    /// Whether the account may not come in, whatever the modules say.
    barred: bool,
}
/// Nobody can type this one, so the modules refuse it, and count it.
const NOBODYS: &[u8] = b"\n\r\x7f nobody's password \n";
impl Talk for Typed<'_> {
    fn ask(&mut self, hidden: bool, _: &[u8]) -> Result<Secret, Ended> {
        match self.password.filter(|_| hidden) {
            Some(_) if self.barred => Ok(Secret(NOBODYS.to_vec())),
            Some(password) => Ok(Secret(password.0.clone())),
            None => Err(Ended),
        }
    }
    fn tell(&mut self, _: bool, _: &[u8]) {}
    // Each refusal has its pause here.
    fn wait(&mut self, _: Duration) {}
}

impl Door {
    /// The rules of pam.d(5) for this name.
    fn modules(&self, name: &str) -> Result<Handle, String> {
        let mut handle = Handle::start("sendmail", "smtp", Some(name.as_bytes())).map_err(|code| code.text())?;
        let from = self.from.map(|ip| ip.to_string());
        handle.set(Item::RemoteHost, from.as_deref().map(str::as_bytes));
        handle.set(Item::Terminal, Some(b"smtp"));
        Ok(handle)
    }
    fn may(handle: &mut Handle) -> Result<(), String> {
        let mut nobody = Typed { password: None, barred: false };
        match handle.account(&mut nobody, Flags { silent: true, ..Flags::default() }) {
            Code::Success => Ok(()),
            // Nobody can choose a new password here.
            code => Err(code.text().into()),
        }
    }
    /// Why an account may not log in here with its own password. root and those without a login shell
    /// can have a line in the file.
    fn bar(name: &str) -> Option<&'static str> {
        match session::known(Path::new("/"), name) {
            None => Some("no such account"),
            Some((account, _)) if account.uid == 0 => Some("root"),
            Some((_, false)) => Some("no login shell"),
            Some(_) => None,
        }
    }
    fn account(&self, name: &str, password: &Secret) -> Result<(), String> {
        if !PASSWORDS || bu_sys::user_ids() != (0, 0) {
            return Err("no such login".into());
        }
        let bar = Self::bar(name);
        if bu_login::pam::governs() {
            let mut handle = self.modules(name)?;
            let mut typed = Typed { password: Some(password), barred: bar.is_some() };
            let flags = Flags { silent: true, no_empty: true, ..Flags::default() };
            let code = handle.authenticate(&mut typed, flags);
            return match bar {
                Some(why) => Err(why.into()),
                None if code == Code::Success => Self::may(&mut handle),
                None => Err(code.text().into()),
            };
        }
        let found = match bar {
            Some(why) => Err(why.into()),
            None => session::inspect(Path::new("/"), name),
        };
        let found = found.and_then(|status| match status.age {
            PasswordAge::Current => Ok(status),
            _ => Err("password expired".into()),
        });
        su::check(found, password).map(drop)
    }
}

impl Keys for Door {
    fn opens(&mut self, name: &str, password: &Secret) -> Result<(), String> {
        if let Some(lock) = self.logins.find(name) {
            return match lock.opens(password) {
                true => self.admits(name),
                false => Err("password".into()),
            };
        }
        self.account(name, password)
    }
    fn lock(&mut self, name: &str) -> Lock {
        self.logins.lock(name)
    }
    /// Somebody in the file who has an account too comes in only while the account is open.
    fn admits(&mut self, name: &str) -> Result<(), String> {
        let root = Path::new("/");
        if !PASSWORDS || bu_sys::user_ids() != (0, 0) || session::known(root, name).is_none() {
            return Ok(());
        }
        let status = session::inspect(root, name)?;
        if status.expired {
            return Err(su::EXPIRED.into());
        }
        // A lock is in front of the password that was there. An account that never had one is no
        // locked one.
        let database = Database::read_for_login(root).map_err(|why| why.lossy())?;
        let locked = |field: &[u8]| field.len() > 2 && field.starts_with(b"!") && !field.starts_with(b"!*");
        if database.shadow(name).is_none_or(|shadow| locked(shadow.fields[1])) {
            return Err("account locked".into());
        }
        match bu_login::pam::governs() {
            true => Self::may(&mut self.modules(name)?),
            false => Ok(()),
        }
    }
    fn holds(&self, name: &str) -> bool {
        self.past.held && !self.past.names.iter().any(|known| known == name)
    }
}

/// What goes from one process to the other: a letter, a size, and so many bytes.
fn put(link: &mut UnixStream, letter: u8, data: &[u8]) -> io::Result<()> {
    let size = u16::try_from(data.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    link.write_all(&[&[letter][..], &size.to_be_bytes(), data].concat())
}
fn get(link: &mut UnixStream) -> io::Result<(u8, Vec<u8>)> {
    let mut head = [0; 3];
    link.read_exact(&mut head)?;
    let mut data = vec![0; u16::from_be_bytes([head[1], head[2]]).into()];
    if data.len() > PART {
        return Err(io::ErrorKind::InvalidData.into());
    }
    link.read_exact(&mut data)?;
    Ok((head[0], data))
}

/// What a client that gave a name and then went away or said nonsense has in the log.
const BROKEN: &str = "broken off";
/// Listen to the logins of one client until its process is gone. `mark` tells the server whose login
/// worked, or that one did not.
fn serve(
    link: &mut UnixStream,
    door: &mut Door,
    log: &dyn Fn(&str),
    mark: &mut dyn FnMut(Option<&str>),
) -> io::Result<()> {
    let refused = |door: &Door, name: &str, why: &str| {
        // Somebody can type the password where the name goes.
        let known = door.logins.find(name).is_some() || session::known(Path::new("/"), name).is_some();
        log(&format!("login refused: user={}, reason={why}", if known { name } else { "UNKNOWN" }));
    };
    let mut failures = 0;
    let mut now: Option<Exchange> = None;
    loop {
        // Whoever has seen the challenge for a name and goes has learned what a wrong login tells.
        let waits = now.as_ref().and_then(Exchange::waits).map(String::from);
        let (letter, data) = match get(link) {
            Ok(said) => said,
            Err(e) => {
                if let Some(name) = waits {
                    mark(None);
                    refused(door, &name, BROKEN);
                    // The process of the client waits for this one, so its connection counts until then.
                    std::thread::sleep(PAUSE);
                }
                return Err(e);
            }
        };
        let start = Instant::now();
        let turn = match (letter, &mut now) {
            (b'C', _) => Turn::Damaged,
            (b'S', _) => {
                let way = Way::of(&data).ok_or(io::ErrorKind::InvalidData)?;
                let (exchange, first) = Exchange::new(way, sasl::nonce()?);
                now = Some(exchange);
                Turn::Ask(first)
            }
            (_, Some(exchange)) => exchange.hear(&data, door),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        };
        let (name, why, answer) = match (turn, waits) {
            (Turn::Ask(text), _) => {
                put(link, b'A', &text)?;
                continue;
            }
            (Turn::Done(name), _) => {
                mark(Some(&name));
                return put(link, b'Y', name.as_bytes());
            }
            (Turn::Held(name), _) => {
                now = None;
                refused(door, &name, "too many wrong logins from there");
                std::thread::sleep(PAUSE.saturating_sub(start.elapsed()));
                put(link, b'H', b"")?;
                continue;
            }
            (Turn::Damaged, None) => {
                now = None;
                put(link, b'D', b"")?;
                continue;
            }
            (Turn::Damaged, Some(name)) => (name, BROKEN.into(), b'D'),
            (Turn::No(name, why), _) => (name, why, b'N'),
        };
        now = None;
        failures += 1;
        mark(None);
        refused(door, &name, &why);
        std::thread::sleep(PAUSE.saturating_sub(start.elapsed()));
        if failures == FAILURES {
            return put(link, b'X', b"");
        }
        put(link, answer, b"")?;
    }
}

/// How the process of a client asks the one with the rights.
pub struct Guard {
    link: UnixStream,
    pid: i32,
}
/// What it hears.
#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    Ask(Vec<u8>),
    Done(String),
    No,
    /// The same, for the last time.
    Never,
    /// The name has to wait.
    Held,
    Damaged,
}
impl Guard {
    /// Start the other process, while this one still has the rights.
    pub fn start(
        (logins, past): (Logins, Past),
        from: IpAddr,
        log: &dyn Fn(&str),
        mut end: PipeWriter,
    ) -> io::Result<Self> {
        let (near, mut far) = UnixStream::pair()?;
        match shell::fork()? {
            Fork::Child => {
                drop(near);
                let mut door = Door { logins, past, from: Some(from) };
                let _ = serve(&mut far, &mut door, log, &mut |good| {
                    let _ = match good {
                        Some(name) if name.len() <= NAME => end.write_all(&[&[GOOD], name.as_bytes(), b"\n"].concat()),
                        Some(_) => Ok(()),
                        None => end.write_all(MARK),
                    };
                });
                exit(0);
            }
            Fork::Parent(pid) => {
                near.set_read_timeout(Some(PATIENCE))?;
                Ok(Self { link: near, pid })
            }
        }
    }
    fn ask(&mut self, letter: u8, data: &[u8]) -> io::Result<Answer> {
        put(&mut self.link, letter, data)?;
        let (letter, data) = get(&mut self.link)?;
        Ok(match letter {
            b'A' => Answer::Ask(data),
            b'Y' => Answer::Done(String::from_utf8_lossy(&data).into_owned()),
            b'N' => Answer::No,
            b'X' => Answer::Never,
            b'H' => Answer::Held,
            b'D' => Answer::Damaged,
            _ => return Err(io::ErrorKind::InvalidData.into()),
        })
    }
    pub fn begin(&mut self, way: Way) -> io::Result<Answer> {
        self.ask(b'S', way.name().as_bytes())
    }
    pub fn answer(&mut self, data: &[u8]) -> io::Result<Answer> {
        self.ask(b'R', data)
    }
    /// The client does not go on with a login.
    pub fn cancel(&mut self) -> io::Result<Answer> {
        self.ask(b'C', b"")
    }
}
impl Drop for Guard {
    /// The other one hears that this one is gone, and ends.
    fn drop(&mut self) {
        let _ = self.link.shutdown(std::net::Shutdown::Both);
        while matches!(shell::wait(self.pid, true, false), Err(e) if e.kind() == io::ErrorKind::Interrupted) {}
    }
}

/// --login NAME: give a name a password for mail, in place of the one that it had.
pub fn add(name: &str, path: Option<&Path>) -> io::Result<u8> {
    if elevated() {
        return Err(said("only root can change the logins", 77));
    }
    let fine = |c: char| !c.is_control() && !c.is_whitespace() && c != ':' && c != '#';
    if name.is_empty() || name.len() > NAME || !name.chars().all(fine) {
        return Err(said("a login has a name without a blank, a colon, and #", 64));
    }
    let path = path.unwrap_or(Path::new(FILE));
    let failed = |e: io::Error| address::named(path, &e);
    let (old, open) = match File::open(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => (Vec::new(), false),
        file => {
            let mut file = file.map_err(failed)?;
            let mut old = Vec::new();
            file.read_to_end(&mut old).map_err(failed)?;
            (old, !is_closed(&file.metadata().map_err(failed)?, true))
        }
    };
    let wrong = |line| said(format!("{}: line {line} is wrong", path.display()), 78);
    Logins::parse(&old, Vec::new()).map_err(wrong)?;
    let password = password(name)?;
    // One that is typed on another keyboard could have other bytes for the same letters.
    if password.0.len() < 8 || !password.0.iter().all(|b| (b' '..=b'~').contains(b)) {
        return Err(said("a password has at least 8 characters, all of them ASCII", 65));
    }
    let lock = Lock::new(&password, sasl::random::<16>()?.to_vec(), sasl::ROUNDS);
    let start = format!("{name}:");
    let mut text = Vec::new();
    for line in old.split(|&b| b == b'\n').filter(|line| !line.trim_ascii().starts_with(start.as_bytes())) {
        text.extend_from_slice(line);
        text.push(b'\n');
    }
    // The last line of the old text ended too.
    text.pop();
    if text.last().is_some_and(|&b| b != b'\n') {
        text.push(b'\n');
    }
    text.extend(format!("{name}:{lock}\n").bytes());
    replace(path, &text).map_err(failed)?;
    if open {
        let path = path.display();
        bu_sys::eprintln!("sendmail: {path}: other users could read or change the logins until now");
    }
    let beside = secret(path);
    if beside.exists() {
        fs::set_permissions(&beside, fs::Permissions::from_mode(0o600)).map_err(|e| address::named(&beside, &e))?;
    }
    seed(&beside).map_err(|e| address::named(&beside, &e))?;
    Ok(0)
}
fn password(name: &str) -> io::Result<Secret> {
    let (stdin, stderr) = (io::stdin(), io::stderr());
    let input = Input::with_output(stdin.as_fd(), stderr.as_fd(), None, &[bu_sys::signal::SIGINT, bu_sys::signal::SIGTERM]);
    let stopped = |stop| match stop {
        Stop::Failed(why) => said(why, 74),
        _ => said("no password", 65),
    };
    if !bu_sys::isatty(stdin.as_fd()) {
        return input.secret_line().map_err(stopped);
    }
    let _held = input.catch()?;
    let first = input.secret(format!("Password of {name} for mail: ").as_bytes()).map_err(stopped)?;
    let again = input.secret(b"The same again: ").map_err(stopped)?;
    match first.0 == again.0 {
        true => Ok(first),
        false => Err(said("the two are not the same", 65)),
    }
}
/// Write a file beside the old one, and give it the name. It keeps its group if that is the server's
/// and may read it. Nobody else can.
fn replace(path: &Path, text: &[u8]) -> io::Result<()> {
    let part = PathBuf::from(format!("{}.{}", path.display(), std::process::id()));
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)?;
    let done = file.write_all(text).and_then(|()| {
        if let Ok(old) = fs::metadata(path) {
            if is_closed(&old, true) {
                std::os::unix::fs::fchown(&file, Some(old.uid()), Some(old.gid()))?;
                file.set_permissions(old.permissions())?;
            }
        }
        file.sync_all()?;
        fs::rename(&part, path)
    });
    if done.is_err() {
        let _ = fs::remove_file(&part);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn logins() -> Logins {
        let lock = Lock::new(&Secret(b"open sesame".to_vec()), b"salt".to_vec(), 10);
        Logins::parse(format!("# mail only\nprinter:{lock}\n").as_bytes(), b"seed".to_vec()).unwrap()
    }

    #[test]
    fn the_file() {
        let logins = logins();
        assert!(logins.find("printer").is_some() && logins.find("Printer").is_none());
        assert_eq!(logins.lock("nobody"), logins.lock("nobody"));
        assert!(!logins.lock("nobody").opens(&Secret(b"open sesame".to_vec())));
        assert_eq!(Logins::parse(b"\n#x\nprinter:secret\n", Vec::new()).unwrap_err(), 3);
        // A new password has as many rounds.
        assert!(logins.lock("nobody").to_string().contains(&format!("${}:", sasl::ROUNDS)));
        let folder = std::env::temp_dir().join(format!("sendmail-logins-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("logins");
        replace(&path, b"").unwrap();
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert!(Logins::read(Some(&path), b"seed".to_vec()).is_ok_and(|logins| !logins.has_locks()));
        assert!(Logins::seed(Some(&path), &|why| panic!("{why}")).is_empty() && !secret(&path).exists());
        // Its group may read it only if the server runs with that group.
        let ours = fs::metadata(&path).unwrap().gid() == bu_sys::effective_gid();
        for (mode, fine) in [(0o640, ours), (0o644, false), (0o620, false), (0o604, false), (0o600, true)] {
            fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
            assert_eq!(Logins::read(Some(&path), Vec::new()).is_ok(), fine, "{mode:o}");
        }
        assert!(Logins::read(Some(&folder.join("none")), Vec::new()).is_err());

        // Who is not there keeps the salt when the file changes, as everybody else does.
        let said = RefCell::new(Vec::new());
        let nobodys = |text: &str| {
            replace(&path, text.as_bytes()).unwrap();
            let seed = Logins::seed(Some(&path), &|why| said.borrow_mut().push(why.to_string()));
            let logins = Logins::read(Some(&path), seed).unwrap();
            assert!(logins.has_locks() && logins.find("nobody").is_none());
            logins.lock("nobody")
        };
        let line = |name: &str| format!("{name}:{}\n", Lock::new(&Secret(b"open sesame".to_vec()), b"salt".to_vec(), 10));
        let first = nobodys(&line("printer"));
        assert_eq!(nobodys(&line("scanner")), first);
        assert_ne!(logins.lock("nobody"), first);
        let beside = secret(&path);
        assert_eq!(fs::metadata(&beside).unwrap().mode() & 0o777, 0o600);
        assert!(said.borrow().is_empty());
        // One that others can read, or that is no secret, or that cannot be made, is not used. Logins
        // work with one in memory, and the log says so.
        for mode in [0o640, 0o604] {
            fs::set_permissions(&beside, fs::Permissions::from_mode(mode)).unwrap();
            assert_ne!(nobodys(&line("printer")), first, "{mode:o}");
        }
        fs::set_permissions(&beside, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&beside, "short").unwrap();
        assert_ne!(nobodys(&line("printer")), nobodys(&line("printer")));
        fs::remove_file(&beside).unwrap();
        std::os::unix::fs::symlink(folder.join("no/folder"), &beside).unwrap();
        assert_ne!(nobodys(&line("printer")), first);
        let said = said.into_inner();
        assert!(said.len() == 5 && said.iter().all(|why| why.contains("logins.secret: ")), "{said:?}");
        fs::remove_dir_all(folder).unwrap();
    }

    /// Too many wrong logins at an address hold back who never came in from there, and nobody else.
    #[test]
    fn who_is_held_back() {
        let (near, mut far) = UnixStream::pair().unwrap();
        let told = std::thread::spawn(move || {
            let past = Past { held: true, names: vec!["printer".into()] };
            let mut door = Door { logins: logins(), past, from: None };
            let (lines, marks) = (RefCell::new(Vec::new()), RefCell::new(Vec::new()));
            let done = serve(&mut far, &mut door, &|line| lines.borrow_mut().push(line.to_string()), &mut |good| {
                marks.borrow_mut().push(good.map(String::from));
            });
            (done.is_ok(), lines.into_inner(), marks.into_inner())
        });
        let mut guard = std::mem::ManuallyDrop::new(Guard { link: near, pid: i32::MAX });
        // The right password of another name does not help, and is no wrong login either.
        for (way, said) in [(Way::Plain, &b"\0scanner\0open sesame"[..]), (Way::Login, b"scanner"), (Way::Scram, b"n,,n=scanner,r=abcdefgh")] {
            guard.begin(way).unwrap();
            assert_eq!(guard.answer(said).unwrap(), Answer::Held, "{way:?}");
        }
        guard.begin(Way::Plain).unwrap();
        assert_eq!(guard.answer(b"\0printer\0open").unwrap(), Answer::No);
        guard.begin(Way::Plain).unwrap();
        assert_eq!(guard.answer(b"\0printer\0open sesame").unwrap(), Answer::Done("printer".into()));
        let (fine, lines, marks) = told.join().unwrap();
        assert_eq!((fine, marks, lines.len()), (true, vec![None, Some("printer".into())], 4));
        assert!(lines[0].contains("user=UNKNOWN, reason=too many"), "{lines:?}");
    }

    /// Each wrong login is counted and told, and the third one is the last.
    #[test]
    fn three_wrong_logins() {
        let (near, mut far) = UnixStream::pair().unwrap();
        let told = std::thread::spawn(move || {
            let mut door = Door { logins: logins(), past: Past::default(), from: None };
            let (lines, marks) = (RefCell::new(Vec::new()), RefCell::new(0));
            let done = serve(&mut far, &mut door, &|line| lines.borrow_mut().push(line.to_string()), &mut |good| {
                assert!(good.is_none());
                *marks.borrow_mut() += 1;
            });
            (done.is_ok(), lines.into_inner(), marks.into_inner())
        });
        // No process has this number, and nobody waits for it.
        let mut guard = std::mem::ManuallyDrop::new(Guard { link: near, pid: i32::MAX });
        let mut ask = |said: &[u8]| {
            assert_eq!(guard.begin(Way::Plain).unwrap(), Answer::Ask(Vec::new()));
            guard.answer(said).unwrap()
        };
        assert_eq!(ask(b"nonsense"), Answer::Damaged);
        assert_eq!(ask(b"\0printer\0open"), Answer::No);
        assert_eq!(ask(b"\0my password\0open sesame"), Answer::No);
        assert_eq!(ask(b"\0printer\0open"), Answer::Never);
        let (fine, lines, marks) = told.join().unwrap();
        assert_eq!((fine, marks, lines.len()), (true, 3, 3));
        assert!(lines[0].contains("user=printer") && lines[1].contains("user=UNKNOWN"), "{lines:?}");
    }

    /// The challenge tells as much as a wrong login does, so whoever goes after it had one.
    #[test]
    fn logins_that_are_broken_off() {
        let (near, mut far) = UnixStream::pair().unwrap();
        let told = std::thread::spawn(move || {
            let mut door = Door { logins: logins(), past: Past::default(), from: None };
            let (lines, marks) = (RefCell::new(Vec::new()), RefCell::new(0));
            let done = serve(&mut far, &mut door, &|line| lines.borrow_mut().push(line.to_string()), &mut |good| {
                assert!(good.is_none());
                *marks.borrow_mut() += 1;
            });
            (done.is_ok(), lines.into_inner(), marks.into_inner())
        });
        let mut guard = std::mem::ManuallyDrop::new(Guard { link: near, pid: i32::MAX });
        // Without a name there is no challenge.
        guard.begin(Way::Scram).unwrap();
        assert_eq!(guard.cancel().unwrap(), Answer::Damaged);
        guard.begin(Way::Scram).unwrap();
        assert!(matches!(guard.answer(b"n,,n=printer,r=abcdefgh").unwrap(), Answer::Ask(_)));
        assert_eq!(guard.cancel().unwrap(), Answer::Damaged);
        guard.begin(Way::Scram).unwrap();
        assert!(matches!(guard.answer(b"n,,n=printer,r=abcdefgh").unwrap(), Answer::Ask(_)));
        let start = Instant::now();
        guard.link.shutdown(std::net::Shutdown::Both).unwrap();
        let (fine, lines, marks) = told.join().unwrap();
        // It takes as long as a refusal, and the connection stays until then.
        assert!(start.elapsed() >= PAUSE);
        assert_eq!((fine, marks, lines.len()), (false, 2, 2));
        assert!(lines.iter().all(|line| line.contains("user=printer") && line.contains(BROKEN)), "{lines:?}");
    }
}
