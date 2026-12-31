//! The private part of a key, from its file, or in the hands of the agent where the file wants a
//! passphrase.
use crate::{agent::refused, pass::Mode, Desk, Gpg};
use bu_pgp::{
    algorithm::Hash,
    decrypt::Search,
    key::PublicKey,
    keyblock::Keyblock,
    private::{Holder, Private},
    ring::Who,
    say::{day, hex, shown, Failure, Result},
    sealed::Sealed,
    store::{Form, Kept, List},
    trust::letter,
};
use bu_secret::Secret;
use std::{cell::Cell, rc::Rc};

/// What a failure is called in the numbers of an agent.
const AGENT: u32 = 4 << 24;

pub fn no_private() -> Failure {
    Failure::new("No secret key", 17)
}
fn in_card() -> Failure {
    Failure::new("the private key is in a card, which only the agent can use", 17)
}
fn cancelled() -> Failure {
    Failure::new("Operation cancelled", (2 << 24) + 99)
}

/// A failure with a private key, in the numbers of an agent.
fn numbered(own: Failure) -> Failure {
    let code = if own.code < 1 << 24 { AGENT } else { 0 };
    Failure::new(own.text, code + own.code)
}

/// A private key whose user wants to be asked for each use, where no agent does that.
struct Asks {
    desk: Rc<Desk>,
    text: String,
    /// Why it is so, which is said once.
    doubt: Cell<Option<String>>,
    own: Private,
}
impl Asks {
    fn asked(&self) -> Result<&dyn Holder> {
        if let Some(why) = self.doubt.take() {
            self.desk.con.log(why);
        }
        match self.desk.allows(&self.text)? {
            true => Ok(&self.own),
            false => Err(refused()),
        }
    }
}
impl Holder for Asks {
    fn key(&self) -> &PublicKey {
        &self.own.key
    }
    fn sign(&self, hash: Hash, digest: &[u8]) -> Result<Vec<Vec<u8>>> {
        self.asked()?.sign(hash, digest)
    }
    fn shared(&self, point: &[u8], wrapped: &[u8]) -> Result<Option<Secret>> {
        self.asked()?.shared(point, wrapped)
    }
    fn opened(&self, numbers: &[Vec<u8>]) -> Result<Option<Secret>> {
        self.asked()?.opened(numbers)
    }
}

impl Gpg {
    /// Whether the user of a key has to agree to each use, by its own file or by the list for ssh,
    /// and why, where that is not clear from them.
    fn is_asked_for(&self, key: &PublicKey, kept: &Kept) -> (bool, Option<String>) {
        if kept.asks(false) {
            return (true, None);
        }
        let grip = key.keygrip().unwrap_or_default();
        let list = List::of(&self.set.home);
        (list.asks(&grip), list.doubt(&grip))
    }
    /// An opened private key for its use, which may ask first.
    pub fn for_use(&self, block: &Keyblock, own: Private) -> Result<Box<dyn Holder>> {
        let kept = self.store.read(&own.key)?;
        let asks = kept.map(|kept| self.is_asked_for(&own.key, &kept));
        let Some((true, doubt)) = asks else {
            return Ok(Box::new(own));
        };
        let name = shown(&block.name(&self.state(block)));
        let text = format!(
            "Allow the use of the key {} of \"{name}\"?",
            own.key.long_id()
        );
        Ok(Box::new(Asks {
            desk: self.desk.clone(),
            text,
            doubt: Cell::new(doubt),
            own,
        }))
    }
    /// The private part of `key`, which belongs to `block`, or the agent that uses it.
    pub fn private(&self, block: &Keyblock, key: &PublicKey) -> Result<Box<dyn Holder>> {
        let there = match self.store.read(key) {
            Ok(Some(kept)) => match kept.form {
                Form::Open(_) if self.is_asked_for(key, &kept).0 => self.agent_opens(key),
                Form::Open(own) => return Ok(Box::new(own)),
                Form::Card(_) if self.link.is_there(true) => true,
                Form::Card(_) => return Err(in_card()),
                _ => self.agent_opens(key),
            },
            Ok(None) if self.link.has(key) => true,
            Ok(None) => return Err(no_private()),
            // The agent may know what this program does not.
            Err(e) => match self.agent_opens(key) {
                true => true,
                false => return Err(e),
            },
        };
        if there {
            return Ok(Box::new(self.held(block, key)?));
        }
        let own = self.unlocked(block, key)?;
        self.for_use(block, own.0)
    }
    /// The private part itself with the passphrase of its file, which is empty where it has none.
    pub fn unlocked(&self, block: &Keyblock, key: &PublicKey) -> Result<(Private, Secret)> {
        let kept = self.store.read(key)?.ok_or_else(no_private)?;
        self.unlocked_form(block, key, kept.form)
    }
    /// The same for what was read from its file.
    pub fn unlocked_form(
        &self,
        block: &Keyblock,
        key: &PublicKey,
        form: Form,
    ) -> Result<(Private, Secret)> {
        let form = match form {
            Form::Open(own) => return Ok((own, Secret(Vec::new()))),
            Form::Card(_) => return Err(in_card()),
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
        let given = self.is_given();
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
    /// Try the private keys that are here on the packets of a message, one after the other.
    pub fn opened_by(&self, to: &[Sealed]) -> Result<Search> {
        let con = &self.con;
        let checker = self.checker();
        let mut why = Failure::new("No secret key", (2 << 24) + 17);
        let mut tried = Vec::new();
        let first = self.set.tries.iter().filter_map(|own| {
            let who = Who::read(own.as_encoded_bytes()).ok()?;
            self.rings.find(&who).map(|own| own.0)
        });
        for block in first.chain(self.rings.keys()) {
            if !self.has_private(block) {
                continue;
            }
            checker.look(block, 0);
            for key in block.keys().filter(|own| self.has(own)) {
                if tried.contains(&&key.fingerprint) {
                    continue;
                }
                tried.push(&key.fingerprint);
                let id = key.long_id();
                let fits = to.iter().enumerate().filter(|(_, own)| {
                    let hidden = own.id == [0; 8] && !self.set.skips_hidden;
                    own.fits(key) && (own.id == key.id() || hidden || self.set.tries_all)
                });
                for (at, own) in fits {
                    let hidden = own.id == [0; 8];
                    if hidden {
                        con.info(format_args!(
                            "anonymous recipient; trying secret key {id} ..."
                        ));
                    }
                    let private = match self.private(block, key) {
                        Ok(own) => own,
                        Err(e) if e.code == crate::STOPPED => return Err(e),
                        // Nobody is asked for the same key again.
                        Err(e) => {
                            why = numbered(e);
                            break;
                        }
                    };
                    let session = match own.open(&*private) {
                        Ok(own) => own,
                        Err(e) if e.code == crate::STOPPED => return Err(e),
                        // An agent whose user does not answer is not asked again.
                        Err(e) => {
                            let ends = e.code >= AGENT && e.code & 0xffff != 7;
                            why = e;
                            match ends {
                                true => break,
                                false => continue,
                            }
                        }
                    };
                    let state = checker.look(block, 0);
                    let own = block.keys().position(|own| own == key).unwrap_or(0);
                    let own = own.checked_sub(1).and_then(|at| state.subkeys.get(at));
                    let own = own.unwrap_or(&state.primary);
                    if let Some(end) = own.expires.filter(|_| own.is_expired(self.rules.now)) {
                        let end = con.long_time(end);
                        con.info(format_args!("Note: secret key {id} expired at {end}"));
                    }
                    if own.revoked.is_some() || state.primary.revoked.is_some() {
                        con.info(format_args!("Note: secret key {id} is revoked"));
                    }
                    let main = &block.primary.fingerprint;
                    let owner = letter(self.trust.borrow().trusted(main) & 15);
                    let print = key.hex();
                    con.status(format!("DECRYPTION_KEY {print} {} {owner}", hex(main)));
                    if hidden {
                        con.info("okay, we are the anonymous recipient.");
                    }
                    return Ok(Ok((session, at)));
                }
            }
        }
        Ok(Err(why))
    }
    /// The passphrase for a new file, which may be empty.
    pub fn word_for(&self, what: &str) -> Result<Secret> {
        let prompt = format!("New passphrase for {what}");
        if self.asks_agent() {
            let about = format!("Please enter the new passphrase for\n{what}");
            return self.from_agent("X", &about, &prompt, true);
        }
        let own = self.secret(&prompt, true, 1)?;
        let own = own.ok_or_else(cancelled)?;
        if own.is_empty() && self.set.passphrase.is_none() {
            self.con
                .log("Note: without a passphrase, whoever gets the file has the key");
        }
        Ok(own)
    }
}
