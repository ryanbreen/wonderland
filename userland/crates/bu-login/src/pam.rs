//! Sessions that the rules of pam.d(5) govern: how su, sudo, and login talk with their
//! user for a module, and the session that the modules open, which is closed whatever
//! ends the program in it. A system without such rules has none of this.
use super::{
    input::{self, Stop},
    launch::{self, Env, Limits},
    root,
};
use bu_accounts::Account;
use bu_pam::{Code, Ended, Flags, Handle, Secret, Talk};
use bu_sys::{shell, SignalSet};
use std::{
    cell::{Cell, RefCell},
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::OsStringExt,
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
        let mut open = || {
            for &(limit, values) in limits.iter() {
                shell::set_limit(limit, values).map_err(broken)?;
            }
            bu_sys::process::setgroups(&account.groups).map_err(broken)?;
            bu_sys::replace_umask(*umask);
            let give = |pam: &mut Handle, talk: &mut Speaker<'a>| match pam.credentials(talk, true, flags) {
                Code::Success => Ok(()),
                code => Err(Refused::Credentials(code)),
            };
            if credentials {
                give(&mut pam, &mut talk)?;
            }
            if !session {
                return Ok(());
            }
            // Only login shows what the modules tell of a session.
            talk.quiet = way == Way::Su;
            let code = pam.open(&mut talk, flags);
            if !code.is_success() {
                pam.credentials(&mut talk, false, Flags { silent: true, ..flags });
                return Err(Refused::Session(code));
            }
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
        let opened = Self { parts: RefCell::new((pam, talk)), way, mask, owner };
        // Without them the session is closed again.
        account.groups = bu_sys::privilege::groups().map_err(broken)?;
        Ok(opened)
    }
    /// Add the variables that the modules set for the session. `wanted` says of each whether the
    /// session takes it, and the second argument is whether it has one of that name.
    pub fn add_variables(&self, env: &mut Env, wanted: impl Fn(&OsStr, bool) -> bool) {
        for (name, value) in self.parts.borrow().0.variables() {
            let (name, value) = (OsString::from_vec(name.clone()), OsString::from_vec(value.clone()));
            if wanted(&name, env.contains_key(&name)) {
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
        let (credentials, session, is_silent) = self.way.wants();
        if session {
            pam.close(talk, Flags { silent: is_silent, ..silent });
        }
        if credentials {
            pam.credentials(talk, false, silent);
        }
    }
}
impl Drop for Opened<'_> {
    fn drop(&mut self) {
        self.close();
    }
}
