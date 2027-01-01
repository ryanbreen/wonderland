//! The program of a session: what it is, what is in its environment, and its start as the
//! account, with signals as a new program has them.
use crate::{
    access::{self, Owner},
    file::{address, Config, Connection},
    forward::{apart, as_user, Display, FAULT},
    grant::Grant,
    journal::{self, fault, note},
    login::Ends,
    pam::{Opened, CLASSES},
    patterns,
    terminal::Terminal,
    ticket::Cache,
    visit::{self, Program},
};
use bu_accounts::Account;
use bu_login::{
    input::{self, Held, Input, Stop},
    limits::Rules,
    pam::{new_password, typed, Speaker},
    session::{self, LoginDefs},
};
use bu_sys::{
    accounts::session::{close_from, set_controlling_terminal, set_foreground_group},
    launch::redirect,
    shell::{self, Environment, Fork, Limit},
    signal::{self, Sigaction},
};
use bu_utmp::session::{Origin, Store};
use std::{
    ffi::{CString, OsStr, OsString},
    fs::File,
    io::{self, Write},
    net::IpAddr,
    os::{
        fd::{AsFd, OwnedFd},
        unix::ffi::{OsStrExt, OsStringExt},
    },
    path::{Path, PathBuf},
    process::{exit, ExitCode},
};

/// A login, with what the configuration and the key say about it.
pub struct Visit<'a> {
    pub config: &'a Config,
    pub to: Connection,
    pub ends: Ends,
    pub account: Account,
    pub grant: Grant,
    /// This program, which is the SFTP server of a session too.
    pub own: &'a Path,
    /// What limits.conf(5) says about the account.
    pub rules: Option<Rules>,
    /// The line for a client who gets neither a session nor forwarding because of that. It is
    /// empty when only the log has the reason.
    pub barred: Option<String>,
    /// The password has to be changed, and a session does that and nothing else.
    pub stale: bool,
    /// Each step of the login, in the lines that ExposeAuthInfo has for a session.
    pub steps: Vec<u8>,
    /// The longest name of a client in the records of logins.
    pub width: usize,
    /// What the modules of a session left, in the place of the rules and of the files with
    /// variables.
    pub opened: Option<Opened>,
    /// The folder of XDG_RUNTIME_DIR, if this server made or found it.
    pub folder: Option<PathBuf>,
    /// The file with the tickets of the user.
    pub cache: Option<Cache>,
}
/// Read limits.conf(5) for a connection, and give this process the limits. So they hold for what
/// it forwards too, and all that it starts gets them from here. Nobody but root can.
pub fn rules(account: &Account) -> (Option<Rules>, Option<String>) {
    if bu_sys::user_ids().1 != 0 {
        return (None, None);
    }
    let rules = Rules::read("sshd", account);
    let begin = || {
        // The records of a login may be larger than a file of the user.
        rules.set_limits(|limit| limit != Limit::FileSize);
        rules.rehearse(None).map_err(|why| (why, String::new()))
    };
    let begun = rules
        .admit()
        .map_err(|line| (line.clone(), line))
        .and_then(|()| begin());
    let barred = begun.err().map(|(why, line)| {
        fault!(
            "sshd: no session and no forwarding for '{}': {why}",
            account.name
        );
        line
    });
    (Some(rules), barred)
}
impl Visit<'_> {
    pub fn says_yes(&self, name: &str) -> bool {
        self.config.says_yes(name, Some(&self.to))
    }
    pub fn number(&self, name: &str) -> u32 {
        self.config.number(name, Some(&self.to))
    }
    pub fn word(&self, name: &str) -> &[u8] {
        self.config.word(name, Some(&self.to))
    }
    /// Become the account of the session, as `enter` does.
    pub fn enter(&self, confinement: Option<&Path>) -> Result<io::Result<()>, String> {
        enter(
            &self.account,
            confinement,
            self.rules.as_ref(),
            self.opened.as_ref(),
        )
    }
    /// The root directory that limits.conf(5) gives the account.
    pub fn jail(&self) -> Option<&Path> {
        self.rules.as_ref()?.root()
    }
    /// The line for a client who may have no session now. Others may have logged in since this
    /// connection began. One with a login in utmp(5) is counted already.
    fn one_too_many(&self, others: &[i32]) -> Option<String> {
        let rules = self.rules.as_ref()?;
        let live = || bu_utmp::listing(Some(OsStr::new(bu_utmp::LIVE))).unwrap_or_default();
        let ours = |login: &bu_utmp::Record| login.active() && others.contains(&login.pid);
        if !others.is_empty() && live().iter().any(ours) {
            return None;
        }
        let line = rules.admit().err()?;
        fault!("sshd: session for '{}' refused: {line}", self.account.name);
        Some(line)
    }
    /// The directory of ChrootDirectory, where only root can change what the
    /// account finds. If limits.conf(5) gives the session another root directory, the path
    /// is one in there, and `enter` looks at it.
    pub fn confinement(&self) -> Result<Option<PathBuf>, String> {
        let Some(text) = self.config.given("chrootdirectory", Some(&self.to)) else {
            return Ok(None);
        };
        if text.eq_ignore_ascii_case(b"none") {
            return Ok(None);
        }
        let owner = Owner {
            name: &self.account.name,
            uid: self.account.uid,
            home: &self.account.home,
        };
        let path = owner.path(text)?;
        if self.jail().is_none() {
            access::check_path(&path, [0, 0], true)?;
        }
        if bu_sys::user_ids().1 != 0 {
            return Err("only a server of root's can do what ChrootDirectory asks for".into());
        }
        Ok(Some(path))
    }
    /// The command of a subsystem.
    fn subsystem(&self, name: &[u8]) -> Option<Vec<u8>> {
        let lines = self.config.every("subsystem", Some(&self.to));
        if lines.is_empty() && name == b"sftp" {
            return Some(b"sftp-server".to_vec());
        }
        let own = lines.into_iter().find(|values| values[0] == name);
        own.map(|values| values[1].clone())
    }
    /// The command that takes the place of COMMAND, an sftp-server that is not internal-sftp. There
    /// is one only when the shell of the account would find that program nowhere, and this one can
    /// run where the session does. The shell runs either, so that an account without a shell gets no
    /// files. Another process looks, as the account and within CONFINEMENT, while this one can still
    /// say in the log what is missing there.
    fn stand_in(
        &self,
        command: &[u8],
        confinement: Option<&Path>,
        wanted: &Wanted,
    ) -> Option<Vec<u8>> {
        let words = bu_ssh::config::words(command).unwrap_or_default();
        let (name, options) = words.split_first()?;
        let own = self.own.as_os_str().as_bytes();
        let looked = apart(self, confinement, || {
            let variables = self.environment(wanted, false);
            let path = variables
                .iter()
                .find_map(|entry| entry.strip_prefix(b"PATH="));
            match found(name, path.unwrap_or_default()) {
                true => Err(io::ErrorKind::AlreadyExists.into()),
                false => bu_sys::check_access(own, bu_sys::Access::EXECUTE),
            }
        });
        match looked {
            Ok(()) => {}
            // It is there, or the session cannot begin, and says why.
            Err(error) if error.raw_os_error() == Some(FAULT) => return None,
            Err(error) => {
                let within = confinement.or(self.jail());
                let within = within.map(|dir| format!(" in {}", dir.display()));
                fault!(
                    "sshd: no SFTP for '{}': cannot find {}{within}, or run {} there in its place: {}",
                    self.account.name,
                    bu_ssh::config::shown(name),
                    self.own.display(),
                    bu_diag::file_error(&error),
                    within = within.unwrap_or_default(),
                );
                return None;
            }
        }
        let words = [own, b"--sftp-server"]
            .into_iter()
            .chain(options.iter().map(Vec::as_slice));
        Some(words.map(visit::quoted).collect::<Vec<_>>().join(&b' '))
    }
    /// The variables that the key and ~/.ssh/environment set, as far as PermitUserEnvironment
    /// lets them. The process is the user's by now, and in the directory of ChrootDirectory.
    fn variables(&self) -> Vec<Vec<u8>> {
        let may = self.word("permituserenvironment");
        if may == b"no" {
            return Vec::new();
        }
        let path = Path::new(&self.account.home).join(".ssh/environment");
        let text = std::fs::read(&path).unwrap_or_default();
        let (own, wrong) = visit::variables(&text);
        for at in wrong {
            bu_sys::eprintln!("Bad line {at} in {}", path.display());
        }
        let lets = |entry: &Vec<u8>| {
            let name = entry.split(|b| *b == b'=').next().unwrap_or_default();
            may == b"yes" || patterns::list(may, name)
        };
        let all = self.grant.variables.iter().cloned().chain(own);
        all.filter(lets).collect()
    }
    /// The variables of a session, in which those of the server count for more than those of
    /// the client, those of the user for more than both, and those of the modules for more than
    /// these. SetEnv counts for more than all but `last` and the ends of the connection.
    ///
    /// The server's own SFTP server gets none of the client's, the user's, and the modules'. With ChrootDirectory
    /// it begins as root, and without it may be all that the user can run: one such as LD_PRELOAD
    /// would bring the user's code into it.
    fn environment(&self, wanted: &Wanted, own: bool) -> Vec<Vec<u8>> {
        let (mut found, user) = match own {
            true => Default::default(),
            false => (wanted.client.to_vec(), self.variables()),
        };
        let Ends { peer, local } = self.ends;
        let (ip, port, here) = (address(peer.ip()), peer.port(), local.port());
        let ends = [
            format!("SSH_CLIENT={ip} {port} {here}"),
            format!("SSH_CONNECTION={ip} {port} {} {here}", address(local.ip())),
        ];
        let modules = self
            .opened
            .as_ref()
            .filter(|_| !own)
            .map(|opened| &opened.variables[..]);
        let own = wanted.system.iter().chain(&wanted.more).cloned();
        let own = own
            .chain(user)
            .chain(modules.unwrap_or_default().iter().cloned())
            .chain(wanted.set.iter().cloned());
        let ends = ends.into_iter().map(String::into_bytes);
        for entry in own.chain(ends).chain(wanted.last.iter().cloned()) {
            visit::put(&mut found, entry);
        }
        found
    }
    /// The records that a session with a terminal leaves, and the login before it.
    fn record(&self, terminal: &mut Terminal, pid: u32) -> bu_utmp::LastLogin {
        // -u0 is there so that nobody waits for DNS.
        let name = Some(self.width)
            .filter(|width| *width > 0)
            .and_then(|_| self.to.host());
        let name = name
            .filter(|name| name.len() <= self.width)
            .map(bu_ssh::config::shown);
        let host = name.unwrap_or_else(|| address(self.ends.peer.ip()));
        let origin = origin(&terminal.name, self.ends.peer.ip(), &host);
        let records = Store(Path::new("/"));
        let name = self.account.name.as_bytes();
        let last = records.last_login(&origin, self.account.uid, name);
        let started = records.started(&origin, pid, name);
        if let Err(error) = last.as_ref().map(drop).and(started.as_ref().map(drop)) {
            fault!("sshd: login records: {}", bu_diag::file_error(error));
        }
        last.unwrap_or_default()
    }
}
/// Whether a shell with this PATH finds a program of this name. One that the account may not see or
/// run is there: its place is no way around that. What stands for something else, such as ~ or
/// $HOME, only the shell itself can find.
fn found(name: &[u8], path: &[u8]) -> bool {
    let is_there = |file: &Path| match file.metadata() {
        Ok(about) => !about.is_dir(),
        Err(error) => {
            use io::ErrorKind::{NotADirectory, NotFound};
            !matches!(error.kind(), NotFound | NotADirectory)
        }
    };
    if name.iter().any(|b| b"~$`*?[{\\".contains(b)) {
        return true;
    }
    let file = Path::new(OsStr::from_bytes(name));
    if name.contains(&b'/') {
        return is_there(file);
    }
    let mut folders = path.split(|b| *b == b':');
    folders.any(|folder| is_there(&Path::new(OsStr::from_bytes(folder)).join(file)))
}
pub fn origin<'a>(line: &'a str, peer: IpAddr, host: &'a str) -> Origin<'a> {
    let mut origin = Origin::local(line.as_bytes());
    origin.host = host.as_bytes();
    match peer {
        IpAddr::V4(peer) => origin.address[..4].copy_from_slice(&peer.octets()),
        IpAddr::V6(peer) => origin.address = peer.octets(),
    }
    origin
}

/// The variables of a session but for those of the user. They are known before the new process is in
/// the directory of ChrootDirectory, where neither the files of the system are, nor what a Match line
/// needs to find the name of the client.
struct Wanted<'a> {
    client: &'a [Vec<u8>],
    /// What every login begins with, also from /etc/environment and /etc/default/locale.
    system: Vec<Vec<u8>>,
    /// Those of SetEnv.
    set: Vec<Vec<u8>>,
    more: Vec<Vec<u8>>,
    last: Vec<Vec<u8>>,
}

/// What a client asks for.
pub enum Asked {
    Shell,
    Command(Vec<u8>),
    Subsystem(Vec<u8>),
}
impl Asked {
    /// The kind of the session, as ChannelTimeout calls it.
    pub fn kind(&self) -> String {
        match self {
            Self::Shell => "session:shell".into(),
            Self::Command(_) => "session:command".into(),
            Self::Subsystem(name) => format!("session:subsystem:{}", String::from_utf8_lossy(name)),
        }
    }
}
/// A program that runs, with our ends of what it reads and writes. With a terminal there is one
/// end for all of it.
pub struct Started {
    pub pid: i32,
    pub input: File,
    pub outputs: [Option<File>; 2],
    /// Whether the client asked for something else than what runs, or for a subsystem, and has
    /// no signals for it.
    pub forced: bool,
}
/// What a session has before its program.
pub struct Setting<'a> {
    pub variables: &'a [Vec<u8>],
    pub terminal: Option<&'a mut Terminal>,
    /// The socket that leads to the client's agent.
    pub agent: Option<&'a Path>,
    /// The client's display.
    pub display: Option<&'a Display>,
    /// The file that says how the user logged in.
    pub steps: Option<&'a Path>,
    /// The network interface of the client's tunnel.
    pub tunnel: Option<String>,
    /// The other programs of this connection that still run.
    pub others: Vec<i32>,
}

/// Start the program of a session. An error is for the log, and the client learns only that
/// nothing runs.
pub fn start(visit: &Visit, asked: Asked, mut setting: Setting) -> Result<Started, String> {
    let subsystem = matches!(asked, Asked::Subsystem(_));
    let mut forced = subsystem;
    let sftp;
    let asked = match asked {
        Asked::Shell => Program::Shell,
        Asked::Command(command) => Program::Command(command),
        Asked::Subsystem(name) => {
            let command = visit.subsystem(&name);
            sftp =
                command.ok_or_else(|| format!("no subsystem {}", bu_ssh::config::shown(&name)))?;
            match crate::keywords::serves_sftp(&sftp) {
                true => Program::Sftp(sftp),
                false => Program::Command(sftp),
            }
        }
    };
    let rule = Some(visit.word("forcecommand")).filter(|rule| !rule.eq_ignore_ascii_case(b"none"));
    // Neither a subsystem nor the command of the configuration comes with it.
    let rc = !subsystem && rule.is_none() && visit.says_yes("permituserrc") && visit.grant.rc;
    let rule = rule.or(visit.grant.command.as_deref());
    forced |= rule.is_some();
    let (program, original) = visit::program(rule, asked);
    let (program, sftp) = match program {
        Program::Sftp(command) if !visit::is_internal(&command) => {
            (Program::Command(command), true)
        }
        other => (other, false),
    };
    let (mut more, mut last) = (Vec::new(), Vec::new());
    if let Some(original) = original {
        last.push([b"SSH_ORIGINAL_COMMAND=", &original[..]].concat());
    }
    if let Some(terminal) = &setting.terminal {
        last.push(format!("SSH_TTY=/dev/{}", terminal.name).into_bytes());
        if !terminal.term.is_empty() {
            more.push(format!("TERM={}", terminal.term).into_bytes());
        }
    }
    if let Some(path) = setting.agent {
        more.push([b"SSH_AUTH_SOCK=", path.as_os_str().as_bytes()].concat());
    }
    if let Some(cache) = &visit.cache {
        more.push(format!("KRB5CCNAME={}", cache.name()).into_bytes());
    }
    if let Some(display) = setting.display {
        more.push(format!("DISPLAY={}", display.name).into_bytes());
    }
    if let Some(name) = &setting.tunnel {
        last.push(format!("SSH_TUNNEL={name}").into_bytes());
    }
    if let Some(path) = setting.steps {
        last.push([b"SSH_USER_AUTH=", path.as_os_str().as_bytes()].concat());
    }
    let mut system = session::login_environment(&visit.account, None);
    #[cfg(target_os = "linux")]
    system.push("PATH=/usr/local/bin:/usr/bin:/bin:/usr/games".into());
    let files = match visit.opened {
        // The modules have the files, and say where the mail is.
        Some(_) if !CLASSES => session::own_variables(&visit.account.name)
            .into_iter()
            .filter(|(name, _)| name != "MAIL")
            .collect(),
        _ => session::system_variables(&visit.account.name),
    };
    system.extend(
        files
            .into_iter()
            .map(|(name, value)| format!("{name}={value}")),
    );
    let confinement = visit.confinement()?;
    // Below another root there is no such folder.
    if let Some(folder) = visit.folder.as_ref().filter(|_| confinement.is_none()) {
        system.push(format!(
            "{}={}",
            bu_login::runtime::VARIABLE,
            folder.display()
        ));
    }
    let set = visit.config.values("setenv", Some(&visit.to));
    let wanted = Wanted {
        client: setting.variables,
        system: system.into_iter().map(String::into_bytes).collect(),
        set: set.cloned().unwrap_or_default(),
        more,
        last,
    };
    let mut plan = Plan::new(visit, program, confinement)?;
    plan.rc = rc;
    plan.sftp = sftp;
    plan.display = setting.display;

    let said = |what: &str| {
        let what = what.to_owned();
        move |error: io::Error| format!("{what}: {}", bu_diag::file_error(&error))
    };
    let slave = match &mut setting.terminal {
        Some(terminal) => terminal.slave.take(),
        None => None,
    };
    let (ours, theirs) = match &setting.terminal {
        Some(terminal) => {
            let slave = slave.ok_or("the terminal has a program already")?;
            let copy = || terminal.master.try_clone().map_err(said("terminal"));
            (
                Ours(copy()?, [Some(copy()?), None]),
                Theirs::Terminal(slave),
            )
        }
        None => as_user(&visit.account, || pipes(!subsystem)).map_err(said("pipe"))?,
    };
    match shell::fork().map_err(said("fork"))? {
        Fork::Child => {
            let why = plan.run(theirs, setting.terminal, &setting.others, &wanted);
            // Standard error is the client's by now.
            let line = format!("sshd: session for '{}' refused: {why}", visit.account.name);
            journal::also(&line);
            bu_sys::eprintln!("{line}");
            exit(1)
        }
        Fork::Parent(pid) => {
            note!(
                "sshd: {} (pid {pid}) for user '{}'",
                plan.what,
                visit.account.name
            );
            if let Some(terminal) = setting.terminal {
                // The records are the business of the new process, and their end is ours.
                terminal.recorded = bu_sys::user_ids().1 == 0;
            }
            let Ours(input, outputs) = ours;
            Ok(Started {
                pid,
                input,
                outputs,
                forced,
            })
        }
    }
}

struct Ours(File, [Option<File>; 2]);
enum Theirs {
    Terminal(File),
    Pipes([OwnedFd; 3]),
}
/// What a subsystem writes to its standard error goes nowhere, as in the original. It must not
/// have the log of the server, in which it could write what it likes, or which it could empty.
/// The user makes them: only the owner of a pipe can open it by a name such as /dev/stderr.
fn pipes(client_reads_errors: bool) -> io::Result<(Ours, Theirs)> {
    let (input, ours) = io::pipe()?;
    let (out, output) = io::pipe()?;
    let (ours, out) = (OwnedFd::from(ours), OwnedFd::from(out));
    bu_sys::nonblocking(ours.as_fd())?;
    bu_sys::nonblocking(out.as_fd())?;
    let (err, error) = if client_reads_errors {
        let (err, error) = io::pipe()?;
        let err = OwnedFd::from(err);
        bu_sys::nonblocking(err.as_fd())?;
        (Some(File::from(err)), error.into())
    } else {
        let null = File::options().write(true).open("/dev/null")?;
        (None, null.into())
    };
    Ok((
        Ours(ours.into(), [Some(out.into()), err]),
        Theirs::Pipes([input.into(), output.into(), error]),
    ))
}

/// The variables as names and values.
fn variables(entries: &[Vec<u8>]) -> Environment {
    let part = |bytes: &[u8]| OsString::from_vec(bytes.to_vec());
    let split = |entry: &Vec<u8>| {
        let at = entry.iter().position(|b| *b == b'=')?;
        Some((part(&entry[..at]), part(&entry[at + 1..])))
    };
    Environment::new(&entries.iter().filter_map(split).collect::<Vec<_>>())
}

/// What the new process does. Everything that can fail without a word to the client is decided
/// before there is one.
struct Plan<'a> {
    visit: &'a Visit<'a>,
    /// The file of the program, and its arguments from its name on.
    path: Vec<u8>,
    words: Vec<Vec<u8>>,
    /// For the log.
    what: &'static str,
    /// A login shell begins with the message of the day.
    greets: bool,
    /// Whether ~/.ssh/rc can run before it.
    rc: bool,
    /// The display whose cookie the account has to get.
    display: Option<&'a Display>,
    /// It is the SFTP server that is this program too.
    own: bool,
    /// The shell runs an sftp-server, for which this program can stand in.
    sftp: bool,
    /// Nothing runs, because only SFTP is allowed.
    closed: bool,
    confinement: Option<PathBuf>,
    /// The program becomes the account by itself, because it is not in the directory.
    later: bool,
}
impl<'a> Plan<'a> {
    fn new(
        visit: &'a Visit,
        program: Program,
        confinement: Option<PathBuf>,
    ) -> Result<Self, String> {
        let shell = visit.account.shell.as_bytes();
        let name = shell.rsplit(|b| *b == b'/').next().unwrap_or(shell);
        let own = visit.own.as_os_str().as_bytes().to_vec();
        let (path, words, what) = match program {
            Program::Shell => (shell.to_vec(), vec![[b"-", name].concat()], "shell started"),
            Program::Command(command) => {
                // RFC 4254 section 6.5: the command string goes to the shell unchanged, and an
                // argument cannot carry a NUL byte.
                if command.contains(&0) {
                    return Err("the command contains a NUL byte".into());
                }
                let words = vec![name.to_vec(), b"-c".to_vec(), command];
                (shell.to_vec(), words, "exec request")
            }
            Program::SftpOnly => (Vec::new(), Vec::new(), "exec request"),
            Program::Sftp(command) => {
                let confinement = confinement.or_else(|| visit.jail().map(|_| "/".into()));
                let mut words = match &confinement {
                    Some(dir) => vec![
                        b"sshd".to_vec(),
                        match visit.opened {
                            Some(_) if !CLASSES => b"--opened-sftp-server".to_vec(),
                            _ => b"--confined-sftp-server".to_vec(),
                        },
                        dir.as_os_str().as_bytes().to_vec(),
                        visit.account.name.as_bytes().to_vec(),
                    ],
                    None => vec![b"sshd".to_vec(), b"--sftp-server".to_vec()],
                };
                let options = bu_ssh::config::words(&command).unwrap_or_default();
                words.extend(options.into_iter().skip(1));
                let later = confinement.is_some();
                return Ok(Self {
                    visit,
                    path: own,
                    words,
                    what: "sftp started",
                    greets: false,
                    rc: false,
                    display: None,
                    own: true,
                    sftp: false,
                    closed: false,
                    confinement,
                    later,
                });
            }
        };
        Ok(Self {
            visit,
            greets: what == "shell started",
            words,
            what,
            rc: false,
            display: None,
            own: false,
            sftp: false,
            closed: path.is_empty(),
            path,
            confinement,
            later: false,
        })
    }
    /// Become the program. The answer is why that failed.
    fn run(
        &self,
        ends: Theirs,
        terminal: Option<&mut Terminal>,
        others: &[i32],
        wanted: &Wanted,
    ) -> String {
        let command = self.words.last().filter(|_| self.sftp);
        let within = self.confinement.as_deref();
        let stand_in = command.and_then(|command| self.visit.stand_in(command, within, wanted));
        match self.prepare(ends, terminal, others) {
            Ok(()) => {}
            Err(why) => return why,
        }
        if self.closed {
            // The directory of ChrootDirectory has no shell that could say it.
            let line = b"This service allows sftp connections only.\n";
            let _ = io::stdout().lock().write_all(line);
            exit(1);
        }
        let mut words: Vec<&[u8]> = self.words.iter().map(Vec::as_slice).collect();
        if let (Some(own), Some(command)) = (&stand_in, words.last_mut()) {
            *command = own;
        }
        let own = self.own || stand_in.is_some();
        let environment = self.visit.environment(wanted, own);
        if journal::debugs() && !self.own {
            let lines = environment.iter().map(|entry| bu_ssh::config::shown(entry));
            let lines: String = lines.map(|entry| format!("  {entry}\n")).collect();
            bu_sys::eprint!("Environment:\n{lines}");
        }
        let environment = variables(&environment);
        if !self.own {
            self.begin(&environment);
        }
        let words: Vec<&OsStr> = words.into_iter().map(OsStr::from_bytes).collect();
        let error = environment.exec_first(&[self.path.clone()], &words);
        let path = String::from_utf8_lossy(&self.path);
        format!("cannot run {path}: {}", bu_diag::file_error(&error))
    }
    fn prepare(
        &self,
        ends: Theirs,
        terminal: Option<&mut Terminal>,
        others: &[i32],
    ) -> Result<(), String> {
        let account = &self.visit.account;
        let said = |what: &'static str| {
            move |error: io::Error| format!("{what}: {}", bu_diag::file_error(&error))
        };
        fresh_signals();
        // The session is the program's, whether it has a terminal or not.
        bu_sys::process::setsid().map_err(said("setsid"))?;
        let barred = self
            .visit
            .barred
            .clone()
            .or_else(|| self.visit.one_too_many(others));
        if let Some(rules) = self.visit.rules.as_ref().filter(|_| barred.is_none()) {
            // A session that cannot start is no login, so this comes before the records.
            let further = self.confinement.as_deref().map(|dir| move || confine(dir));
            if let Err(why) = rules.rehearse(further.as_ref().map(|enter| enter as _)) {
                fault!("sshd: session for '{}' refused: {why}", account.name);
                exit(REFUSED);
            }
        }
        let mut previous = bu_utmp::LastLogin::default();
        let ends = match ends {
            Theirs::Terminal(slave) => {
                set_controlling_terminal(slave.as_fd()).map_err(said("terminal"))?;
                let own = std::process::id() as i32;
                set_foreground_group(slave.as_fd(), own).map_err(said("terminal"))?;
                if let Some(terminal) = terminal {
                    if bu_sys::user_ids().1 == 0 && barred.is_none() {
                        previous = self.visit.record(terminal, std::process::id());
                    }
                }
                let copy = || {
                    slave
                        .try_clone()
                        .map(OwnedFd::from)
                        .map_err(said("terminal"))
                };
                [copy()?, copy()?, copy()?]
            }
            Theirs::Pipes(ends) => ends,
        };
        for (to, end) in ends.iter().enumerate() {
            redirect(end, to as u32).map_err(said("dup2"))?;
        }
        drop(ends);
        // A process that has the server's end of a terminal, of this session or another one, would
        // never learn that the client is gone. Changing a password waits for that client.
        close_from(3).map_err(said("close"))?;
        if let Some(line) = barred {
            if !line.is_empty() {
                let _ = io::stdout()
                    .lock()
                    .write_all(format!("{line}\n").as_bytes());
            }
            exit(REFUSED);
        }
        if self.visit.stale {
            exit(change_password(
                account,
                self.visit.opened.is_some() && !CLASSES,
            ));
        }
        if let Some(opened) = self.visit.opened.as_ref().filter(|_| self.later) {
            bu_sys::process::setgroups(&account.groups).map_err(said("setgroups"))?;
            opened.prepare();
        }
        if !self.later {
            let home = self.visit.enter(self.confinement.as_deref())?;
            if let (Err(error), None) = (home, &self.confinement) {
                let why = bu_diag::file_error(&error);
                bu_sys::eprintln!("Could not chdir to home directory {}: {why}", account.home);
            }
        }
        if self.greets && bu_sys::terminal_attributes(io::stdin().as_fd()).is_ok() {
            self.greet(&previous);
        }
        Ok(())
    }
    /// Run ~/.ssh/rc, or /etc/ssh/sshrc for a user without one, and go on after it, whatever
    /// became of it. The shell of the account runs sh(1) for it, as for any command, so that an
    /// account without a shell has none of it. It reads the cookie for the client's display. Without
    /// either file, xauth(1) gets that.
    fn begin(&self, environment: &Environment) {
        let account = &self.visit.account;
        let own = Path::new(&account.home).join(".ssh/rc");
        let system = Path::new("/etc/ssh/sshrc");
        let file = match self.rc && own.is_file() {
            true => Some(own.as_path()),
            false => Some(system).filter(|file| file.is_file()),
        };
        let shell = account.shell.as_bytes();
        let name = shell.rsplit(|b| *b == b'/').next().unwrap_or(shell);
        let command = file.map(|file| {
            let file = visit::quoted(file.as_os_str().as_bytes());
            [b"/bin/sh ", &file[..]].concat()
        });
        let (path, words, input) = match (&command, self.display) {
            (Some(command), display) => {
                let words = vec![name, b"-c", command];
                (shell, words, display.map(Display::cookie))
            }
            (None, Some(display)) => {
                let words = vec![&display.xauth[..], b"-q", b"-"];
                (&display.xauth[..], words, Some(display.commands()))
            }
            (None, None) => return,
        };
        let shown = String::from_utf8_lossy(path);
        let words: Vec<_> = words.into_iter().map(OsStr::from_bytes).collect();
        // It fits into a pipe, so that nobody has to wait with writing it.
        let input = || match input {
            Some(text) => {
                let (end, mut start) = io::pipe()?;
                start.write_all(text.as_bytes())?;
                Ok(OwnedFd::from(end))
            }
            None => File::open("/dev/null").map(OwnedFd::from),
        };
        match shell::fork() {
            Ok(Fork::Child) => {
                let input = input().and_then(|input| redirect(&input.as_fd(), 0));
                let error = match input {
                    Ok(()) => environment.exec_first(&[path.to_vec()], &words),
                    Err(error) => error,
                };
                bu_sys::eprintln!("{shown}: {}", bu_diag::file_error(&error));
                exit(1)
            }
            Ok(Fork::Parent(pid)) => {
                while matches!(shell::wait(pid, true, false), Err(e) if e.kind() == io::ErrorKind::Interrupted)
                {
                }
            }
            Err(error) => {
                bu_sys::eprintln!("{shown}: {}", bu_diag::file_error(&error));
            }
        }
    }
    /// What a login shell shows first: what modules say of the session, when the account logged in
    /// before, and the message of the day. A ~/.hushlogin file keeps both away.
    fn greet(&self, previous: &bu_utmp::LastLogin) {
        let config = self.visit.config;
        if Path::new(&self.visit.account.home)
            .join(".hushlogin")
            .exists()
        {
            return;
        }
        let mut text = self
            .visit
            .opened
            .as_ref()
            .map_or_else(Vec::new, |opened| opened.texts.clone());
        if previous.seconds != 0 && config.says_yes("printlastlog", None) {
            let format = "%a %b %e %H:%M:%S %Y";
            let time = bu_utmp::date(&bu_utmp::zone(), previous.seconds, format);
            text.extend_from_slice(b"Last login: ");
            text.extend_from_slice(time.as_bytes());
            if !previous.host.is_empty() {
                text.extend_from_slice(b" from ");
                text.extend_from_slice(&bu_utmp::message::printable(&previous.host));
            }
            text.extend_from_slice(b"\r\n");
        }
        if config.says_yes("printmotd", None) {
            text.extend(std::fs::read("/etc/motd").unwrap_or_default());
        }
        let mut out = io::stdout().lock();
        let _ = out.write_all(&text).and_then(|()| out.flush());
    }
}

/// What a session is for when the password has to be changed. The answer is its status, as in the
/// original, whose client has to log in again. With modules it goes by the rules of passwd(1).
fn change_password(account: &Account, by_modules: bool) -> i32 {
    let (stdin, stdout) = (io::stdin(), io::stdout());
    if bu_sys::terminal_attributes(stdin.as_fd()).is_err() {
        bu_sys::eprintln!(
            "WARNING: Your password has expired.\nPassword change required but no TTY available."
        );
        return 1;
    }
    let input = Input::with_output(stdin.as_fd(), stdout.as_fd(), None, &ENDING);
    input.print(
        b"WARNING: Your password has expired.\n\
          You must change your password now and log in again!\n",
    );
    let failed = |error: io::Error| Stop::Failed(bu_diag::file_error(&error).to_string());
    let renew = || {
        let _stop = Held::set(&[signal::SIGTSTP], Sigaction::ignore()).map_err(failed)?;
        let _ending = input.catch().map_err(failed)?;
        if !by_modules {
            return bu_login::renew(&account.name, |prompt| input.secret(prompt));
        }
        let mut talk = Speaker::new(|hidden, prompt| typed(&input, hidden, prompt));
        // The owner has to know the old password, although this process is still root's.
        let code = new_password(
            account.name.as_bytes(),
            account.uid,
            Default::default(),
            &mut talk,
        );
        match talk.stopped() {
            _ if code.is_success() => Ok(()),
            Some(stop @ Stop::Signal(_)) => Err(stop),
            _ => {
                talk.wait_out();
                Err(Stop::Failed(code.text().into()))
            }
        }
    };
    match renew() {
        Ok(()) => {
            input.print(b"passwd: password updated successfully\n");
            0
        }
        Err(Stop::Signal(signal)) => input::die(signal),
        Err(why) => {
            if let Stop::Failed(why) = why {
                input.print(format!("passwd: {why}\n").as_bytes());
            }
            input.print(b"passwd: password unchanged\n");
            // The status of passwd(1) there.
            10
        }
    }
}
/// What may end a session that waits for a password.
const ENDING: [i32; 4] = [
    signal::SIGHUP,
    signal::SIGINT,
    signal::SIGQUIT,
    signal::SIGTERM,
];

/// Take back what this server, and whoever started it, ignores or holds back. A program keeps
/// both across execve(2), and would then miss that a pipe has no reader.
pub fn fresh_signals() {
    let usual = Sigaction::default_action();
    // The two that no one can change say so.
    for number in 1..=64 {
        let _ = signal::sigaction(number, Some(&usual), None);
    }
    let _ = signal::sigprocmask(signal::SIG_SETMASK, Some(&0), None);
}

/// The status of a session that limits.conf(5) does not let begin, as in Debian's.
const REFUSED: i32 = 254;

/// Enter the directory of ChrootDirectory for good.
fn confine(dir: &Path) -> Result<(), String> {
    access::check_path(dir, [0, 0], true)?;
    let name =
        CString::new(dir.as_os_str().as_bytes()).map_err(|_| "a NUL in the root directory")?;
    let said = |error: io::Error| format!("chroot: {}", bu_diag::file_error(&error));
    bu_sys::process::chroot(&name).map_err(said)?;
    std::env::set_current_dir("/").map_err(said)
}

/// Become the account, with what limits.conf(5) gives it beyond the limits that this process has
/// already, and within the directory of ChrootDirectory. The answer is whether it is in its home,
/// and not in the root directory.
pub fn enter(
    account: &Account,
    confinement: Option<&Path>,
    rules: Option<&Rules>,
    opened: Option<&Opened>,
) -> Result<io::Result<()>, String> {
    let root = Path::new("/");
    let mask = match opened {
        Some(opened) if !CLASSES => opened.mask,
        _ => LoginDefs::read(root).session_umask(root, account, 0o022),
    };
    if let Some(opened) = opened {
        opened.prepare();
    }
    if let Some(rules) = rules {
        rules.set_limits(|limit| limit == Limit::FileSize);
        rules.begin()?;
    }
    if let Some(dir) = confinement {
        confine(dir)?;
    }
    // A server that is not root's has only its own account.
    if bu_sys::user_ids().1 == 0 {
        session::take_identity(account)?;
    }
    bu_sys::replace_umask(mask);
    let home = std::env::set_current_dir(&account.home);
    if home.is_err() {
        let _ = std::env::set_current_dir("/");
    }
    Ok(home)
}

/// The SFTP worker of a session with a ChrootDirectory: the arguments after
/// the first are the directory, the account, and the options. The server starts it as root,
/// because the program is not in the directory, and it gives root up before it
/// reads a request. In a session that modules opened it keeps the groups and the mask that the
/// server gave it from there.
pub fn confined_sftp(args: &[Vec<u8>]) -> ExitCode {
    let [way, dir, user, options @ ..] = args else {
        return ExitCode::FAILURE;
    };
    let dir = Path::new(OsStr::from_bytes(dir));
    let user = String::from_utf8_lossy(user);
    // The names of -d come from the files outside of the directory.
    let task = sftp_server::read(options, &user);
    let entered = session::inspect(Path::new("/"), &user).and_then(|status| {
        let mut account = status.entry.account;
        if way == b"--opened-sftp-server" {
            account.groups = bu_sys::privilege::groups()
                .map_err(|error| bu_diag::file_error(&error).to_string())?;
            return enter(&account, Some(dir), None, Some(&Opened::as_is()));
        }
        let rules = Rules::read("sshd", &account);
        enter(&account, Some(dir), Some(&rules), None)
    });
    match entered {
        Ok(_) => crate::sftp_worker(task),
        Err(why) => {
            bu_sys::eprintln!("sshd: session for {user:?} refused: {why}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Read, os::unix::fs::PermissionsExt};

    fn visit<'a>(config: &'a Config, [uid, gid]: [u32; 2], server: &'a Path) -> Visit<'a> {
        let own = "127.0.0.1:22".parse().unwrap();
        Visit {
            config,
            to: Connection::default(),
            ends: Ends {
                peer: own,
                local: own,
            },
            account: Account {
                name: "me".into(),
                uid,
                gid,
                gecos: String::new(),
                home: "/".into(),
                shell: "/bin/sh".into(),
                groups: vec![gid],
            },
            grant: Grant::default(),
            own: server,
            rules: None,
            barred: None,
            stale: false,
            steps: Vec::new(),
            width: 0,
            opened: None,
            folder: None,
            cache: None,
        }
    }
    /// The user of this process.
    fn me() -> [u32; 2] {
        [
            bu_sys::user_ids().0,
            bu_sys::privilege::ids(true).unwrap()[0],
        ]
    }
    /// What the program of a session writes, with a variable of the client's.
    fn output(asked: Asked, server: &Path) -> String {
        let settings = crate::config::tests::settings(&[], "");
        let visit = visit(&settings.config, me(), server);
        let setting = Setting {
            others: Vec::new(),
            variables: &[b"LD_NONE=x".to_vec()],
            terminal: None,
            agent: None,
            display: None,
            tunnel: None,
            steps: None,
        };
        let started = start(&visit, asked, setting).unwrap();
        let (_, status) = shell::wait(started.pid, true, false).unwrap().unwrap();
        let [Some(mut out), _] = started.outputs else {
            panic!("no output")
        };
        let mut text = String::new();
        out.read_to_string(&mut text).unwrap();
        assert!(status.success());
        text
    }

    /// This program ignores SIGPIPE, as every one in Rust does. A program of a session must not,
    /// or `yes | head -1` complains.
    #[test]
    fn a_program_begins_with_the_usual_signals() {
        let asked = Asked::Command(b"grep -E '^Sig(Blk|Ign)' /proc/self/status".to_vec());
        let none = "0000000000000000";
        let text = output(asked, Path::new("/none"));
        assert_eq!(text, format!("SigBlk:\t{none}\nSigIgn:\t{none}\n"));
    }

    /// The SFTP server begins as root when there is a ChrootDirectory, and a variable for the
    /// loader would bring code of the user's into it. No subsystem has the log of the server.
    #[test]
    fn the_sftp_server_gets_neither_variables_nor_the_log() {
        let script = b"echo ${LD_NONE-none}; readlink /proc/self/fd/2";
        let asked = Asked::Command(script.to_vec());
        let text = output(asked, Path::new("/none"));
        assert!(text.starts_with("x\npipe:"), "{text}");
        let place = std::env::temp_dir().join(format!("sshd-own-{}", std::process::id()));
        std::fs::create_dir(&place).unwrap();
        let own = place.join("sshd");
        std::fs::write(&own, [b"#!/bin/sh\n", &script[..], b"; echo $*"].concat()).unwrap();
        std::fs::set_permissions(&own, PermissionsExt::from_mode(0o755)).unwrap();
        let text = output(Asked::Subsystem(b"sftp".to_vec()), &own);
        assert_eq!(text, "none\n/dev/null\n--sftp-server\n");
        std::fs::remove_dir_all(place).unwrap();
    }

    /// A name or a path, in a root directory or without one: what is there runs, also when it is
    /// closed to the account. When it is nowhere, sshd's own server stands in where it is itself.
    #[test]
    fn our_server_stands_in_only_for_a_program_that_is_nowhere() {
        // Only root can make a root directory, in which only root can change anything.
        let root = bu_sys::user_ids().1 == 0;
        let place = if root {
            "/run".into()
        } else {
            std::env::temp_dir()
        };
        let place = place.join(format!("sshd-stand-in-{}", std::process::id()));
        let (bin, server) = (place.join("bin"), place.join("sbin/sshd"));
        let program = bin.join("sftp-server");
        let mode = |file: &Path, mode| {
            std::fs::set_permissions(file, PermissionsExt::from_mode(mode)).unwrap()
        };
        for folder in [&bin, &place.join("sbin")] {
            std::fs::create_dir_all(folder).unwrap();
            mode(folder, 0o755);
        }
        mode(&place, 0o755);
        let settings = crate::config::tests::settings(&[], "");
        // An account that is not root's has less to see.
        let ids = if root { [65534; 2] } else { me() };
        for jail in [None, Some(place.as_path())]
            .into_iter()
            .take(1 + usize::from(root))
        {
            // As the session sees them.
            let seen = |file: &Path| match jail {
                Some(jail) => Path::new("/").join(file.strip_prefix(jail).unwrap()),
                None => file.to_owned(),
            };
            let own = seen(&server);
            let visit = visit(&settings.config, ids, &own);
            let wanted = Wanted {
                client: &[],
                system: vec![format!("PATH=/none:{}", seen(&bin).display()).into_bytes()],
                set: Vec::new(),
                more: Vec::new(),
                last: Vec::new(),
            };
            let path = seen(&program).display().to_string();
            for name in ["sftp-server", &path] {
                let stands_in = || {
                    let command = format!("{name} -R");
                    let found = visit.stand_in(command.as_bytes(), jail, &wanted);
                    found.map(|command| String::from_utf8(command).unwrap())
                };
                let ours = format!("'{}' '--sftp-server' '-R'", own.display());
                std::fs::write(&server, "").unwrap();
                mode(&server, 0o755);
                assert_eq!(stands_in(), Some(ours), "{name} is nowhere");
                std::fs::write(&program, "").unwrap();
                assert_eq!(stands_in(), None, "{name}");
                mode(&bin, 0o000);
                assert_eq!(stands_in(), None, "{name} is closed");
                mode(&bin, 0o755);
                std::fs::remove_file(&server).unwrap();
                assert_eq!(stands_in(), None, "{name} without sshd");
                std::fs::remove_file(&program).unwrap();
                assert_eq!(stands_in(), None, "neither {name} nor sshd");
            }
        }
        std::fs::remove_dir_all(place).unwrap();
        assert!(found(b"~/sftp-server", b"") && found(b"$HOME/sftp-server", b""));
    }
}
