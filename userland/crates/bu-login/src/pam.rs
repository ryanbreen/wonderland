//! Sessions that the rules of pam.d(5) govern: how su, sudo, and login talk with their
//! user for a module, and the session that the modules open, which is closed whatever
//! ends the program in it. A system without such rules has none of this.
use super::{
    input::{self, Input, Stop},
    launch::{self, Env, Limits},
    root,
    runtime::Runtime,
    session,
    su::MAX_ANSWER,
};
use bu_accounts::Account;
use bu_pam::{Code, Ended, Flags, Handle, Item, Secret, Talk};
use bu_shadow::Question;
use bu_sys::{
    shell::{self, Fork},
    signal::{self, Sigaction},
    SignalSet,
};
use std::{
    cell::{Cell, RefCell},
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::{fd::AsFd, unix::ffi::OsStringExt},
    process::ExitStatus,
    time::Duration,
};

/// Whether rules say who gets in here. FreeBSD and macOS have files of the same name that
/// belong to their own library and its modules.
pub fn governs() -> bool {
    cfg!(any(target_os = "linux", target_os = "breenix")) && bu_pam::governs(root())
}

/// Shows a prompt and reads the answer, which the first argument says to hide.
type Ask<'a> = dyn FnMut(bool, &[u8]) -> Result<Secret, Stop> + 'a;

/// How a program talks for the modules. From an answer on every signal waits, so that nobody
/// can end the program and hide a wrong password from the records.
pub struct Speaker<'a> {
    ask: Box<Ask<'a>>,
    /// Why the last question has no answer.
    stop: Option<Stop>,
    /// The signals that wait otherwise, while all of them do.
    mask: Option<SignalSet>,
    /// How long a refusal has to wait yet.
    owed: Duration,
    /// Whether only errors are shown, and whether nothing is.
    quiet: bool,
    mute: bool,
}
impl<'a> Speaker<'a> {
    pub fn new(ask: impl FnMut(bool, &[u8]) -> Result<Secret, Stop> + 'a) -> Self {
        Self { ask: Box::new(ask), stop: None, mask: None, owed: Duration::ZERO, quiet: false, mute: false }
    }
    /// Let the signals in again.
    pub fn release(&mut self) {
        if let Some(mask) = self.mask.take() {
            let _ = mask.restore();
        }
    }
    /// Why a question was not answered, if one was not.
    pub fn stopped(&mut self) -> Option<Stop> {
        self.stop.take()
    }
    /// The wait of a refusal, once it is in the records. It can be ended.
    pub fn wait_out(&mut self) {
        self.release();
        let owed = std::mem::take(&mut self.owed);
        if !matches!(self.stop, Some(Stop::Signal(_))) {
            std::thread::sleep(owed);
        }
    }
}
impl Talk for Speaker<'_> {
    fn ask(&mut self, hidden: bool, prompt: &[u8]) -> Result<Secret, Ended> {
        // Who wants to leave is not asked by the next module.
        if matches!(self.stop, Some(Stop::Signal(_) | Stop::Timeout)) {
            return Err(Ended);
        }
        self.release();
        let answer = (self.ask)(hidden, prompt);
        self.mask = input::all_signals().block().ok();
        answer.map_err(|stop| {
            self.stop = Some(stop);
            Ended
        })
    }
    fn tell(&mut self, is_error: bool, text: &[u8]) {
        if self.mute {
            return;
        }
        let line = [text, b"\n"].concat();
        // Nobody has to read it.
        if is_error {
            let _ = io::stderr().lock().write_all(&line);
        } else if !self.quiet {
            let mut out = io::stdout().lock();
            let _ = out.write_all(&line).and_then(|()| out.flush());
        }
    }
    fn wait(&mut self, time: Duration) {
        self.owed = time;
    }
}

/// What ends a program that waits for an answer.
const ENDING: [i32; 4] = [signal::SIGHUP, signal::SIGINT, signal::SIGQUIT, signal::SIGTERM];

/// What the rules say to passwd(1), chsh(1), and chfn(1): nothing on a system without them.
pub fn answer(question: Question) -> Option<Result<(), String>> {
    if !governs() {
        return None;
    }
    let (stdin, stderr) = (io::stdin(), io::stderr());
    let input = Input::with_output(stdin.as_fd(), stderr.as_fd(), None, &ENDING);
    let _ending = match input.catch() {
        Ok(ending) => ending,
        Err(error) => return Some(Err(bu_diag::file_error(&error))),
    };
    // The one line of passwd -s answers every question, and none is shown.
    let mut line = matches!(question, Question::NewPassword { from_stdin: true, .. }).then(|| input.secret_line());
    let ask = |hidden: bool, prompt: &[u8]| match &mut line {
        Some(Ok(line)) => Ok(Secret(line.0.clone())),
        Some(Err(Stop::Signal(signal))) => Err(Stop::Signal(*signal)),
        Some(Err(_)) => Ok(Secret(Vec::new())),
        None => typed(&input, hidden, prompt),
    };
    let mut talk = Speaker::new(ask);
    let said = match question {
        Question::MayUse { caller: None, .. } => return Some(Err("no account for caller".into())),
        Question::MayUse { tool, caller: Some(caller) } => may_use(tool, caller, &mut talk),
        Question::NewPassword { user, expired_only, silent, .. } => {
            let flags = Flags { expired_only, silent, ..Flags::default() };
            new_password(user, session::caller_uid(), flags, &mut talk)
        }
    };
    let code = match said {
        Code::Success => return Some(Ok(())),
        code => code,
    };
    // What ends the program does so now, whatever it was asked.
    if let Some(Stop::Signal(signal)) = talk.stopped() {
        input::die(signal);
    }
    talk.wait_out();
    Some(Err(code.text().into()))
}
/// Show a prompt, and read what is typed.
pub fn typed(input: &Input, hidden: bool, prompt: &[u8]) -> Result<Secret, Stop> {
    if hidden {
        return input.secret(prompt);
    }
    input.print(prompt);
    input.line(MAX_ANSWER).map(Secret)
}
fn may_use(tool: &str, caller: &[u8], talk: &mut Speaker) -> Code {
    let mut handle = match Handle::start(tool, tool, Some(caller)) {
        Ok(handle) => handle,
        Err(code) => return code,
    };
    match handle.authenticate(talk, Flags::default()) {
        Code::Success => handle.account(talk, Flags::default()),
        code => code,
    }
}
/// Have a user choose a new password by the rules of passwd(1). `caller` is the real user ID of
/// whoever asks for it: only root needs no old one.
pub fn new_password(user: &[u8], caller: u32, flags: Flags, talk: &mut Speaker) -> Code {
    let mut handle = match Handle::start("passwd", "passwd", Some(user)) {
        Ok(handle) => handle,
        Err(code) => return code,
    };
    handle.called_by(caller);
    handle.password(talk, flags)
}

/// The session of a job that a daemon starts for somebody. Nobody is there to answer a module or to
/// read what it tells.
pub struct Unattended {
    pam: Handle,
    /// The signals that waited before. All of them do until the session is closed.
    mask: SignalSet,
}
struct Nobody;
impl Talk for Nobody {
    fn ask(&mut self, _: bool, _: &[u8]) -> Result<Secret, Ended> {
        Err(Ended)
    }
    fn tell(&mut self, _: bool, _: &[u8]) {}
}
const SILENT: Flags = Flags { silent: true, no_empty: false, expired_only: false };
impl Unattended {
    /// Ask whether the account may run something now, for which it needs no password, and open the
    /// session. The caller is root and has one thread. It gets the groups of the account, and the
    /// groups, the mask, and the limits that the modules set, all of which are for the job.
    pub fn open(program: &str, service: &str, terminal: Option<&str>, user: &[u8], groups: &[u32]) -> Result<Self, String> {
        let mask = input::all_signals().block().map_err(|error| bu_diag::file_error(&error))?;
        let done = Self::begin(program, service, terminal, user, groups);
        if done.is_err() {
            let _ = mask.restore();
        }
        done.map(|pam| Self { pam, mask })
    }
    fn begin(program: &str, service: &str, terminal: Option<&str>, user: &[u8], groups: &[u32]) -> Result<Handle, String> {
        let good = |code: Code| match code {
            Code::Success => Ok(()),
            code => Err(String::from(code.text())),
        };
        let mut pam = Handle::start(program, service, Some(user)).map_err(|code| code.text())?;
        pam.set(Item::Terminal, terminal.map(str::as_bytes));
        good(pam.account(&mut Nobody, SILENT))?;
        bu_sys::process::setgroups(groups).map_err(|error| bu_diag::file_error(&error))?;
        good(pam.credentials(&mut Nobody, true, SILENT))?;
        good(pam.open(&mut Nobody, SILENT)).inspect_err(|_| {
            pam.credentials(&mut Nobody, false, SILENT);
        })?;
        Ok(pam)
    }
    /// The variables that the modules set for a job with this user ID.
    pub fn variables(&self, user: u32) -> &[(Vec<u8>, Vec<u8>)] {
        self.pam.variables(Some(user))
    }
    /// Run the job in a child, and close the session once that has ended.
    pub fn run(mut self, job: impl FnOnce() -> u8) -> io::Result<ExitStatus> {
        let status = apart(self.mask, job);
        self.pam.close(&mut Nobody, SILENT);
        self.pam.credentials(&mut Nobody, false, SILENT);
        status
    }
}
/// Do something in a child, in which only the signals of `mask` wait, and wait for its end. The
/// caller has one thread.
pub fn apart(mask: SignalSet, work: impl FnOnce() -> u8) -> io::Result<ExitStatus> {
    // Whoever ignores it would get no status.
    signal::sigaction(signal::SIGCHLD, Some(&Sigaction::default_action()), None)?;
    let child = match shell::fork()? {
        Fork::Child => {
            let _ = mask.restore();
            std::process::exit(work().into())
        }
        Fork::Parent(child) => child,
    };
    loop {
        match shell::wait(child, true, false) {
            Ok(Some((_, status))) => return Ok(status),
            Err(error) if error.kind() != io::ErrorKind::Interrupted => return Err(error),
            _ => {}
        }
    }
}

/// Which of the programs it is, for the ways in which their originals differ.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Su,
    /// What its settings leave out of it.
    Sudo { credentials: bool, session: bool, silent: bool },
    Login,
}
impl Way {
    /// Whether it wants credentials and a session, and with few words.
    fn wants(self) -> (bool, bool, bool) {
        match self {
            Way::Sudo { credentials, session, silent } => (credentials, session, silent),
            _ => (true, true, false),
        }
    }
}
/// What the modules refused.
pub enum Refused {
    Credentials(Code),
    Session(Code),
}

/// An open session. It is closed with `close`, and at the latest when this is dropped.
pub struct Opened<'a> {
    parts: RefCell<(Handle, Speaker<'a>)>,
    way: Way,
    /// Whether there are credentials to take away, and a session to close.
    has: (bool, bool),
    /// The signals that wait, for the program in the session.
    mask: SignalSet,
    /// The process that opened it, and nothing in a child, closes it.
    owner: Cell<Option<u32>>,
}
impl<'a> Opened<'a> {
    /// Give the user the credentials and open the session. The modules add to the groups of
    /// the account, and change the umask and the limits of this process, so it takes those of
    /// the session first. What they made of the three is for the program in the session.
    /// Every signal waits from here on, so that none ends this process between.
    pub fn begin(
        mut pam: Handle,
        mut talk: Speaker<'a>,
        way: Way,
        account: &mut Account,
        umask: &mut u32,
        limits: &mut Limits,
    ) -> Result<Self, Refused> {
        let broken = |error: io::Error| {
            bu_sys::eprintln!("{}", bu_diag::file_error(&error));
            Refused::Session(Code::SystemErr)
        };
        let mask = match talk.mask.take() {
            Some(mask) => mask,
            None => input::all_signals().block().map_err(broken)?,
        };
        let (credentials, session, silent) = way.wants();
        let flags = Flags { silent, ..Flags::default() };
        let mut has = (false, false);
        let mut open = || {
            for &(limit, values) in limits.iter() {
                shell::set_limit(limit, values).map_err(broken)?;
            }
            bu_sys::process::setgroups(&account.groups).map_err(broken)?;
            bu_sys::replace_umask(*umask);
            let is_sudo = matches!(way, Way::Sudo { .. });
            if credentials {
                match pam.credentials(&mut talk, true, flags) {
                    Code::Success => has.0 = true,
                    // The rules let the user in already, and sudo goes on without credentials.
                    code if is_sudo && code != Code::Incomplete => {}
                    code => return Err(Refused::Credentials(code)),
                }
            }
            if !session {
                return Ok(());
            }
            // Only login shows what the modules tell of a session.
            talk.quiet = way == Way::Su;
            let silent = Flags { silent: true, ..flags };
            let refused = match pam.open(&mut talk, flags) {
                // A module can have them only once there is a session.
                code if code.is_success() && way == Way::Login => match pam.credentials(&mut talk, true, flags) {
                    Code::Success => None,
                    code => {
                        pam.close(&mut talk, silent);
                        Some(Refused::Credentials(code))
                    }
                },
                code if code.is_success() => None,
                // sudo goes on without a session, but only after this.
                Code::SessionErr if is_sudo => return Ok(()),
                code => Some(Refused::Session(code)),
            };
            if let Some(refused) = refused {
                if has.0 {
                    pam.credentials(&mut talk, false, silent);
                }
                return Err(refused);
            }
            has.1 = true;
            Ok(())
        };
        let done = open();
        *umask = bu_sys::replace_umask(0o077);
        *limits = launch::raise_limits();
        if let Err(refused) = done {
            let _ = mask.restore();
            return Err(refused);
        }
        let owner = Cell::new(Some(std::process::id()));
        let opened = Self { parts: RefCell::new((pam, talk)), way, has, mask, owner };
        // Without them the session is closed again.
        account.groups = bu_sys::privilege::groups().map_err(broken)?;
        Ok(opened)
    }
    /// Add the variables that the modules set for the session. What a user wrote is among them only
    /// for the user with this ID, if the program gets the rights of that user and no more. `wanted`
    /// says of each name and value whether the session takes it, and the last argument is whether
    /// it has one of that name.
    pub fn add_variables(&self, env: &mut Env, user: Option<u32>, wanted: impl Fn(&OsStr, &OsStr, bool) -> bool) {
        for (name, value) in self.parts.borrow().0.variables(user) {
            let (name, value) = (OsString::from_vec(name.clone()), OsString::from_vec(value.clone()));
            if wanted(&name, &value, env.contains_key(&name)) {
                env.insert(name, value);
            }
        }
    }
}
/// What the parent of the program in a session needs of it.
pub trait Behind {
    /// The signals that wait for the program in the session.
    fn mask(&self) -> SignalSet;
    /// Close the session, once, and take the credentials away.
    fn close(&self);
    /// Have every signal wait again.
    fn hold(&self) {
        let _ = input::all_signals().block();
    }
}
impl Behind for Opened<'_> {
    fn mask(&self) -> SignalSet {
        self.mask
    }
    fn close(&self) {
        if self.owner.get() != Some(std::process::id()) {
            return;
        }
        self.owner.set(None);
        self.hold();
        let (pam, talk) = &mut *self.parts.borrow_mut();
        // The next user of the terminal has nothing to do with this one.
        talk.mute = self.way == Way::Login;
        let silent = Flags { silent: true, ..Flags::default() };
        let (credentials, session) = self.has;
        let (_, _, is_silent) = self.way.wants();
        if session {
            pam.close(talk, Flags { silent: is_silent, ..silent });
        }
        if credentials {
            pam.credentials(talk, false, silent);
        }
    }
}
/// A session of login: what the modules opened, if they did, and the folder that goes with its
/// user, if login makes it.
pub struct Kept<'a> {
    opened: Option<&'a dyn Behind>,
    folder: Option<Runtime>,
    mask: SignalSet,
}
impl<'a> Kept<'a> {
    /// Without modules the signals wait from here on. `stays` is whether login has something else to
    /// do after the session.
    pub fn new(opened: Option<&'a dyn Behind>, folder: Option<Runtime>, stays: bool) -> io::Result<Option<Self>> {
        let mask = match (opened, &folder) {
            (Some(opened), _) => opened.mask(),
            (None, None) if !stays => return Ok(None),
            (None, _) => input::all_signals().block()?,
        };
        Ok(Some(Self { opened, folder, mask }))
    }
}
impl Behind for Kept<'_> {
    fn mask(&self) -> SignalSet {
        self.mask
    }
    fn close(&self) {
        self.hold();
        if let Some(opened) = self.opened {
            opened.close();
        }
        if let Some(folder) = &self.folder {
            let _ = folder.end();
        }
    }
}
impl Drop for Opened<'_> {
    fn drop(&mut self) {
        self.close();
    }
}
