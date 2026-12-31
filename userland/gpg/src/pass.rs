//! Passphrases: from an option, from a descriptor, or from whoever is at the terminal.
use crate::{ask::line, stop, Desk, Gpg};
use bu_pgp::{
    decrypt::{Search, Secrets, SessionKey},
    files,
    say::{hex, Failure, Result},
    sealed::Sealed,
};
use bu_secret::Secret;
use std::{ffi::OsStr, fs::File, io::IsTerminal};

/// Who is asked, as --pinentry-mode has it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    #[default]
    Ask,
    Loopback,
    Cancel,
    Error,
}
/// The first line of a file or a descriptor, without its end. No byte behind it is taken.
pub fn first_line(from: &OsStr, special: bool) -> Result<Secret> {
    let own = line(&mut *files::input(from, special)?)?;
    Ok(own.unwrap_or_else(|| Secret(Vec::new())))
}

impl Desk {
    fn cancelled(&self) -> Option<Secret> {
        self.con.status("CANCELED_BY_USER");
        None
    }
    /// A passphrase for what the text says, asked for again where it is a `new` one. None where
    /// nobody gave one, which is told here. A script hears so many `times` how long it may be, once
    /// for each side that has a say in it.
    pub fn secret(&self, text: &str, new: bool, times: usize) -> Result<Option<Secret>> {
        let con = &self.con;
        let mode = self.set.pinentry;
        let loopback = mode == Mode::Loopback;
        if let Some(own) = &self.set.passphrase {
            if loopback || con.batch.get() {
                return Ok(Some(Secret(own.to_vec())));
            }
        }
        match mode {
            Mode::Cancel => {
                con.log("cancelled by user");
                return Ok(self.cancelled());
            }
            Mode::Error => {
                con.log("problem with the agent: No pinentry");
                con.status("ERROR get_passphrase 85");
                return Ok(self.cancelled());
            }
            _ => {}
        }
        con.flush();
        if loopback {
            (0..times).for_each(|_| con.status("INQUIRE_MAXLEN 100"));
        }
        if loopback && self.set.commands.is_some() {
            return Ok(self.hidden("passphrase.enter")?);
        }
        if loopback && con.batch.get() {
            return Err(stop(con, "Sorry, we are in batchmode - can't get input"));
        }
        let name = std::env::var_os("GPG_TTY").filter(|own| !own.is_empty());
        let name = name.unwrap_or_else(|| "/dev/tty".into());
        let open = File::options().read(true).write(true).open(name);
        let terminal = open
            .ok()
            .filter(|own| own.is_terminal() && !self.set.no_tty);
        let Some(terminal) = terminal else {
            if loopback {
                return Err(stop(con, "cannot open the terminal"));
            }
            con.log("problem with the agent: there is no terminal to ask on");
            con.status("ERROR get_passphrase 32870");
            return Ok(self.cancelled());
        };
        let ask = |text: &str| -> Result<Option<Secret>> {
            Ok(bu_secret::typed(&terminal, text, false)?.map(Secret))
        };
        for left in (0..3).rev() {
            let Some(own) = ask(&format!("{text}: "))? else {
                break;
            };
            if !new || self.set.repeat == 0 {
                return Ok(Some(own));
            }
            let Some(again) = ask("The same again: ")? else {
                break;
            };
            if bu_cipher::ct_eq(&own, &again) {
                return Ok(Some(own));
            }
            con.log(match left {
                0 => "the two are not the same",
                _ => "the two are not the same - try again",
            });
        }
        Ok(self.cancelled())
    }
    /// An answer that no line of a log may show.
    fn hidden(&self, word: &str) -> Result<Option<Secret>> {
        self.con.status(format!("GET_HIDDEN {word}"));
        let own = self.answer()?;
        if own.is_some() {
            self.con.status("GOT_IT");
        }
        Ok(own)
    }
}
/// What a message is known by to an agent that remembers its passphrase.
fn name_of(salt: [u8; 8]) -> String {
    format!("S{}", hex(&salt))
}
impl Gpg {
    /// The passphrase of a message, from the agent if there is one.
    fn word_of(&self, salt: [u8; 8], is_new: bool) -> Result<Option<Secret>> {
        let text = match is_new {
            true => "New passphrase for this message",
            false => "Passphrase for this message",
        };
        if !self.asks_agent() {
            return self.secret(text, is_new, 2);
        }
        let about = match is_new {
            true => "Enter passphrase\n",
            false => "Please enter the passphrase for decryption.",
        };
        match self.from_agent(&name_of(salt), about, text, is_new) {
            Ok(own) => Ok(Some(own)),
            Err(e) if e.code == crate::STOPPED => Err(e),
            Err(e) => {
                let what = &self.con;
                if e.code & 0xffff == 99 {
                    what.log("cancelled by user");
                    what.status("CANCELED_BY_USER");
                } else {
                    what.log(format_args!("problem with the agent: {}", e.text));
                    what.status(format!("ERROR get_passphrase {}", e.code));
                }
                Ok(None)
            }
        }
    }
    /// The passphrase for a new message.
    pub fn new_word(&self, salt: [u8; 8]) -> Result<Secret> {
        let fails = |text: &str, code: u32| {
            let own = Failure::new(text, (2 << 24) + code);
            self.con
                .error(format_args!("error creating passphrase: {}", own.text));
            Err(own)
        };
        match self.word_of(salt, true)? {
            Some(own) if own.is_empty() => {
                self.con.status("MISSING_PASSPHRASE");
                fails("Invalid passphrase", 31)
            }
            Some(own) => Ok(own),
            None => fails("Operation cancelled", 99),
        }
    }
}
impl Secrets for Gpg {
    fn passphrase(&self, salt: [u8; 8]) -> Result<Option<Secret>> {
        let own = self.word_of(salt, false)?;
        Ok(own.filter(|own| {
            if own.is_empty() {
                self.con.status("MISSING_PASSPHRASE");
            }
            !own.is_empty()
        }))
    }
    fn was_wrong(&self, salt: [u8; 8]) {
        if self.link.is_there(false) {
            let _ = self.link.ask(format!("CLEAR_PASSPHRASE {}", name_of(salt)));
        }
    }
    fn takes_unprotected(&self) -> bool {
        self.set.takes_unprotected
    }
    fn search(&self, to: &[Sealed]) -> Result<Search> {
        self.opened_by(to)
    }
    fn given(&self) -> Option<SessionKey> {
        let own = self.set.message_key.as_ref()?;
        Some(SessionKey {
            cipher: own.0,
            key: Secret(own.1.to_vec()),
        })
    }
    fn shows_key(&self) -> bool {
        self.set.shows_key
    }
    fn only_lists(&self) -> bool {
        self.set.only_lists
    }
}
