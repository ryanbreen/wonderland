//! ssh-add(1): gives private keys to the agent of the user, and shows, removes, and tests those
//! that it has.
#![forbid(unsafe_code)]

use bu_ssh::{
    agent::Limits,
    ask::{self, Secret},
    bound::Route,
    certificate::Certificate,
    config,
    door::is_own,
    file::{self, beside, Stuck},
    hard::{self, Person, Place},
    is_signed,
    key::{self, title, Print},
    kind,
    known::Line,
    letters, log,
    own::Who,
    wire::Fields,
    Agent, Error, Key, Kind,
};
use bu_sys::shell::{self, Limit};
use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, Read, Write},
    os::unix::{ffi::OsStringExt, net::UnixStream},
    path::{Path, PathBuf},
    process::ExitCode,
};

/// The end of the program with this status, after it said why.
struct Exit(u8);
type Result<T> = std::result::Result<T, Exit>;

const USAGE: &str = "\
usage: ssh-add [-CcDdKkLlqvXx] [-E fingerprint_hash] [-H hostkey_file]
               [-h destination_constraint] [-S provider] [-t life] [file ...]
       ssh-add -s reader [-Ccqv] [-h destination_constraint] [-t life]
               [certificate ...]
       ssh-add -e reader
       ssh-add -T pubkey ...
";
/// The files that are taken when the user names none, in ~/.ssh.
const USUAL: [&str; 5] = [
    "id_rsa",
    "id_ecdsa",
    "id_ecdsa_sk",
    "id_ed25519",
    "id_ed25519_sk",
];
/// The files of known hosts for all users.
const ALL: [&str; 2] = ["/etc/ssh/ssh_known_hosts", "/etc/ssh/ssh_known_hosts2"];
/// The security keys that are plugged in, as a provider.
const INTERNAL: &[u8] = b"internal";

fn usage() -> Exit {
    log::raw(USAGE.as_bytes());
    Exit(1)
}
fn fatal(text: &str) -> Exit {
    log::error(text);
    Exit(255)
}
fn why(error: &io::Error) -> String {
    bu_diag::file_error(error).to_string()
}
fn print(text: &str) -> Result<()> {
    let mut out = io::stdout();
    let done = out.write_all(text.as_bytes()).and_then(|()| out.flush());
    done.map_err(|error| fatal(&format!("ssh-add: standard output: {}", why(&error))))
}
/// Text of others, without what a terminal could act on.
fn shown(text: &[u8]) -> String {
    log::shown(&String::from_utf8_lossy(text)).replace(['\n', '\t'], " ")
}
/// Why the agent did not do something.
fn refused(done: std::result::Result<bool, Error>) -> std::result::Result<(), String> {
    match done {
        Ok(true) => Ok(()),
        Ok(false) => Err("agent refused operation".into()),
        Err(Error::Io(error)) => Err(why(&error)),
        Err(Error::Cut) => Err("communication with agent failed".into()),
        Err(error) => Err(error.to_string()),
    }
}

/// What is done with the keys of files.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Task {
    Add,
    Remove,
    Clear,
    Test,
    /// Take the keys that a security key keeps.
    Fetch,
    /// Take the keys of a smart card, or forget them.
    Card(bool),
    /// -l, -L, -x, or -X.
    Other(u8),
}
struct Options {
    task: Task,
    limits: Limits,
    print: Print,
    quiet: bool,
    /// Which of a key and its certificate are meant.
    keys: bool,
    certificates: bool,
    /// How to reach the security key.
    provider: Vec<u8>,
    /// The reader with the smart card.
    reader: Vec<u8>,
    /// What -h says, and the files of known hosts that have the keys for it.
    routes: Vec<String>,
    known: Vec<PathBuf>,
}
impl Options {
    /// The limits of a key. Only one of a security key has a provider.
    fn limits(&self, key: &Key) -> Limits {
        Limits {
            provider: key.hard().map(|_| self.provider.clone()),
            ..self.limits.clone()
        }
    }
    /// Look the hosts of -h up.
    fn look_up(&mut self) -> Result<()> {
        if self.routes.is_empty() {
            return Ok(());
        }
        let files = match self.known.is_empty() {
            false => self.known.clone(),
            true => {
                let folder = Who::new().folder();
                let own = ["known_hosts", "known_hosts2"].map(|name| folder.join(name));
                own.into_iter().chain(ALL.map(PathBuf::from)).collect()
            }
        };
        let mut lines = Vec::new();
        for file in files {
            match fs::read(&file) {
                Ok(text) => lines.extend(text.split(|b| *b == b'\n').filter_map(Line::read)),
                Err(error) => {
                    log::debug(&format!("known hosts {}: {}", file.display(), why(&error)));
                }
            }
        }
        for text in &self.routes {
            let route = Route::named(text, &lines).map_err(|why| fatal(&why))?;
            self.limits.routes.push(route);
        }
        Ok(())
    }
}
fn options(words: &[Vec<u8>]) -> Result<(Options, usize)> {
    let (given, rest) = letters::read(words, b"CDKLTXcdklqvx", b"EHSehst").ok_or_else(usage)?;
    let mut options = Options {
        task: Task::Add,
        limits: Limits::default(),
        print: Print::USUAL,
        quiet: false,
        keys: true,
        certificates: true,
        provider: env::var_os("SSH_SK_PROVIDER")
            .filter(|own| !own.is_empty())
            .map_or_else(|| INTERNAL.to_vec(), OsString::into_vec),
        reader: Vec::new(),
        routes: Vec::new(),
        known: Vec::new(),
    };
    let mut card = None;
    let mut level = 0;
    let mut other = None;
    let mut tasks = [false; 4];
    for one in &given {
        let text = config::shown(one.value);
        match one.letter {
            b'l' | b'L' | b'x' | b'X' => {
                if let Some(before) = other.replace(one.letter) {
                    let before = char::from(before);
                    return Err(fatal(&format!("-{before} flag already specified")));
                }
            }
            b'd' => tasks[0] = true,
            b'D' => tasks[1] = true,
            b'T' => tasks[2] = true,
            b'K' => tasks[3] = true,
            b'S' => options.provider = one.value.to_vec(),
            b'h' => options
                .routes
                .push(String::from_utf8_lossy(one.value).into_owned()),
            b'H' => options.known.push(bu_sys::os_str(one.value).into()),
            b'E' => {
                options.print = Print::named(one.value)
                    .ok_or_else(|| fatal(&format!("Invalid hash algorithm \"{text}\"")))?;
            }
            b't' => {
                let life = config::seconds(one.value).ok_or_else(|| {
                    log::plain("Invalid lifetime");
                    Exit(1)
                })?;
                options.limits.life = Some(life).filter(|life| *life > 0);
            }
            b'c' => options.limits.confirm = true,
            b'C' => (options.keys, options.certificates) = (false, true),
            b'k' => (options.keys, options.certificates) = (true, false),
            b'q' => options.quiet = true,
            b'v' => level += 1,
            // -s and -e.
            letter => {
                card = Some(letter == b's');
                options.reader = one.value.to_vec();
            }
        }
    }
    log::set(match level {
        0 => log::Level::Info,
        1 => log::Level::Debug,
        2 => log::Level::Debug2,
        _ => log::Level::Debug3,
    });
    for own in [&mut options.provider, &mut options.reader] {
        // The agent can be in another folder.
        let path = Path::new(bu_sys::os_str(own)).to_path_buf();
        if let (true, Ok(whole)) = (own.contains(&b'/'), path.canonicalize()) {
            *own = whole.into_os_string().into_vec();
        }
    }
    options.task = match (other, tasks) {
        (Some(_), [true, ..] | [_, true, ..]) => {
            return Err(fatal("Invalid combination of actions"));
        }
        (Some(letter), _) => Task::Other(letter),
        (None, [_, true, ..]) => Task::Clear,
        (None, [_, _, true, _]) => Task::Test,
        (None, _) if card.is_some() => Task::Card(card == Some(true)),
        (None, [.., true]) => Task::Fetch,
        (None, [true, ..]) => Task::Remove,
        (None, _) => Task::Add,
    };
    Ok((options, rest))
}

/// The work on one agent.
struct Work {
    agent: Agent<UnixStream>,
    options: Options,
    /// The last passphrase that was right, which can open the next file too.
    last: Option<Secret>,
}
impl Work {
    fn say(&self, text: &str) {
        if !self.options.quiet {
            log::plain(text);
        }
    }

    fn list(&mut self, fingerprints: bool) -> Result<()> {
        let keys = self.agent.keys().map_err(|error| {
            let why = refused(Err(error)).err().unwrap_or_default();
            log::error(&format!("error fetching identities: {why}"));
            Exit(1)
        })?;
        if keys.is_empty() {
            print("The agent has no identities.\n")?;
            return Err(Exit(1));
        }
        let lines = keys.iter().map(|(key, comment)| {
            let comment = shown(comment);
            if fingerprints {
                return self.options.print.line(key, &comment) + "\n";
            }
            let name = shown(Fields(key).string().unwrap_or_default());
            let text = key::encode(key);
            format!("{name} {} {comment}\n", String::from_utf8_lossy(&text))
        });
        print(&lines.collect::<String>())
    }

    fn lock(&mut self, on: bool) -> Result<()> {
        let word = if on { "lock" } else { "unlock" };
        // No answer is not an empty password.
        let ask = |prompt| {
            ask::ask_or_read(prompt).map_err(|_| {
                log::plain("No password was given.");
                Exit(1)
            })
        };
        let password = ask("Enter lock password: ")?;
        if on && *ask("Again: ")? != *password {
            log::plain("Passwords do not match.");
            return Err(Exit(1));
        }
        match refused(self.agent.lock(on, &password)) {
            Ok(()) => log::plain(&format!("Agent {word}ed.")),
            Err(why) => {
                log::plain(&format!("Failed to {word} agent: {why}"));
                return Err(Exit(1));
            }
        }
        Ok(())
    }

    fn clear(&mut self) -> Result<()> {
        if refused(self.agent.clear()).is_err() {
            log::plain("Failed to remove all identities.");
            return Err(Exit(1));
        }
        self.say("All identities removed.");
        Ok(())
    }

    /// Let the agent sign something with a key, and look whether that is right.
    fn test(&mut self, file: &Path) -> Result<()> {
        let name = file.display();
        let failed = |text: String| {
            log::error(&text);
            Err(Exit(1))
        };
        let shown = match file::public(file) {
            Ok(Some((key, _))) => key,
            Ok(None) => {
                return failed(format!("Couldn't read public key {name}: invalid format"));
            }
            Err(error) => {
                let why = why(&error);
                return failed(format!("Couldn't read public key {name}: {why}"));
            }
        };
        let own = key::bare(&shown);
        let algorithm = match kind(&own) {
            Some(Kind::Rsa) => "rsa-sha2-256",
            _ => "",
        };
        let message: [u8; 32] = match bu_cipher::random() {
            Ok(message) => message,
            Err(error) => return failed(format!("ssh-add: random numbers: {}", why(&error))),
        };
        let answer = self.agent.sign(&shown, algorithm, &message);
        let none = refused(answer.as_ref().map(Option::is_some).map_err(|_| Error::Cut));
        if let Err(why) = none {
            return failed(format!("Agent signature failed for {name}: {why}"));
        }
        let signature = answer.ok().flatten().unwrap_or_default();
        match is_signed(&own, &message, &signature) {
            true => Ok(()),
            false => failed(format!(
                "Signature verification failed for {name}: incorrect signature"
            )),
        }
    }

    /// Whether -C and -k leave a key among those that are meant.
    fn means(&self, key: &[u8]) -> bool {
        match Certificate::is(key) {
            true => self.options.certificates,
            false => self.options.keys,
        }
    }
    /// Remove what a file has the public half of, and its certificate. The file can be one of a
    /// certificate too. It is an error when nothing in it is meant.
    fn remove(&mut self, file: &Path) -> Result<()> {
        if file.as_os_str() == "-" {
            return self.remove_read();
        }
        let name = file.display().to_string();
        let found = file::public(file).map_err(|error| why(&error));
        let found = found.and_then(|found| found.ok_or_else(|| "invalid format".into()));
        let (key, comment) = match found {
            Ok(found) => found,
            Err(why) => {
                print(&format!("Bad key file {name}: {why}\n"))?;
                return Err(Exit(1));
            }
        };
        let comment = comment.filter(|own| !own.is_empty());
        let comment = comment.map_or_else(|| "no comment".into(), |own| shown(&own));
        let own = self.means(&key);
        let mut done = match own {
            true => self.remove_one(&key, &name, &comment),
            false => Err(Exit(1)),
        };
        if self.options.certificates && !Certificate::is(&key) {
            if let Some((certificate, _)) = certificate(file, &key) {
                let name = beside(file, "-cert.pub").display().to_string();
                let more = self.remove_one(&certificate, &name, &comment);
                done = if own { more.and(done) } else { more };
            }
        }
        done
    }
    fn remove_one(&mut self, key: &[u8], name: &str, comment: &str) -> Result<()> {
        if let Err(why) = refused(self.agent.remove(key)) {
            log::plain(&format!("Could not remove identity \"{name}\": {why}"));
            return Err(Exit(1));
        }
        let title = title(key);
        self.say(&format!("Identity removed: {name} {title} ({comment})"));
        Ok(())
    }
    /// The same for each public key in standard input that is meant.
    fn remove_read(&mut self) -> Result<()> {
        let mut text = Vec::new();
        if let Err(error) = io::stdin().read_to_end(&mut text) {
            log::error(&format!("ssh-add: (stdin): {}", why(&error)));
            return Err(Exit(1));
        }
        let mut done = Err(Exit(1));
        let mut wrong = false;
        for (at, line) in text.split(|b| *b == b'\n').enumerate() {
            let line = line.trim_ascii();
            if line.is_empty() || line.starts_with(b"#") {
                continue;
            }
            let Some((key, comment)) = key::entry(line) else {
                let at = at + 1;
                log::error(&format!("(stdin):{at}: invalid key: invalid format"));
                wrong = true;
                continue;
            };
            if !self.means(&key) {
                continue;
            }
            done = self.remove_one(&key, "(stdin)", &shown(comment));
            wrong |= done.is_err();
        }
        bu_sys::wipe(&mut text);
        match wrong {
            true => Err(Exit(1)),
            false => done,
        }
    }

    /// Give the agent the key of a file, and the certificate beside it.
    fn add(&mut self, file: &Path) -> Result<()> {
        let (key, name) = self.load(file)?;
        let comment = key.comment().filter(|own| !own.is_empty());
        let comment = comment.map_or_else(|| name.clone().into_bytes(), <[u8]>::to_vec);
        let mut done = Ok(());
        if self.options.keys {
            let limits = self.options.limits(&key);
            match refused(self.agent.add(&key, None, &comment, &limits)) {
                Ok(()) => self.added(&format!("Identity added: {name} ({})", shown(&comment))),
                Err(why) => {
                    log::plain(&format!("Could not add identity \"{name}\": {why}"));
                    done = Err(Exit(1));
                }
            }
        }
        if !self.options.certificates {
            return done;
        }
        let Some((certificate, id)) = certificate(file, key.public()) else {
            if !self.options.keys {
                log::plain(&format!("No certificate goes with \"{name}\""));
                return Err(Exit(1));
            }
            return done;
        };
        let name = beside(file, "-cert.pub").display().to_string();
        let limits = self.options.limits(&key);
        let added = self.agent.add(&key, Some(&certificate), &comment, &limits);
        match refused(added) {
            Ok(()) => self.added(&format!("Certificate added: {name} ({id})")),
            Err(why) => {
                log::error(&format!("Certificate {name} ({id}) add failed: {why}"));
                done = Err(Exit(1));
            }
        }
        done
    }
    /// Give the agent the keys that a security key keeps.
    fn fetch(&mut self) -> Result<()> {
        let mut user = Person::new("Enter PIN for authenticator: ".into(), None);
        let all =
            Place::named(&self.options.provider).and_then(|place| hard::kept(&place, 1, &mut user));
        let all = all.map_err(|why| {
            log::error(&format!("Unable to load resident keys: {why}"));
            Exit(1)
        })?;
        if all.is_empty() {
            self.say("No keys to download");
        }
        let mut done = Ok(());
        for own in all {
            let key = own.key;
            let name = format!(
                "{} {}",
                title(key.public()),
                self.options.print.text(key.public())
            );
            let limits = self.options.limits(&key);
            match refused(self.agent.add(&key, None, b"", &limits)) {
                Ok(()) => self.added(&format!("Resident identity added: {name}")),
                Err(why) => {
                    log::plain(&format!("Could not add identity \"{name}\": {why}"));
                    done = Err(Exit(1));
                }
            }
        }
        done
    }
    /// Give the agent the keys of a smart card, and certificates for them.
    fn card(&mut self, files: &[PathBuf]) -> Result<()> {
        let mut limits = self.options.limits.clone();
        if self.options.certificates {
            for file in files {
                let name = file.display();
                let found = file::public(file).map_err(|error| why(&error));
                let found = found.and_then(|own| own.ok_or_else(|| "invalid format".into()));
                let (own, _) =
                    found.map_err(|why| fatal(&format!("load certificate {name}: {why}")))?;
                if !Certificate::is(&own) {
                    log::error(&format!("{name} is not a certificate"));
                    continue;
                }
                limits.certificates.push(own);
            }
        }
        limits.certified = !self.options.keys;
        let pin = ask::ask_or_read("Enter passphrase for PKCS#11: ").map_err(|_| Exit(1))?;
        let reader = self.options.reader.clone();
        let name = shown(&reader);
        match refused(self.agent.add_card(&reader, &pin, &limits)) {
            Ok(()) => self.say(&format!("Card added: {name}")),
            Err(why) => {
                log::plain(&format!("Could not add card \"{name}\": {why}"));
                return Err(Exit(1));
            }
        }
        Ok(())
    }
    fn no_card(&mut self) -> Result<()> {
        let reader = self.options.reader.clone();
        let name = shown(&reader);
        match refused(self.agent.remove_card(&reader)) {
            Ok(()) => self.say(&format!("Card removed: {name}")),
            Err(why) => {
                log::plain(&format!("Could not remove card \"{name}\": {why}"));
                return Err(Exit(1));
            }
        }
        Ok(())
    }
    /// Say that the agent has a key now, and what limits its use.
    fn added(&self, text: &str) {
        self.say(text);
        let limits = &self.options.limits;
        if let Some(life) = limits.life {
            self.say(&format!("Lifetime set to {life} seconds"));
        }
        if limits.confirm {
            self.say("The user must confirm each use of the key");
        }
    }
    /// The private key of a file, and what the messages call the file.
    fn load(&mut self, file: &Path) -> Result<(Key, String)> {
        let read = file.as_os_str() == "-";
        let name = match read {
            true => "(stdin)".to_owned(),
            false => file.display().to_string(),
        };
        let bad = |why: &dyn std::fmt::Display| {
            log::plain(&format!("Error loading key \"{name}\": {why}"));
            Exit(1)
        };
        let mut text = Vec::new();
        let done = match read {
            true => io::stdin().read_to_end(&mut text).map(Some),
            false => fs::File::open(file).and_then(|mut open| {
                if let Some(lines) = file::open_to_others(&open.metadata()?, &name) {
                    lines.iter().for_each(|line| log::error(line));
                    return Ok(None);
                }
                open.read_to_end(&mut text).map(Some)
            }),
        };
        // This wipes the text later.
        let mut own = file::File::new(text);
        let done = done.map_err(|error| {
            log::plain(&format!("{name}: {}", why(&error)));
            Exit(1)
        })?;
        // Others can read it, as this said already.
        done.ok_or(Exit(1))?;
        match own.key() {
            Ok(key) => return Ok((key, name)),
            Err(Stuck::Passphrase) => {}
            Err(why) => return Err(bad(&why)),
        }
        own.ready().map_err(|why| bad(&why))?;
        if let Some(last) = &self.last {
            match own.open(last) {
                Ok(key) => return Ok((key, name)),
                Err(Stuck::Passphrase) => {}
                Err(why) => return Err(bad(&why)),
            }
        }
        let confirm = match self.options.limits.confirm {
            true => " (will confirm each use)",
            false => "",
        };
        let mut prompt = format!("Enter passphrase for {name}{confirm}: ");
        loop {
            // An empty answer gives up.
            let answer = ask::ask_or_read(&prompt).ok();
            let answer = answer.filter(|answer| !answer.is_empty()).ok_or(Exit(1))?;
            match own.open(&answer) {
                Ok(key) => {
                    self.last = Some(answer);
                    return Ok((key, name));
                }
                Err(Stuck::Passphrase) => {}
                Err(why) => return Err(bad(&why)),
            }
            prompt = format!("Bad passphrase, try again for {name}{confirm}: ");
        }
    }
}
/// The certificate beside a file, if it is for this key, and its name.
fn certificate(file: &Path, key: &[u8]) -> Option<(Vec<u8>, String)> {
    let path = beside(file, "-cert.pub");
    let name = path.display();
    let text = match fs::read(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => {
            log::error(&format!("ssh-add: {name}: {}", why(&error)));
            return None;
        }
    };
    let own = key::lines(&text).find_map(key::line);
    let read = own.as_deref().map(Certificate::read);
    let (Some(own), Some(Ok(certificate))) = (&own, read) else {
        log::error(&format!("ssh-add: {name}: invalid format"));
        return None;
    };
    if certificate.key != key {
        let file = file.display();
        let text = format!("Certificate {name} does not match private key {file}");
        log::error(&text);
        return None;
    }
    Some((own.clone(), shown(certificate.id)))
}

fn run(words: &[Vec<u8>]) -> Result<()> {
    // No copy of the memory, which can have a key, gets into a file.
    let _ = shell::set_limit(Limit::Core, [Some(0); 2]);
    match words.first().map(|word| &word[..]) {
        Some(b"--help") => return print(include_str!("help.txt")),
        Some(b"--version") => {
            let line = bu_diag::version_line("ssh-add", env!("CARGO_PKG_VERSION"));
            return print(&format!("{line}\n"));
        }
        _ => {}
    }
    let place = env::var_os("SSH_AUTH_SOCK").filter(|place| !place.is_empty());
    let Some(place) = place else {
        log::plain("Could not open a connection to your authentication agent.");
        return Err(Exit(2));
    };
    let agent = UnixStream::connect(place).map_err(|error| {
        log::plain(&format!("Error connecting to agent: {}", why(&error)));
        Exit(2)
    })?;
    let (mut options, rest) = options(words)?;
    let task = options.task;
    if matches!(task, Task::Add | Task::Fetch | Task::Card(true)) {
        options.look_up()?;
    }
    // Another user can have taken a path where an agent was. Root has access to an agent anyway.
    let gives = matches!(
        task,
        Task::Add | Task::Fetch | Task::Card(true) | Task::Other(b'x' | b'X')
    );
    if gives && !is_own(&agent) {
        log::plain("The agent belongs to another user, and gets no key and no password.");
        return Err(Exit(2));
    }
    let mut work = Work {
        agent: Agent(agent),
        options,
        last: None,
    };
    let work_on: fn(&mut Work, &Path) -> Result<()> = match task {
        Task::Other(letter @ (b'l' | b'L')) => return work.list(letter == b'l'),
        Task::Other(letter) => return work.lock(letter == b'x'),
        Task::Clear => return work.clear(),
        Task::Fetch => return work.fetch(),
        Task::Card(true) => {
            let names = words[rest..].iter();
            let all: Vec<PathBuf> = names.map(|name| bu_sys::os_str(name).into()).collect();
            return work.card(&all);
        }
        Task::Card(false) => return work.no_card(),
        Task::Test if rest == words.len() => return Err(fatal("no keys to test")),
        Task::Test => Work::test,
        Task::Remove => Work::remove,
        Task::Add => Work::add,
    };
    let names = words[rest..].iter().map(|name| bu_sys::os_str(name).into());
    let mut files: Vec<PathBuf> = names.collect();
    let mut done = Ok(());
    if files.is_empty() {
        let folder = Who::new().folder();
        files.extend(USUAL.map(|name| folder.join(name)));
        files.retain(|file| file.exists());
        // It is an error when there is nothing.
        done = (!files.is_empty()).then_some(()).ok_or(Exit(1));
    }
    for file in files {
        let own = work_on(&mut work, &file);
        done = done.and(own);
    }
    done
}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let words: Vec<Vec<u8>> = argv.skip(1).map(OsStringExt::into_vec).collect();
    // macOS lets only its own ssh-add into the key chain.
    if cfg!(target_os = "macos") && words.iter().any(|word| word.starts_with(b"--apple-")) {
        log::error("only /usr/bin/ssh-add of macOS can use the key chain, and its agent serves this ssh too");
        return ExitCode::from(1);
    }
    match run(&words) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Exit(status)) => ExitCode::from(status),
    }
}
