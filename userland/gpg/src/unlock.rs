//! The private part of a key, from its file, with a passphrase where the file wants one.
use crate::{pass::Mode, Gpg};
use bu_pgp::{
    key::PublicKey,
    keyblock::Keyblock,
    private::Private,
    say::{day, shown, Failure, Result},
    store::Form,
};
use bu_secret::Secret;

/// What a failure is called in the numbers of an agent.
const AGENT: u32 = 4 << 24;

pub fn no_private() -> Failure {
    Failure::new("No secret key", 17)
}
fn cancelled() -> Failure {
    Failure::new("Operation cancelled", (2 << 24) + 99)
}

impl Gpg {
    /// The private part of `key`, which belongs to `block`.
    pub fn private(&self, block: &Keyblock, key: &PublicKey) -> Result<Private> {
        self.unlocked(block, key).map(|own| own.0)
    }
    /// The same with the passphrase of its file, which is empty where it has none.
    pub fn unlocked(&self, block: &Keyblock, key: &PublicKey) -> Result<(Private, Secret)> {
        let kept = self.store.read(key)?.ok_or_else(no_private)?;
        let form = match kept.form {
            Form::Open(own) => return Ok((own, Secret(Vec::new()))),
            Form::Card => {
                return Err(Failure::new(
                    "the private key is in a card, and cards are not here",
                    17,
                ))
            }
            own => own,
        };
        for word in self.words.borrow().iter() {
            if let Some(own) = form.open(key, word)? {
                return Ok((own, Secret(word.to_vec())));
            }
        }
        let name = shown(&block.name(&self.state(block)));
        let (id, main) = (key.long_id(), block.primary.long_id());
        let loopback = self.set.pinentry == Mode::Loopback;
        let given = self.set.passphrase.is_some() && (loopback || self.con.batch.get());
        if loopback && !given {
            self.con.status(format!("USERID_HINT {id} {name}"));
            let algorithm = key.algorithm;
            self.con
                .status(format!("NEED_PASSPHRASE {id} {main} {algorithm} 0"));
        }
        let text = format!(
            "Passphrase for \"{name}\", {} key {id} of {}",
            key.kind(),
            day(key.created.into())
        );
        // A person may be wrong. A script gives the same one again.
        let times = if loopback || given { 1 } else { 3 };
        for left in (0..times).rev() {
            let Some(word) = self.secret(&text, false, 1)? else {
                return Err(cancelled());
            };
            if let Some(own) = form.open(key, &word)? {
                let copy = Secret(word.to_vec());
                self.words.borrow_mut().push(word);
                return Ok((own, copy));
            }
            if left > 0 {
                self.con.log("this is not the passphrase - try again");
            }
        }
        Err(Failure::new("Bad passphrase", AGENT + 11))
    }
    /// The passphrase for a new file, which may be empty.
    pub fn word_for(&self, what: &str) -> Result<Secret> {
        let own = self.secret(&format!("New passphrase for {what}"), true, 1)?;
        let own = own.ok_or_else(cancelled)?;
        if own.is_empty() && self.set.passphrase.is_none() {
            self.con
                .log("Note: without a passphrase, whoever gets the file has the key");
        }
        Ok(own)
    }
}
