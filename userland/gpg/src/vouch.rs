//! Signatures over the names of a key, by which one says whose key it is: --sign-key,
//! --lsign-key, --quick-sign-key, --quick-lsign-key, and --quick-revoke-sig.
use crate::{
    certify::{self, Owner, Vouch},
    export::is_local,
    generate,
    signing::Signer,
    unlock::no_private,
    Gpg,
};
use bu_pgp::{
    key::PublicKey,
    keyblock::{grouped, Keyblock, Part, State, Verdict, CERTIFIES},
    ring::Who,
    say::{day, shown, Failure, Result},
    signature::Signature,
};
use std::ffi::OsString;

/// A new signature: over which name, and whether it takes the place of one for oneself alone.
pub struct Vouched {
    name: Vec<u8>,
    sig: Signature,
    instead: Option<Vec<u8>>,
}
impl Vouched {
    /// Add it to its key.
    pub fn put(self, block: &mut Keyblock) {
        // Somebody else may have deleted the name in the meantime.
        let user = block.users.iter_mut().find(|own| own.name == self.name);
        if let Some(user) = user {
            user.sigs
                .retain(|own| Some(&own.body) != self.instead.as_ref());
            user.sigs.push(self.sig);
        }
    }
}
/// How somebody vouches for a key.
#[derive(Clone, Default)]
pub struct How {
    /// Without a question.
    pub quick: bool,
    /// Somebody has to say how far the owner of the key may vouch for others.
    pub trusts: bool,
    pub word: Vouch,
}
impl How {
    /// As the name of a command has it.
    fn of(command: &str, quick: bool) -> Self {
        let local = command.ends_with("lsign-key");
        let word = Vouch {
            local,
            ..Vouch::default()
        };
        Self {
            quick,
            trusts: false,
            word,
        }
    }
}

impl Gpg {
    pub fn quick_vouch(&mut self, operands: &[OsString]) -> Result<()> {
        let Some((print, names)) = operands.split_first() else {
            return Err(self.usage("--quick-[l]sign-key fingerprint [userids]"));
        };
        let Ok(block) = self.by_print(print, "") else {
            return Ok(());
        };
        let state = self.state_of(&block);
        let fails = |text: &str, code: u32| {
            self.con.error(text);
            let code = (2 << 24) + code;
            self.con.status(format!("ERROR keyedit.sign-key {code}"));
            Ok(())
        };
        if state.primary.revoked.is_some() {
            return fails("Key is revoked.  Unable to sign.", 94);
        }
        let mut wanted = self.names_of(&block, &state);
        if !names.is_empty() {
            let mut some = Vec::new();
            for name in names {
                let who = Who::read(name.as_encoded_bytes()).ok();
                let fits = |at: &usize| who.as_ref().is_some_and(|own| is_called(&block, *at, own));
                let own: Vec<_> = (0..block.users.len()).filter(fits).collect();
                if own.is_empty() {
                    let name = shown(name.as_encoded_bytes());
                    self.con
                        .log(format_args!("Invalid user ID '{name}': Not found"));
                    return fails("No matching user IDs.  Nothing to sign.", 16);
                }
                some.extend(own);
            }
            wanted.retain(|at| some.contains(at));
        }
        let is_changed = self.vouch(&block, &state, &wanted, true)?;
        if !is_changed {
            self.con.log("Key not changed so no update needed.");
        }
        Ok(())
    }
    pub fn vouch_for(&mut self, operands: &[OsString]) -> Result<()> {
        let [name] = operands else {
            return Err(self.usage(&format!("--{} user-id", self.set.command)));
        };
        let found = self.rings.find(&self.who(name)?);
        let Some(block) = found.map(|own| own.0.clone()) else {
            let name = shown(name.as_encoded_bytes());
            self.con
                .error(format_args!("key \"{name}\" not found: No public key"));
            return Ok(());
        };
        self.checker().look(&block, 0);
        let state = self.state_of(&block);
        let wanted = self.names_of(&block, &state);
        let mut goes_on = true;
        if state.primary.revoked.is_some() {
            self.con.error("Key is revoked.  Unable to sign.");
            goes_on = false;
        } else if wanted.len() > 1 && !self.set.yes {
            wanted.iter().for_each(|at| {
                self.person(format_args!("     {}", shown(&block.users[*at].told())))
            });
            goes_on = self.agrees("keyedit.sign_all.okay", "Sign all of these names?")?;
        }
        if !(goes_on && self.vouch(&block, &state, &wanted, false)?) {
            self.person("\nKey not changed so no update needed.");
        }
        Ok(())
    }
    /// The names of a key that its owner stands by.
    pub fn names_of(&self, block: &Keyblock, state: &State) -> Vec<usize> {
        let now = self.rules.now;
        let all = (0..block.users.len()).filter(|at| {
            let own = &state.users[*at];
            own.is_valid()
                || own.own.is_some() && own.revoked.is_none() && state.primary.is_expired(now)
        });
        all.collect()
    }
    /// The last word of a key about a name of another one.
    pub fn last_word<'a>(
        &self,
        block: &'a Keyblock,
        at: usize,
        by: &PublicKey,
    ) -> Option<&'a Signature> {
        let mut rules = self.rules.clone();
        let quiet = bu_pgp::say::Console::silent();
        let good = |own: &&Signature| {
            let is_by = match own.issuer() {
                Some(own) => own == by.fingerprint,
                None => own.issuer_id() == by.id(),
            };
            // It is one's own word, whatever it insists on.
            let notes = own.notations();
            rules.known = notes
                .map(|own| String::from_utf8_lossy(own.name).into_owned())
                .collect();
            is_by
                && matches!(own.class, 0x10..=0x13 | 0x30)
                && block.over(Part::User(at), own, by, &rules, &quiet) == Verdict::Good
        };
        let all = block.users[at].sigs.iter().filter(good);
        all.max_by_key(|own| (own.created, own.class))
    }
    /// Sign the names of a key. False where nothing changed.
    fn vouch(
        &mut self,
        block: &Keyblock,
        state: &State,
        wanted: &[usize],
        quick: bool,
    ) -> Result<bool> {
        let how = How::of(self.set.command, quick);
        let done = self.vouches(block, state, wanted, &how)?;
        if done.is_empty() {
            return Ok(false);
        }
        self.altered(&block.primary.fingerprint, |_, block| {
            done.into_iter().for_each(|own| own.put(block));
            Ok(())
        })?;
        self.has_new_word()?;
        Ok(true)
    }
    /// The signatures of all that sign, or none where one of them cannot.
    pub fn vouches(
        &self,
        block: &Keyblock,
        state: &State,
        wanted: &[usize],
        how: &How,
    ) -> Result<Vec<Vouched>> {
        let Ok(signers) = self.signers(CERTIFIES) else {
            self.con.set_failed();
            return Ok(Vec::new());
        };
        let mut done = Vec::new();
        for by in &signers {
            match self.vouched(block, state, wanted, by, how) {
                Ok(own) => done.extend(own),
                Err(e) if e.code == crate::STOPPED => return Err(e),
                Err(e) => {
                    let text = format!("signing failed: {}", e.text);
                    self.con.error(&text);
                    self.con.status(format!("ERROR keysig {}", e.code));
                    self.con.error(&text);
                    return Ok(Vec::new());
                }
            }
        }
        Ok(done)
    }
    /// What somebody says of a key decides which others are believed.
    pub fn has_new_word(&self) -> Result<()> {
        let is_there = self.trust.borrow().is_there && !self.set.dry_run;
        match is_there {
            true => self.trust.borrow_mut().set_stale(),
            false => Ok(()),
        }
    }
    /// The signatures of one key over the names that it has not signed yet.
    fn vouched(
        &self,
        block: &Keyblock,
        state: &State,
        wanted: &[usize],
        by: &Signer,
        how: &How,
    ) -> Result<Vec<Vouched>> {
        let (quick, local) = (how.quick, how.word.local);
        let id = by.key().long_id();
        if state.primary.is_expired(self.rules.now) {
            self.con.log("This key has expired!  Unable to sign.");
            return Ok(Vec::new());
        }
        let mut names = Vec::new();
        for at in wanted {
            let name = shown(&block.users[*at].told());
            let last = self.last_word(block, *at, by.key());
            let old = last.filter(|own| own.class != 0x30 && !own.is_expired(self.rules.now));
            let mut instead = None;
            if let Some(old) = old {
                if is_local(old) && !local {
                    self.person(format_args!(
                        "Your signature over \"{name}\" is for yourself alone so far."
                    ));
                    let text = "Make it one that others get as well?";
                    if !quick && !self.agrees("sign_uid.local_promote_okay", text)? {
                        continue;
                    }
                    instead = Some(old.body.clone());
                } else {
                    self.person(format_args!("\"{name}\" was already signed by key {id}"));
                    if !self.set.signs_again {
                        continue;
                    }
                }
            }
            names.push((*at, last, instead));
        }
        if names.is_empty() {
            self.person(format_args!("Nothing to sign with key {id}"));
            self.con.status(format!("ALREADY_SIGNED {id}"));
            return Ok(Vec::new());
        }
        let created = generate::time();
        let asks = self.set.asks_cert_end && !quick;
        let end = self.end_of(self.set.cert_expires.as_deref(), asks, created)?;
        let level = match self.set.asks_level && !quick {
            true => self.level()?,
            false => self.set.cert_level,
        };
        if !quick || self.con.verbose.get() > 0 {
            self.shown_before(block, state, names.iter().map(|own| own.0), &how.word);
        }
        let mut word = how.word.clone();
        if how.trusts {
            let Some(own) = self.ask_trust()? else {
                return Ok(Vec::new());
            };
            word.trust = Some(own);
        }
        if !quick && !self.set.yes {
            let name = shown(&by.block.name(&self.state_of(&by.block)));
            let text = format!("Sign this key with your key \"{name}\" ({id})?");
            if !self.agrees("sign_uid.okay", &text)? {
                return Ok(Vec::new());
            }
        }
        let private = self.private(&by.block, by.key())?;
        let owner = Owner {
            own: &*private,
            hash: self.set.cert_hash,
        };
        let mut done = Vec::new();
        for (at, last, instead) in names {
            let user = &block.users[at];
            let notes = (&self.set.cert_notes[..], &self.set.cert_pages[..]);
            let subs = self.says(by, Some(&block.primary), end, notes);
            let sig = certify::vouched(block, &owner, user, 0x10 + level, last, subs, &word)?;
            let kind = bu_pgp::algorithm::name(by.key().algorithm);
            self.con.verbose(format_args!(
                "{kind}/{} signature from: \"{id} {}\"",
                sig.hash.name(),
                shown(&by.block.name(&self.state_of(&by.block)))
            ));
            done.push(Vouched {
                name: user.name.clone(),
                sig,
                instead,
            });
        }
        Ok(done)
    }
    /// How far the owner of a key may vouch for others: the steps, the weight, and the domain.
    fn ask_trust(&self) -> Result<Option<(u8, u8, String)>> {
        self.person(TRUSTS);
        let amount = loop {
            let own = self.line("trustsig_prompt.trust_value", "Your choice? ")?;
            match own.as_deref() {
                None => return Ok(None),
                Some("1") => break 60,
                Some("2") => break 120,
                Some(_) => self.person("There is no such choice."),
            }
        };
        self.person("\nHow many steps far? With 1, only the keys that this owner signs count. With 2, their\nowners may vouch for others as well, and so on.\n");
        let depth = loop {
            let own = self.line("trustsig_prompt.trust_depth", "Steps, from 1 to 255: ")?;
            let Some(own) = own else { return Ok(None) };
            match own.parse() {
                Ok(own @ 1..=255_u8) => break own,
                _ => self.person("This is no such number."),
            }
        };
        self.person("\nFor mail addresses in one domain alone? Then name it.\n");
        loop {
            let own = self.line("trustsig_prompt.trust_regexp", "Domain, or nothing: ")?;
            let Some(own) = own else { return Ok(None) };
            match own.contains(char::is_whitespace) || own.contains(char::is_control) {
                false => return Ok(Some((depth, amount, own))),
                true => self.person("This is no domain."),
            }
        }
    }
    /// How well somebody looked whose key it is.
    fn level(&self) -> Result<u8> {
        let usual = self.set.cert_level;
        self.person(LEVELS);
        loop {
            let text = format!("Your choice [{usual}]: ");
            let own = self.ask("GET_LINE", "sign_uid.class", &text)?;
            let Some(own) = own else {
                return Err(Failure::new("", crate::STOPPED));
            };
            match own.as_encoded_bytes() {
                b"" => return Ok(usual),
                [own @ b'0'..=b'3'] => return Ok(own - b'0'),
                _ => self.person(LEVELS),
            }
        }
    }
    fn shown_before(
        &self,
        block: &Keyblock,
        state: &State,
        names: impl Iterator<Item = usize>,
        how: &Vouch,
    ) {
        let key = &block.primary;
        let end = match state.primary.expires {
            Some(own) => format!("expires: {}", day(own)),
            None => "expires: never".into(),
        };
        self.person(format_args!(
            "\npub  {}/{}\n     created: {}  {end}\n Primary key fingerprint: {}\n",
            key.kind(),
            key.long_id(),
            day(key.created.into()),
            grouped(&key.fingerprint)
        ));
        names.for_each(|at| self.person(format_args!("     {}", shown(&block.users[at].told()))));
        self.person("");
        if how.local {
            self.person("The signature is for you alone: no export has it.\n");
        }
        if how.fixed {
            self.person("The signature can never be taken back.\n");
        }
    }

    pub fn quick_take_back(&mut self, operands: &[OsString]) -> Result<()> {
        let [name, by, names @ ..] = operands else {
            return Err(self.usage("--quick-revoke-sig USER-ID SIG-USER-ID [userids]"));
        };
        let done = self.taken_back(name, by, names);
        match done {
            Err(e) if e.code != crate::STOPPED => {
                let text = format!("revoking the key signature failed: {}", e.text);
                self.con.error(text);
                self.con
                    .status(format!("ERROR keyedit.revoke.sig {}", e.code));
                Ok(())
            }
            own => own,
        }
    }
    fn taken_back(&mut self, name: &OsString, by: &OsString, names: &[OsString]) -> Result<()> {
        let found = self.rings.find(&self.who(name)?);
        let Some(block) = found.map(|own| own.0.clone()) else {
            let name = shown(name.as_encoded_bytes());
            self.con
                .log(format_args!("key \"{name}\" not found: No public key"));
            return Err(Failure::new("No public key", (2 << 24) + 9));
        };
        let own = self.rings.find(&self.who(by)?).map(|own| own.0);
        let own = own.filter(|own| self.has(&own.primary));
        let own = own.ok_or_else(no_private)?.clone();
        self.checker().look(&own, 0);
        let id = own.primary.long_id();
        let mut wanted: Vec<usize> = (0..block.users.len()).collect();
        if !names.is_empty() {
            let mut some = Vec::new();
            for name in names {
                let who = Who::read(name.as_encoded_bytes()).ok();
                let is_it =
                    |at: &&usize| who.as_ref().is_some_and(|own| is_called(&block, **at, own));
                let before = some.len();
                some.extend(wanted.iter().filter(is_it).copied());
                if some.len() == before {
                    let name = shown(name.as_encoded_bytes());
                    self.con
                        .info(format_args!("Invalid user ID '{name}': Not found"));
                }
            }
            wanted.retain(|at| some.contains(at));
        }
        // What a key says of itself has commands of its own.
        wanted.retain(|_| own.primary.fingerprint != block.primary.fingerprint);
        let mut all = Vec::new();
        for at in wanted {
            match self.last_word(&block, at, &own.primary) {
                Some(last) if last.class == 0x30 => {
                    let day = day(last.created.into());
                    self.con
                        .info(format_args!("sig by {id} already revoked at {day}"));
                }
                Some(last) => all.push((at, last)),
                None => {}
            }
        }
        if all.is_empty() {
            return Ok(());
        }
        let private = self.private(&own, &own.primary)?;
        let owner = Owner {
            own: &*private,
            hash: self.set.cert_hash,
        };
        let mut done = Vec::new();
        for (at, last) in all {
            let user = &block.users[at];
            let sig = certify::taken_back(&block, &owner, user, last, (0, b""))?;
            done.push((user.name.clone(), sig));
        }
        self.altered(&block.primary.fingerprint, |_, block| {
            for (name, sig) in done {
                let user = block.users.iter_mut().find(|own| own.name == name);
                if let Some(user) = user {
                    user.sigs.insert(0, sig);
                }
            }
            Ok(())
        })?;
        self.has_new_word()
    }
}
/// Whether a word stands for this name of a key.
fn is_called(block: &Keyblock, at: usize, who: &Who) -> bool {
    let mut own = Keyblock::new(block.primary.clone());
    own.users.push(block.users[at].clone());
    !matches!(who, Who::Id(_) | Who::Exactly(_) | Who::Grip(_)) && who.fits(&own).is_some()
}

const TRUSTS: &str = "\
How far do you trust the owner of this key to check whose keys others are?

  1  a little
  2  fully
";
const LEVELS: &str = "\
How well did you check that this key belongs to whoever is named on it?

  0  I say nothing about it
  1  not at all
  2  a little
  3  very well
";
