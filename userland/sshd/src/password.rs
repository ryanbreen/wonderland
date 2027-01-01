//! Logins with a password (RFC 4252 section 8), with questions and answers (RFC 4256), which are
//! about the password too, and of accounts without one. login(1) and su(1) check passwords by the
//! same functions.
use crate::{
    journal::note,
    login::{self, message, Answer, Asker, Gate},
    steps::Method,
};
use bu_accounts::parse::PasswordAge;
use bu_login::{
    session::{Secret, Status, NOLOGIN},
    su,
};
use bu_ssh::{
    serve::Server,
    wire::{Fields, Put},
    Error, Line,
};
use std::time::Instant;

const QUESTION: u8 = 60;
const ANSWER: u8 = 61;

/// What is checked in the place of a password that cannot let the user in, so that this takes as long
/// as any other. Nobody can type it.
pub(crate) const NOBODYS: &[u8] = b"\n\r\x7f nobody's password \n";

/// What the client did instead of an answer.
pub(crate) enum Gone {
    /// It asks for something else.
    Asks(Vec<u8>),
    Lost(Error),
}

/// Ask for one answer, which does not show while it is typed if it is hidden.
pub(crate) fn ask(line: &mut Server<Line>, hidden: bool, prompt: &str) -> Result<Secret, Gone> {
    // No name, no instruction, and no language.
    let mut question = message(QUESTION, &[b"", b"", b""]);
    question.number(1);
    question.string(prompt.as_bytes());
    question.push((!hidden).into());
    let read = |line: &mut Server<Line>| {
        line.say(&question)?;
        line.recv()
    };
    let mut reply = read(line).map_err(Gone::Lost)?;
    if reply[0] != ANSWER {
        return Err(Gone::Asks(reply));
    }
    let secret = |mut fields: Fields| {
        let count = fields.number()?;
        let secret = Secret(fields.string()?.to_vec());
        match count {
            1 => Ok(secret),
            _ => Err(Error::Wrong("another number of answers than questions")),
        }
    };
    let secret = secret(Fields(&reply[1..]));
    bu_sys::wipe(&mut reply);
    secret.map_err(Gone::Lost)
}

impl Gate<'_> {
    /// The account, if this user can log in by this method. While nologin(5) keeps the user out, nobody's
    /// password is asked about, here, in the realm, and by the modules, so that the answer to a right
    /// one is that to any other, and takes as long.
    fn may(&self, asker: &Asker, method: Method) -> Result<Status, String> {
        if login::closed(&asker.user) {
            return Err(format!("{NOLOGIN} exists"));
        }
        let status = self.candidate(asker)?;
        self.root(asker, &status.entry.account, method, false)?;
        Ok(status)
    }
    /// Whether an account is open to everyone.
    fn open(&self, asker: &Asker, status: &Status) -> bool {
        status.entry.empty()
            && self
                .config
                .says_yes("permitemptypasswords", Some(&asker.to))
    }
    pub(crate) fn good(status: Status) -> Answer {
        Answer::Good {
            status,
            grant: None,
            how: String::new(),
        }
    }

    /// The method `none`, which lets a client into an account without a password.
    pub fn nothing(&mut self, asker: &Asker) -> Answer {
        if Method::Password.enabled(self.config, Some(&asker.to)) {
            if let Ok(status) = self.may(asker, Method::Nothing) {
                if self.open(asker, &status) {
                    return match self.pam {
                        Some(_) => self.ask_modules(asker, Ok(status), &Secret(Vec::new())),
                        None => Self::good(status),
                    };
                }
            }
        }
        Answer::Bad("no method".into())
    }

    /// Check a password. A refusal takes the same time whatever its reason is, also for a name
    /// that is no account's. The caller has set the clock.
    fn prove(
        &mut self,
        asker: &Asker,
        found: Result<Status, String>,
        secret: &Secret,
    ) -> Result<Status, String> {
        let found = match found {
            Ok(status) if secret.0.is_empty() => {
                if self.open(asker, &status) {
                    return su::current(status);
                }
                Err("password".into())
            }
            found => found,
        };
        su::check(found, secret)
    }

    /// A password that came without a question. The one clock of this try begins here, and runs on
    /// whoever is asked about the password.
    pub fn password(&mut self, asker: &Asker, mut fields: Fields) -> Result<Answer, Error> {
        self.began = Some(Instant::now());
        let change = fields.flag()?;
        let secret = Secret(fields.string()?.to_vec());
        // No client was asked for a new one. A session changes it.
        let mut found = match change {
            true => self
                .may(asker, Method::Password)
                .and(Err("a new password came with the old one".into())),
            false => self.may(asker, Method::Password),
        };
        if !change
            && self
                .config
                .says_yes("kerberosauthentication", Some(&asker.to))
        {
            let held = self.sign_in(asker, found.as_ref().ok(), &secret);
            let is_last = !self.config.says_yes("kerberosorlocalpasswd", None);
            match (held, found) {
                (Some(held), Ok(status)) => {
                    self.tickets = Some(held);
                    return Ok(Self::good(status));
                }
                (_, Err(why)) if is_last => return Ok(Answer::Bad(why)),
                _ if is_last => return Ok(Answer::Bad("password".into())),
                (_, still) => found = still,
            }
        }
        if self.pam.is_some() {
            return Ok(self.ask_modules(asker, found, &secret));
        }
        Ok(match self.prove(asker, found, &secret) {
            Ok(status) => Self::good(status),
            Err(why) => Answer::Bad(why),
        })
    }

    /// Ask for the password, and for a new one when it has to be changed.
    pub fn interactive(&mut self, line: &mut Server<Line>, asker: &Asker) -> Result<Answer, Error> {
        let found = self.may(asker, Method::Interactive);
        if self.pam.is_some() {
            return self.ask_with_modules(line, asker, found);
        }
        if let Ok(status) = &found {
            if self.open(asker, status) {
                return Ok(found.map_or_else(Answer::Bad, Self::good));
            }
        }
        let typed = match ask(line, true, "Password: ") {
            Ok(typed) => typed,
            Err(Gone::Asks(request)) => return Ok(Answer::Left(request)),
            Err(Gone::Lost(error)) => return Err(error),
        };
        // How long the user typed is no part of the check.
        self.began = Some(Instant::now());
        let status = match self.prove(asker, found, &typed) {
            Ok(status) if status.age == PasswordAge::ChangeRequired => status,
            Ok(status) => return Ok(Self::good(status)),
            Err(why) => return Ok(Answer::Bad(why)),
        };
        drop(typed);

        let name = &status.entry.account.name;
        let notice = status.notice.as_deref().unwrap_or_default();
        let first = format!("{notice}\nChanging password for {name}.\n");
        let mut gone = None;
        let mut asked = 0;
        let renewed = bu_shadow::renew(name, true, &mut |prompt| {
            // The old one, then the new one twice, and that again if it will not do.
            let before = match asked {
                0 => &first[..],
                3 | 5 => "It cannot be empty, the old one, or shorter than 6 characters.\n",
                _ => "",
            };
            asked += 1;
            ask(line, true, &format!("{before}{prompt}")).map_err(|why| gone = Some(why))
        });
        match (gone, renewed) {
            (Some(Gone::Asks(request)), _) => return Ok(Answer::Left(request)),
            (Some(Gone::Lost(error)), _) => return Err(error),
            (None, Err(why)) => return Ok(Answer::Bad(format!("the password stays: {why}"))),
            (None, Ok(())) => note!("sshd: password changed for {:?}", asker.user),
        }
        // The account with its new password.
        Ok(match login::inspect(&asker.user) {
            Ok(status) => Self::good(status),
            Err(why) => Answer::Bad(why),
        })
    }
}
