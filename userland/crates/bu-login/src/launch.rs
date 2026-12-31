//! Become the account, then replace this process with its program. Between
//! the identity change and exec come the umask, the home directory, and the
//! greeting, which must happen with the account's own rights.
use super::{
    complain,
    config::Config,
    job,
    limits::{self, Rules},
    pam::Behind,
    proxy, session,
    taps::Theirs,
};
use bu_accounts::{self as accounts, Account};
use bu_iolog::Tape;
use bu_sys::{
    accounts::session::{foreground_group, give_up_terminal, set_foreground_group, take_over_terminal},
    events::{Interest, Poller},
    handlers::caught,
    launch,
    shell::{self, Fork, Limit},
    signal::{self, *},
    Signal, SignalSet,
};
use std::{
    collections::BTreeMap,
    ffi::{CString, OsStr, OsString},
    io,
    os::{
        fd::AsFd,
        unix::{
            ffi::{OsStrExt, OsStringExt},
            process::{CommandExt, ExitStatusExt},
        },
    },
    path::Path,
    process::{Command, ExitStatus},
    sync::Arc,
    time::{Duration, Instant},
};

pub type Env = BTreeMap<OsString, OsString>;
/// Resource limits and their soft and hard values.
pub type Limits = Vec<(Limit, [Option<u64>; 2])>;
/// Resource limits, each with the values to take when the system refuses the first ones.
pub type Ceilings = Vec<(Limit, [[Option<u64>; 2]; 2])>;

/// For a set-user-ID program. A low limit must not stop an account file from
/// being read or a refusal from being logged. The result has the caller's
/// limits, for the program that runs later.
pub fn raise_limits() -> Limits {
    let mut limits = Vec::new();
    if bu_sys::user_ids().1 != 0 {
        return limits;
    }
    for which in [
        Limit::Cpu,
        Limit::FileSize,
        Limit::Data,
        Limit::AddressSpace,
        Limit::Files,
    ] {
        let Ok(values) = shell::limit(which) else {
            continue;
        };
        let wanted = match which {
            Limit::Files => values.map(|v| v.map(|n| n.max(64))),
            _ => [None, None],
        };
        if wanted != values && shell::set_limit(which, wanted).is_ok() {
            limits.push((which, values));
        }
    }
    limits
}

/// How the program relates to the caller's session.
pub enum Session<'a> {
    /// Replace this process, or stay behind if a session is to be closed.
    Same,
    /// The same for login(1), which leads the session of its terminal: if it stays behind, the
    /// program leads a new one there. This gives the terminal to its user, while nobody else can
    /// have it, and only if the program has it.
    Login(&'a dyn Fn() -> Result<(), String>),
    /// The same, for a command whose streams go into a log.
    Taped(Theirs),
    /// Run in a session of its own without a controlling terminal.
    New,
    /// Run in a session of its own on a new pseudoterminal.
    Pty,
    /// Run on a new pseudoterminal as a job of the caller's shell, whose
    /// terminal this is. A command that starts in the background gets false.
    Job(std::fs::File, bool),
}

pub struct Start<'a> {
    pub name: &'a str,
    /// With the groups and the primary group the program is to have.
    pub account: &'a Account,
    pub umask: u32,
    /// The caller's resource limits, if this program raised its own.
    pub limits: &'a [(Limit, [Option<u64>; 2])],
    /// What limits.conf(5) says about the session, which counts for more.
    pub rules: Option<&'a Rules>,
    /// The limits that the program itself sets, which count for more than both.
    pub ceilings: &'a [(Limit, [[Option<u64>; 2]; 2])],
    /// Another root directory. The program starts in its `/`, unless what follows
    /// here says otherwise, and the paths of all that follows are in it.
    pub root: Option<&'a OsStr>,
    pub enter_home: bool,
    /// Another directory to run in, which has to exist.
    pub directory: Option<&'a OsStr>,
    /// How long the program may take on a terminal of its own (`Session::Job`).
    pub timeout: Option<Duration>,
    pub env: Env,
    pub file: OsString,
    /// The program itself, where `file` is its name in /dev/fd. Another root
    /// directory need not have that.
    pub open: Option<&'a std::fs::File>,
    pub arg0: OsString,
    pub args: Vec<OsString>,
    /// What to print once the identity and the directory are the account's.
    pub greet: Option<&'a dyn Fn()>,
    /// Keep the program from running others. Where the system has no way to
    /// do that, it does not run.
    pub noexec: bool,
    /// Whether /bin/sh runs a file that the system takes for no program, as
    /// execvp(3) has it.
    pub shell_scripts: bool,
    /// The log of the session, for `Session::Job`. The other sessions have none.
    pub tape: Option<&'a Arc<Tape>>,
    /// What to do when a command on a terminal of its own has ended, with its
    /// status or the signal that killed it. After a signal this process ends
    /// the same way.
    pub ended: Option<&'a dyn Fn(Result<u8, i32>)>,
    /// The session that ends with the program, if modules have opened one. `account`,
    /// `umask`, and `limits` are as it made them, and there are no `rules`.
    pub opened: Option<&'a dyn Behind>,
}

/// Refuse the session of a user who has too many, or say why not.
pub fn admit(program: &str, rules: &Rules) -> Result<(), u8> {
    rules.admit().map_err(|why| {
        bu_sys::eprintln!("{why}");
        no_session(program);
        1
    })
}
/// The same for one whose priority or root directory cannot be set, for a program that
/// records the session before it starts.
pub fn rehearse(program: &str, rules: &Rules) -> Result<(), u8> {
    rules.rehearse(None).map_err(|_| {
        no_session(program);
        1
    })
}
/// What Debian's programs say when a session cannot begin. The system's log has the reason.
fn no_session(program: &str) {
    let lines: &[&[u8]] = match program {
        "login" => return bu_sys::eprintln!("\nPermission denied"),
        "sudo" | "sudoedit" => {
            &[b"pam_open_session: Permission denied", b"policy plugin failed session initialization"]
        }
        _ => &[b"cannot open session: Permission denied"],
    };
    lines.iter().for_each(|line| complain(program, &[line]));
}

/// A login environment: the account's values over the variables `keep`
/// selects from the caller's environment.
pub fn login_env(
    account: &Account,
    config: &Config,
    root_path: [&'static str; 2],
    default_term: Option<&str>,
    keep: impl Fn(&OsStr) -> bool,
) -> Env {
    let mut env: Env = std::env::vars_os()
        .filter(|(key, _)| key != "TERM" && keep(key))
        .collect();
    let term = std::env::var("TERM").ok().filter(|term| !term.is_empty());
    let mut set = |key: &str, value: &[u8]| {
        env.insert(key.into(), OsStr::from_bytes(value).into());
    };
    for item in session::login_environment(account, term.as_deref().or(default_term)) {
        if let Some((key, value)) = item.split_once('=') {
            set(key, value.as_bytes());
        }
    }
    if let Some(path) = config.path(&path_items(account, root_path)) {
        set("PATH", path);
    }
    set("MAIL", format!("/var/mail/{}", account.name).as_bytes());
    env
}

/// Put the variables that the system gives each session in place of the caller's.
pub fn add_system_variables(env: &mut Env, account: &Account) {
    let system = session::system_variables(&account.name).into_iter();
    env.extend(system.map(|(name, value)| (name.into(), value.into())));
}

/// The login.defs(5) items for root's PATH, the one that wins first. login
/// and su rank them differently.
pub const LOGIN_ROOT_PATH: [&str; 2] = ["ENV_ROOTPATH", "ENV_SUPATH"];
pub const SU_ROOT_PATH: [&str; 2] = ["ENV_SUPATH", "ENV_ROOTPATH"];

/// The login.defs(5) items that set this account's PATH.
pub fn path_items(account: &Account, root: [&'static str; 2]) -> Vec<&'static str> {
    if account.uid == 0 {
        root.to_vec()
    } else {
        vec!["ENV_PATH"]
    }
}

/// A login shell's own name starts with a dash.
pub fn arg0(shell: &OsStr, login: bool) -> OsString {
    let name = shell.as_bytes().rsplit(|&b| b == b'/').next();
    let dash: &[u8] = if login { b"-" } else { b"" };
    OsString::from_vec([dash, name.unwrap_or(b"sh")].concat())
}

impl Start<'_> {
    pub(super) fn command(&self) -> Command {
        let mut command = Command::new(&self.file);
        command
            .arg0(&self.arg0)
            .args(&self.args)
            .env_clear()
            .envs(&self.env);
        command
    }
    fn enter_root(&self) -> accounts::Result<()> {
        let Some(root) = self.root else {
            return Ok(());
        };
        let enter = || {
            bu_sys::process::chroot(&CString::new(root.as_bytes())?)?;
            std::env::set_current_dir("/")
        };
        enter().map_err(|e: io::Error| {
            let why = bu_diag::file_error(&e);
            format!("unable to change root to {}: {why}", root.display())
        })
    }
    /// Returns only on failure, with the status a shell would report.
    pub(super) fn replace(&self, mut command: Command) -> u8 {
        for &(limit, values) in self.limits {
            if let Err(e) = shell::set_limit(limit, values) {
                complain(self.name, &[b"restore limits: ", bu_diag::file_error(&e).as_bytes()]);
                return 1;
            }
        }
        if self.rules.is_some_and(|rules| rules.apply().is_err()) {
            no_session(self.name);
            return 1;
        }
        for &(limit, values) in self.ceilings {
            let set = |values| shell::set_limit(limit, values);
            // Without the right to raise a limit, the lower one of the rules stays, as in the original.
            if let Err(e) = set(values[0]).or_else(|_| set(values[1])) {
                let (item, why) = (limits::name(limit), bu_diag::file_error(&e));
                complain(self.name, &[b"setrlimit(rlimit_", item.as_bytes(), b"): ", why.as_bytes()]);
            }
        }
        let entered = self.enter_root().and_then(|()| {
            session::take_identity(self.account)?;
            bu_sys::replace_umask(self.umask);
            if self.enter_home {
                let home = self.env.get(OsStr::new("HOME")).filter(|_| self.name == "login");
                let home = home.map_or(OsStr::new(&self.account.home), OsString::as_os_str);
                session::enter_home(self.name, self.account, home)?;
            }
            if let Some(directory) = self.directory {
                std::env::set_current_dir(directory).map_err(|e| {
                    let why = bu_diag::file_error(&e);
                    format!(
                        "unable to change directory to {}: {why}",
                        directory.display()
                    )
                })?;
            }
            if let Some(greet) = self.greet {
                greet();
            }
            Ok(())
        });
        if let Err(why) = entered {
            complain(self.name, &[why.as_bytes()]);
            return 1;
        }
        let words = [&self.arg0].into_iter().chain(&self.args);
        let words: Vec<&OsStr> = words.map(OsString::as_os_str).collect();
        let env = || self.env.clone().into_iter().collect::<Vec<_>>();
        let error = if self.noexec {
            bu_sys::privilege::exec_alone(command, &self.file, &words, &env())
        } else {
            let error = command.exec();
            let nameless = self.open.filter(|_| !Path::new(&self.file).exists());
            if let Some(file) = nameless {
                let why = bu_sys::privilege::exec_descriptor(file.as_fd(), &words, &env());
                // Not every system has that call.
                if why.kind() == io::ErrorKind::Unsupported { error } else { why }
            } else if self.shell_scripts && error.raw_os_error() == Some(bu_sys::errno::ENOEXEC) {
                // The streams and the session are the command's by now.
                let mut shell = Command::new("/bin/sh");
                shell.arg0("sh").arg(&self.file).args(&self.args);
                shell.env_clear().envs(&self.env).exec()
            } else {
                error
            }
        };
        let reason = bu_diag::file_error(&error);
        complain(
            self.name,
            &[
                b"failed to execute ",
                self.file.as_bytes(),
                b": ",
                reason.as_bytes(),
            ],
        );
        if error.kind() == io::ErrorKind::NotFound {
            127
        } else {
            126
        }
    }
    pub fn run(&self, session: Session<'_>) -> u8 {
        let result = match session {
            Session::Same if self.opened.is_none() => return self.replace(self.command()),
            Session::Same => self.supervise(Place::Here),
            Session::Login(give) => self.log_in(give),
            Session::Taped(taps) => {
                // Here a parent stays behind already.
                self.let_in();
                let mut command = self.command();
                if !taps.connect(&mut command) {
                    return 1;
                }
                return self.replace(command);
            }
            Session::New => self.supervise(Place::Apart),
            Session::Pty => self.on_pty(),
            Session::Job(tty, keyboard) => job::run(self, tty, keyboard),
        };
        result.unwrap_or_else(|e| {
            complain(self.name, &[bu_diag::file_error(&e).as_bytes()]);
            1
        })
    }
    /// In a child: have only those signals wait that waited for the caller.
    pub(super) fn let_in(&self) {
        if let Some(opened) = self.opened {
            let _ = opened.mask().restore();
        }
    }
    /// Close the session that modules have opened, if they have.
    pub fn close(&self) {
        if let Some(opened) = self.opened {
            opened.close();
        }
    }
    /// login(1): give the user the terminal, and run the program there.
    fn log_in(&self, give: &dyn Fn() -> Result<(), String>) -> io::Result<u8> {
        let stdin = io::stdin();
        let has_terminal = foreground_group(stdin.as_fd()).is_ok();
        let give = || give().map_err(io::Error::other);
        if self.opened.is_none() {
            // Without the right to a terminal of another session the program has none.
            if has_terminal || take_over_terminal(stdin.as_fd()).is_ok() {
                give()?;
            }
            return Ok(self.replace(self.command()));
        }
        // In a shell of root the session, and its terminal, are those of that shell, which goes on
        // afterwards.
        if has_terminal && !leads_session()? {
            give()?;
            return self.supervise(Place::Here);
        }
        self.supervise(Place::Terminal(&give))
    }
    /// Give up the terminal of the session that this process leads, and say whether it had one.
    /// Every signal waits here.
    fn leave_terminal(&self) -> io::Result<bool> {
        let stdin = io::stdin();
        if foreground_group(stdin.as_fd()).is_err() {
            return Ok(false);
        }
        let hung_up = || launch::wait_signal(signal::sigmask(SIGHUP), Some(Duration::ZERO));
        let before = hung_up()?;
        give_up_terminal(stdin.as_fd())?;
        // This one is of the terminal, and no reason to end the session.
        hung_up()?;
        if before.is_some() {
            signal::kill(std::process::id() as i32, SIGHUP)?;
        }
        Ok(true)
    }
    /// In the child of login: lead a session on the terminal, and then let its user have it. Until
    /// then only root can open it. Where login `had` it, there is no session without it. One of
    /// another session is taken, and without the right to do so, the program has no terminal, and
    /// that one stays as it is.
    fn lead(&self, had: bool, give: Give<'_>) -> io::Result<()> {
        let stdin = io::stdin();
        bu_sys::process::setsid()?;
        match take_over_terminal(stdin.as_fd()) {
            Err(error) if !had && error.kind() == io::ErrorKind::PermissionDenied => return Ok(()),
            taken => taken?,
        }
        // Not every system does it with the request before. SIGTTOU waits here.
        set_foreground_group(stdin.as_fd(), shell::own_group())?;
        give()
    }
    /// su(1) and login(1): stay behind as the parent, pass the program's status on, and end it when
    /// this process itself is told to end.
    fn supervise(&self, place: Place<'_>) -> io::Result<u8> {
        // login has no shell above it that could go on with a stopped job, or that reads a
        // message or a status. Its line can hang up, of which the system tells only the session
        // that has it, and a program there can take no notice.
        let is_login = self.name == "login";
        let ending = match place {
            Place::Apart => &ENDING[..],
            _ if is_login => &[Signal::TERM, Signal::HUP],
            _ => &[Signal::TERM],
        };
        let mut watched = SignalSet::default();
        for &signal in ending {
            watched.insert(signal);
        }
        watched.insert(Signal::CHLD);
        let bits = ending.iter().fold(signal::sigmask(SIGCHLD), |bits, sig| bits | signal::sigmask(sig.number()));
        // An inherited SIG_IGN would reap the child before its status is read, and with the
        // default action FreeBSD discards the signal although it is blocked.
        signal::sigaction(SIGCHLD, Some(&Sigaction::counted()), None)?;
        let saved = watched.block()?;
        let mut command = self.command();
        let mut had = false;
        match place {
            Place::Here => {}
            Place::Apart => launch::new_session(&mut command, false),
            Place::Terminal(_) => had = self.leave_terminal()?,
        }
        let stdin = io::stdin();
        let mut line = None;
        if is_login {
            let mut poller = Poller::new()?;
            poller.add(stdin.as_fd(), 0, Interest::Nothing)?;
            line = Some(poller);
        }
        let child = match shell::fork()? {
            Fork::Child => {
                if let Place::Terminal(give) = place {
                    if let Err(error) = self.lead(had, give) {
                        complain(self.name, &[b"the terminal: ", bu_diag::file_error(&error).as_bytes()]);
                        std::process::exit(1);
                    }
                }
                let _ = saved.restore();
                self.let_in();
                std::process::exit(self.replace(command).into())
            }
            Fork::Parent(pid) => pid,
        };
        if line.is_some() {
            // The wait for the line lets the signals in.
            for signal in ending {
                signal::sigaction(signal.number(), Some(&Sigaction::counted()), None)?;
            }
        }
        let counts = || ending.iter().map(|signal| (signal.number(), caught(signal.number()))).collect::<Vec<_>>();
        let before = counts();
        let tells = self.opened.is_some() && !is_login;
        let mut ended_by = None;
        let mut kill_at: Option<Instant> = None;
        let status = loop {
            if let Some((_, status)) = shell::wait(child, false, tells)? {
                if status.stopped_signal().is_some() {
                    // The caller's shell is to see a stopped job.
                    signal::kill(std::process::id() as i32, SIGSTOP)?;
                    signal::kill(child, SIGCONT)?;
                    continue;
                } else if status.continued() {
                    continue;
                }
                break status;
            }
            let left = kill_at.map(|at| at.saturating_duration_since(Instant::now()));
            if left == Some(Duration::ZERO) {
                signal::kill(child, SIGKILL)?;
                kill_at = None;
                continue;
            }
            let woken = match &mut line {
                None => launch::wait_signal(bits, left),
                Some(poller) => {
                    let mut events = Vec::new();
                    poller.wait(&mut events, left, watched)?;
                    let new = counts().into_iter().zip(&before).find(|(now, before)| now != *before);
                    Ok(new.map(|((signal, _), _)| signal).or((!events.is_empty()).then_some(SIGHUP)))
                }
            };
            match woken {
                Ok(Some(SIGCHLD) | None) => {}
                Ok(Some(sig)) => {
                    // A line that has hung up stays so.
                    line = None;
                    if ended_by.is_none() {
                        if tells {
                            bu_sys::eprint!("\nSession terminated, killing shell...");
                        }
                        ended_by = Some(sig);
                        kill_at = Some(Instant::now() + GRACE);
                        // An interactive shell takes no notice of SIGTERM.
                        signal::kill(child, if is_login { SIGHUP } else { SIGTERM })?;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        };
        if ended_by.is_some() && tells {
            bu_sys::eprintln!(" ...killed.");
        }
        let code = match ended_by {
            _ if is_login => Ok(0),
            Some(sig) => Err(sig),
            None => Ok(code(status)),
        };
        self.close();
        code.or_else(|sig| super::input::die(sig))
    }
    fn on_pty(&self) -> io::Result<u8> {
        let (master, slave) = bu_sys::process::terminal_pair()?;
        let outer = proxy::Outer::open(&master, &slave)?;
        // The account owns its terminal, as after a login.
        session::grant_terminal(std::os::fd::AsFd::as_fd(&slave), self.account)
            .map_err(io::Error::other)?;
        let mut command = self.command();
        command
            .stdin(slave.try_clone()?)
            .stdout(slave.try_clone()?)
            .stderr(slave);
        launch::new_session(&mut command, false);
        launch::controlling_stdout(&mut command);
        let child = match shell::fork()? {
            Fork::Child => {
                drop(master);
                self.let_in();
                std::process::exit(self.replace(command).into())
            }
            Fork::Parent(pid) => pid,
        };
        // An open slave here would hide its hangup.
        drop(command);
        if let Some(opened) = self.opened {
            // Those that end the relay have a handler by now. Without the terminal it ends too.
            let mut waiting = opened.mask();
            waiting.insert(Signal::HUP);
            waiting.restore()?;
        }
        let relayed = outer.relay(master, child);
        if let Some(opened) = self.opened {
            opened.hold();
        }
        let ended = match relayed? {
            proxy::End::Exited(status) => Ok(code(status)),
            proxy::End::Signal(sig) => {
                stop(child)?;
                Err(sig)
            }
            proxy::End::Unread => Err(SIGPIPE),
        };
        self.close();
        ended.or_else(|sig| super::input::die(sig))
    }
}

/// Whether this process leads its session. login(1) in a shell of root does not.
pub fn leads_session() -> io::Result<bool> {
    Ok(shell::session_of(0)? == std::process::id() as i32)
}

type Give<'a> = &'a dyn Fn() -> io::Result<()>;

/// Where the program is of which this process stays the parent.
#[derive(Clone, Copy)]
enum Place<'a> {
    /// In this session, sharing the terminal, whose keys are for the program alone.
    Here,
    /// In a session of its own without a terminal.
    Apart,
    /// In a session of its own that takes over this terminal, as `Session::Login` has it.
    Terminal(Give<'a>),
}

const ENDING: [Signal; 3] = [Signal::INT, Signal::QUIT, Signal::TERM];
const GRACE: Duration = Duration::from_secs(2);

/// SIGTERM, then SIGKILL after the grace period su(1) gives.
fn stop(child: i32) -> io::Result<()> {
    let mut set = SignalSet::default();
    set.insert(Signal::CHLD);
    set.block()?;
    signal::sigaction(SIGCHLD, Some(&Sigaction::counted()), None)?;
    signal::kill(child, SIGTERM)?;
    let end = Instant::now() + GRACE;
    while shell::wait(child, false, false)?.is_none() {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            signal::kill(child, SIGKILL)?;
            shell::wait(child, true, false)?;
            break;
        }
        match launch::wait_signal(signal::sigmask(SIGCHLD), Some(left)) {
            Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// The status of the program for su(1), which says so when a signal ended it.
fn code(status: ExitStatus) -> u8 {
    let Some(signal) = status.signal() else {
        return status.code().unwrap_or(1) as u8;
    };
    let core = if status.core_dumped() { " (core dumped)" } else { "" };
    bu_sys::eprintln!("{}{core}", bu_sys::signal::describe(signal));
    128 + signal as u8
}

/// Look up a group by name in `/etc/group`.
pub fn group(name: &OsStr) -> io::Result<Option<u32>> {
    Ok(std::fs::read(&super::root().join("etc/group"))?
        .split(|&b| b == b'\n')
        .filter_map(accounts::parse::Group::parse)
        .find(|group| group.fields[0] == name.as_bytes())
        .map(|group| group.gid))
}
