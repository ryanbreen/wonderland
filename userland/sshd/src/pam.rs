//! Logins under the rules of pam.d(5), with `UsePAM yes`. The modules check passwords and ask
//! their questions, they say whether an account may be used, also when a key logged in, and they
//! open a session before anything runs for the user, which is closed after all of it.
//!
//! What sshd itself has against a user counts as before: the modules are asked all the same, so
//! that nobody can tell from outside, but with a password that is nobody's. Without `UsePAM yes`,
//! and on a system without rules, nothing here is used.
use crate::{
    file::{address, Config},
    journal::{fault, note},
    login::{leave, message, Answer, Asker, Failed, Gate, BANNER},
    password::{ask, Gone, NOBODYS},
    steps::Method,
};
use bu_accounts::{parse::PasswordAge, Account};
use bu_login::session::Status;
use bu_pam::{Code, Ended, Flags, Handle, Item, Secret, Talk};
use bu_ssh::{serve::Server, Error, Line};
use bu_sys::{
    handlers::caught,
    shell::{self, Limit},
    signal::{self, Itimerval, Sigaction, Timeval},
};
use std::{
    path::Path,
    time::{Duration, Instant},
};

/// The variables that tell modules of the connection, and of the steps that are done.
const CONNECTION: &[u8] = b"SSH_CONNECTION";
const STEPS: &[u8] = b"SSH_AUTH_INFO_0";

/// Whether the login class of a user, and no module, gives a session its limits, its mask, and its
/// variables. The modules of FreeBSD only say who gets in.
pub const CLASSES: bool = cfg!(target_os = "freebsd");

/// The signals that end a connection.
const ENDS: [i32; 4] = [
    signal::SIGTERM,
    signal::SIGHUP,
    signal::SIGINT,
    signal::SIGQUIT,
];

/// The modules of one connection.
pub struct Pam {
    handle: Handle,
    /// What they said of the account, once they were asked.
    account: Option<Code>,
    /// Whether questions let the user in.
    asked: bool,
    /// Whether they want no more passwords from this client.
    pub spent: bool,
    /// The texts that the client has yet to see.
    texts: Vec<u8>,
    /// How long they want the last refusal to take.
    pub owed: Duration,
}

/// The user, as the modules see them.
struct User<'a> {
    /// The connection, if questions can go over it.
    line: Option<&'a mut Server<Line>>,
    /// The password that came without a question.
    typed: Option<&'a Secret>,
    /// Whether the user cannot log in, whatever the modules say.
    barred: bool,
    texts: Vec<u8>,
    gone: Option<Gone>,
    owed: Duration,
    /// When the last answer came.
    answered: Instant,
}
impl<'a> User<'a> {
    fn silent() -> Self {
        Self {
            line: None,
            typed: None,
            barred: false,
            texts: Vec::new(),
            gone: None,
            owed: Duration::ZERO,
            answered: Instant::now(),
        }
    }
}
impl Talk for User<'_> {
    fn ask(&mut self, hidden: bool, prompt: &[u8]) -> Result<Secret, Ended> {
        if self.gone.is_some() {
            return Err(Ended);
        }
        let answer = match (&mut self.line, self.typed) {
            (Some(line), _) => {
                // What was said before the question stands above it.
                self.texts.extend(prompt);
                let text = std::mem::take(&mut self.texts);
                let answer = ask(line, hidden, &String::from_utf8_lossy(&text));
                self.answered = Instant::now();
                answer.map_err(|gone| {
                    self.gone = Some(gone);
                    Ended
                })?
            }
            // A password is the answer to no other question.
            (None, Some(typed)) if hidden => Secret(typed.0.clone()),
            _ => return Err(Ended),
        };
        Ok(if self.barred {
            Secret(NOBODYS.to_vec())
        } else {
            answer
        })
    }
    fn tell(&mut self, _: bool, text: &[u8]) {
        self.texts.extend(text);
        self.texts.push(b'\n');
    }
    fn wait(&mut self, time: Duration) {
        self.owed = time;
    }
}

/// The line sees to the time for a login, but not while a module waits for something else. So this
/// process ends a second later at the latest.
pub fn watch(end: Option<Instant>) {
    let left = end.map_or(Duration::ZERO, |end| {
        end.saturating_duration_since(Instant::now()) + Duration::from_secs(1)
    });
    let value = Timeval {
        tv_sec: left.as_secs() as i64,
        tv_usec: left.subsec_micros().into(),
    };
    let _ = signal::sigaction(signal::SIGALRM, Some(&Sigaction::default_action()), None);
    let _ = signal::setitimer(
        signal::ITIMER_REAL,
        &Itimerval {
            it_value: value,
            ..Itimerval::default()
        },
        None,
    );
}

impl Pam {
    /// Read the rules for a user. Without rules that can be read nobody gets in.
    pub fn start(config: &Config, asker: &Asker, gate: &Gate) -> Result<Self, Code> {
        let service = config.word("pamservicename", Some(&asker.to));
        let service = String::from_utf8_lossy(service);
        let user = Some(asker.user.as_bytes());
        let mut handle = match CLASSES {
            true => Handle::start_on_freebsd(Path::new("/"), "sshd", &service, user)?,
            false => Handle::start("sshd", &service, user)?,
        };
        let peer = address(gate.ends.peer.ip());
        handle.set(
            Item::RemoteHost,
            Some(asker.to.host().unwrap_or(peer.as_bytes())),
        );
        // There is no terminal yet, and may never be one.
        handle.set(Item::Terminal, Some(b"ssh"));
        let [from, to] = [gate.ends.peer, gate.ends.local]
            .map(|end| format!("{} {}", address(end.ip()), end.port()));
        handle.set_variable(CONNECTION, Some(format!("{from} {to}").as_bytes()));
        handle.set_variable(STEPS, Some(b""));
        Ok(Self {
            handle,
            account: None,
            asked: false,
            spent: false,
            texts: Vec::new(),
            owed: Duration::ZERO,
        })
    }

    /// Tell the modules where the tickets of the user are.
    pub fn name_cache(&mut self, name: &str) {
        self.handle
            .set_variable(b"KRB5CCNAME", Some(name.as_bytes()));
    }

    /// Tell the modules what the client has shown, a line for each step.
    pub fn learn(&mut self, steps: &[u8]) {
        self.handle.set_variable(STEPS, Some(steps));
    }

    /// Have the modules say who it is, and for questions also whether the account may be used.
    fn check(&mut self, user: &mut User, no_empty: bool) -> Code {
        let flags = Flags {
            no_empty,
            ..Flags::default()
        };
        let mut code = self.handle.authenticate(user, flags);
        if user.line.is_some() && code.is_success() && !user.barred {
            code = self.handle.account(user, Flags::default());
            if code == Code::NewAuthtokReqd {
                let expired_only = Flags {
                    expired_only: true,
                    ..Flags::default()
                };
                code = self.handle.password(user, expired_only);
                if code.is_success() {
                    note!("sshd: password changed");
                }
            }
            // Another step after this one asks again.
            self.account = Some(code).filter(|code| code.is_success());
            self.asked = code.is_success();
        }
        self.owed = user.owed;
        self.spent |= code == Code::MaxTries;
        code
    }

    /// Open the session, as root and for all that the connection does. The account gets the groups
    /// that the modules add. This process keeps the limits that they set, but the mask and the
    /// largest file are for what the user runs. From here on a signal that ends this process waits
    /// until the session is closed.
    pub fn open(mut self, account: &mut Account) -> (Option<Session>, Opened) {
        let ends = ENDS.map(|end| {
            let _ = signal::sigaction(end, Some(&Sigaction::counted()), None);
            caught(end)
        });
        let before = (bu_sys::replace_umask(0o077), shell::limit(Limit::FileSize));
        bu_sys::replace_umask(before.0);
        let mut user = User::silent();
        let refused = self.begin(&mut user, account).err();
        let mask = bu_sys::replace_umask(before.0);
        let largest = shell::limit(Limit::FileSize).ok();
        if let Ok(own) = before.1 {
            let _ = shell::set_limit(Limit::FileSize, own);
        }
        let own = |(name, _): &&(Vec<u8>, Vec<u8>)| ![CONNECTION, STEPS].contains(&&name[..]);
        let variables = self.handle.variables(Some(account.uid)).iter().filter(own);
        let opened = Opened {
            mask,
            largest,
            variables: variables
                .map(|(name, value)| [&name[..], b"=", value].concat())
                .collect(),
            texts: user.texts,
            ends,
        };
        match refused {
            Some(why) => {
                fault!(
                    "sshd: no session and no forwarding for '{}': {why}",
                    account.name
                );
                (None, opened)
            }
            None => (Some(Session(self.handle)), opened),
        }
    }
    fn begin(&mut self, user: &mut User, account: &mut Account) -> Result<(), String> {
        let failed =
            |what: &str, error: std::io::Error| format!("{what}: {}", bu_diag::file_error(&error));
        bu_sys::process::setgroups(&account.groups).map_err(|error| failed("setgroups", error))?;
        let code = self.handle.credentials(user, true, Flags::default());
        if !code.is_success() {
            // A module that knows of no password, because a key logged in, may have none to give.
            // Whoever answered questions gets all of it or nothing, as in the original.
            let why = format!("no credentials: {}", code.text());
            if self.asked {
                return Err(why);
            }
            note!("sshd: '{}' has {why}", account.name);
        }
        let code = self.handle.open(user, Flags::default());
        if !code.is_success() {
            self.handle
                .credentials(&mut User::silent(), false, Flags::default());
            return Err(code.text().into());
        }
        // Without them the session is closed again.
        match bu_sys::privilege::groups() {
            Ok(groups) => account.groups = groups,
            Err(error) => {
                close(&mut self.handle);
                return Err(failed("getgroups", error));
            }
        }
        Ok(())
    }
}
const SILENT: Flags = Flags {
    silent: true,
    no_empty: false,
    expired_only: false,
};
fn close(handle: &mut Handle) {
    let mut nobody = User::silent();
    handle.close(&mut nobody, SILENT);
    handle.credentials(&mut nobody, false, Flags::default());
}

/// An open session, which is closed when this is dropped. That is at the end of the connection,
/// in the process that opened it: what the others are ends without a drop.
pub struct Session(Handle);
impl Drop for Session {
    fn drop(&mut self) {
        close(&mut self.0);
    }
}
/// What the modules left for the programs of the session.
pub struct Opened {
    pub mask: u32,
    largest: Option<[Option<u64>; 2]>,
    pub variables: Vec<Vec<u8>>,
    /// What a login shell shows first, or a session that does not begin.
    pub texts: Vec<u8>,
    /// How often each of `ENDS` had come before.
    ends: [u32; ENDS.len()],
}
impl Opened {
    /// What this process has already.
    pub fn as_is() -> Self {
        let mask = bu_sys::replace_umask(0o077);
        Self {
            mask,
            largest: None,
            variables: Vec::new(),
            texts: Vec::new(),
            ends: ENDS.map(caught),
        }
    }
    /// Whether a signal wants this process to end.
    pub fn is_over(&self) -> bool {
        ENDS.map(caught) != self.ends
    }
    /// Give this process what a program of the user gets.
    pub fn prepare(&self) {
        bu_sys::replace_umask(self.mask);
        if let Some(largest) = self.largest {
            let _ = shell::set_limit(Limit::FileSize, largest);
        }
    }
}

impl Gate<'_> {
    /// Check a password that came without a question.
    pub(crate) fn ask_modules(
        &mut self,
        asker: &Asker,
        found: Result<Status, String>,
        secret: &Secret,
    ) -> Answer {
        let may_be_empty = self
            .config
            .says_yes("permitemptypasswords", Some(&asker.to));
        let Some(pam) = self
            .pam
            .as_mut()
            .filter(|_| may_be_empty || !secret.0.is_empty())
        else {
            return Answer::Bad("password".into());
        };
        let mut user = User {
            typed: Some(secret),
            barred: found.is_err(),
            ..User::silent()
        };
        let code = pam.check(&mut user, !may_be_empty);
        self.judge(found, code, user.texts)
    }

    /// Let the modules ask their questions.
    pub(crate) fn ask_with_modules(
        &mut self,
        line: &mut Server<Line>,
        asker: &Asker,
        found: Result<Status, String>,
    ) -> Result<Answer, Error> {
        let may_be_empty = self
            .config
            .says_yes("permitemptypasswords", Some(&asker.to));
        let Some(pam) = &mut self.pam else {
            return Ok(Answer::Bad(String::new()));
        };
        let mut user = User {
            line: Some(line),
            barred: found.is_err(),
            ..User::silent()
        };
        let code = pam.check(&mut user, !may_be_empty);
        // The clock of this try begins with the last answer. How long the user typed says nothing.
        self.began = Some(user.answered);
        let (gone, texts) = (user.gone, user.texts);
        match gone {
            Some(Gone::Asks(request)) => return Ok(Answer::Left(request)),
            Some(Gone::Lost(error)) => return Err(error),
            None => {}
        }
        // A refusal here is no end, so its reason cannot wait for one.
        if !code.is_success() && !texts.is_empty() {
            show(line, &texts)?;
        }
        Ok(self.judge(found, code, texts))
    }

    /// The answer of both sides, of which either can refuse.
    fn judge(&mut self, found: Result<Status, String>, code: Code, texts: Vec<u8>) -> Answer {
        let good = code.is_success() && found.is_ok();
        if let Some(pam) = self.pam.as_mut().filter(|_| good) {
            pam.texts.extend(texts);
        }
        match found {
            Ok(status) if good => Self::good(status),
            Ok(_) if code == Code::AuthErr => Answer::Bad("password".into()),
            Ok(_) => Answer::Bad(code.text().into()),
            Err(why) => Answer::Bad(why),
        }
    }

    /// The last step is done: ask whether the account may be used, unless that step was one of
    /// questions, which asks it too, and show what the modules had to say. The status says whether the
    /// password has to be changed first.
    pub(crate) fn admit(
        &mut self,
        line: &mut Server<Line>,
        asker: &Asker,
        status: &mut Status,
        last: Method,
    ) -> Result<(), Failed> {
        let Some(pam) = &mut self.pam else {
            return Ok(());
        };
        let mut user = User::silent();
        let code = match pam.account {
            Some(code) if last == Method::Interactive => code,
            _ => pam.handle.account(&mut user, Flags::default()),
        };
        let mut texts = std::mem::take(&mut pam.texts);
        // What the account step said before, the client gets once.
        let mut lines: Vec<_> = user.texts.split_inclusive(|&b| b == b'\n').collect();
        lines.retain(|line| {
            pam.account.is_none()
                || !texts
                    .split_inclusive(|&b| b == b'\n')
                    .any(|old| old == *line)
        });
        texts.extend(lines.concat());
        if !texts.is_empty() {
            show(line, &texts)?;
        }
        if code == Code::NewAuthtokReqd {
            status.age = PasswordAge::ChangeRequired;
        } else if !code.is_success() {
            note!(
                "sshd: login of {:?} from {} refused: {}",
                asker.user,
                self.ends.peer,
                code.text()
            );
            leave(line, 14, "No login to this account now");
            self.user = Some(asker.user.clone());
            return Err(Failed::Closed);
        }
        Ok(())
    }
}
/// Show a text of the modules, which a client does not have to answer.
fn show(line: &mut Server<Line>, text: &[u8]) -> Result<(), Error> {
    let text = String::from_utf8_lossy(text);
    line.say(&message(BANNER, &[text.as_bytes(), b""]))
}
