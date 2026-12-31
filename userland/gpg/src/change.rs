//! What an owner changes in the own key: --quick-add-key, --quick-set-expire, --quick-add-uid,
//! --quick-set-primary-uid, --quick-revoke-uid, --quick-update-pref, --change-passphrase, and
//! --generate-revocation.
use crate::{
    certify::{self, Change, Owner},
    generate::{self, Source},
    Gpg,
};
use bu_pgp::{
    key::PublicKey,
    keyblock::{Keyblock, State, Subkey, User, ENCRYPTS},
    private::Holder,
    ring::{Entry, Who},
    say::{day, shown, unhex, Failure, Result},
    signature::sub,
    store,
};
use std::ffi::OsString;

/// The front of the numbers that the program itself gives a failure.
const OWN: u32 = 2 << 24;

impl Gpg {
    /// The key that a command names, whose private part is here.
    fn mine(&self, name: &OsString) -> Result<Keyblock> {
        let told = shown(name.as_encoded_bytes());
        let why = match self.rings.find(&self.who(name)?) {
            None => Failure::no_key(),
            Some((block, _)) if !self.has(&block.primary) => crate::unlock::no_private(),
            Some((block, _)) => return Ok(block.clone()),
        };
        self.con
            .error(format_args!("key \"{told}\" not found: {}", why.text));
        Err(why)
    }
    /// The same by its fingerprint alone. A failure is told, with the word for a script.
    pub fn by_print(&self, name: &OsString, word: &str) -> Result<Keyblock> {
        let told = shown(name.as_encoded_bytes());
        let fails = |text: String, code: u32| {
            self.con.error(text);
            if !word.is_empty() {
                self.con.status(format!("ERROR {word} {code}"));
            }
            Err(Failure::new("", code))
        };
        let print = match self.who(name) {
            Ok(Who::Id(own)) if own.len() >= 20 => own,
            _ => return fails(format!("\"{told}\" is not a fingerprint"), OWN + 88),
        };
        let Some((block, at)) = self.rings.find(&Who::Id(print)) else {
            return fails(format!("key \"{told}\" not found: No public key"), 9);
        };
        self.checker().look(block, 0);
        if at != 0 {
            let text = format!("\"{told}\" is not the primary fingerprint");
            return fails(text, OWN + 88);
        }
        Ok(block.clone())
    }
    /// Change a key as it is in its file now, and nobody else changes it meanwhile.
    pub fn altered(
        &mut self,
        print: &[u8],
        how: impl FnOnce(&Self, &mut Keyblock) -> Result<()>,
    ) -> Result<()> {
        if self.set.dry_run {
            return Ok(());
        }
        let (ring, _) = self.place_of(print).ok_or_else(Failure::no_key)?;
        self.rings.0[ring].lock()?;
        let done = self.altered_in(ring, print, how);
        self.rings.0[ring].unlock();
        done?;
        // What the key says of others follows from it.
        let owned = self.trust.borrow().given(print).unwrap_or(0) != 0;
        match owned && self.trust.borrow().is_there {
            true => self.trust.borrow_mut().set_stale(),
            false => Ok(()),
        }
    }
    fn altered_in(
        &mut self,
        ring: usize,
        print: &[u8],
        how: impl FnOnce(&Self, &mut Keyblock) -> Result<()>,
    ) -> Result<()> {
        // Another program may have changed the file before it was locked.
        let found = self.place_of(print).filter(|own| own.0 == ring);
        let (_, at) = found.ok_or_else(Failure::no_key)?;
        let Entry::Key(own) = &self.rings.0[ring].entries[at] else {
            return Err(Failure::no_key());
        };
        let mut block = own.block.clone();
        how(self, &mut block)?;
        if let Entry::Key(own) = &mut self.rings.0[ring].entries[at] {
            own.change(block)?;
        }
        self.rings.0[ring].save()
    }

    pub fn quick_add_key(&mut self, operands: &[OsString]) -> Result<()> {
        const FORM: &str = "--quick-add-key FINGERPRINT [ALGO [USAGE [EXPIRE]]]";
        if operands.is_empty() || operands.len() > 4 {
            return Err(self.usage(FORM));
        }
        let Ok(block) = self.by_print(&operands[0], "keyedit.addkey") else {
            return Ok(());
        };
        let done = self.add_key(&block, &operands[1..]);
        match done {
            Err(e) if e.code == crate::STOPPED => return Err(e),
            Err(e) => {
                self.con
                    .error(format_args!("Key generation failed: {}", e.text));
                let code = if e.code < OWN { OWN + e.code } else { e.code };
                self.con.status(format!("ERROR key_generate {code}"));
                self.con.status("KEY_NOT_CREATED ");
                self.con.log("Key not changed so no update needed.");
            }
            Ok(print) => self.con.status(format!("KEY_CREATED S {print}")),
        }
        Ok(())
    }
    fn add_key(&mut self, block: &Keyblock, operands: &[OsString]) -> Result<String> {
        let word = |at: usize| {
            let own = operands.get(at).map(|own| own.to_string_lossy());
            own.map(|own| own.into_owned()).unwrap_or_default()
        };
        let created = generate::time();
        let algorithm = match &word(0)[..] {
            "" | "-" | "default" => self.set.new_algorithm.clone(),
            _ => None,
        };
        // Of a pair of kinds, the second one is for a subkey.
        let algorithm = algorithm.and_then(|own| Some(own.split_once('+')?.1.to_owned()));
        let algorithm = algorithm.unwrap_or_else(|| word(0));
        let uses = word(1).to_ascii_lowercase();
        let (from, usage) = match algorithm.eq_ignore_ascii_case("card") {
            true => self.from_card(&uses)?,
            false => {
                let (make, usage) = generate::subkey(&algorithm, &uses)?;
                (Source::New(make), usage)
            }
        };
        let expires = generate::end(&word(2), created)?;
        let is_new = matches!(from, Source::New(_));
        let own = self.new_subkey(block, from, (created, usage, expires))?;
        let key = own.key.clone();
        let done = self.altered(&block.primary.fingerprint, |_, block| {
            block.subkeys.push(own);
            Ok(())
        });
        if done.is_err() && is_new {
            let _ = self.store.remove(&key);
        }
        done.map(|()| key.hex())
    }
    /// A subkey from wherever it comes, bound to its key, which nobody has changed so far.
    pub fn new_subkey(
        &self,
        block: &Keyblock,
        from: Source,
        (created, usage, expires): (u32, u8, Option<u32>),
    ) -> Result<Subkey> {
        if !self.has(&block.primary) {
            self.con
                .log("The private part of the primary key is not here.");
            return Err(crate::unlock::no_private());
        }
        let hash = self.set.cert_hash;
        let bound = |primary: &dyn Holder, own: &dyn Holder| {
            let by = Owner { own: primary, hash };
            let sig = certify::subkey(block, &by, own, created, usage, expires)?;
            Ok(Subkey {
                key: own.key().clone(),
                sigs: vec![sig],
            })
        };
        let make = match from {
            Source::New(own) => own,
            Source::Card(_) | Source::Copied(..) | Source::There(_) => {
                let primary = self.private(block, &block.primary)?;
                let key = match from {
                    Source::Card(place) => {
                        self.key_of_card(place, created, usage & ENCRYPTS != 0)?
                    }
                    Source::There(own) => *own,
                    _ => return Err(crate::unlock::no_private()),
                };
                return bound(&*primary, &*self.private(block, &key)?);
            }
        };
        let or_none = |own: Result<Subkey>, key: &PublicKey| {
            own.inspect_err(|_| drop(self.store.remove(key)))
        };
        let kept = self.store.read(&block.primary)?;
        let guarded = kept.is_none_or(|own| own.form.is_guarded());
        if guarded && !self.set.dry_run && !self.is_given() && self.agent_opens(&block.primary) {
            let mut primary = self.held(block, &block.primary)?;
            let mut maker = self.maker_like(&primary)?;
            let name = shown(&block.name(&self.state(block)));
            let own = maker.make(make, created, &name, Some(&block.primary))?;
            maker.with(&mut primary);
            return or_none(bound(&primary, &own), own.key());
        }
        let (primary, old) = self.unlocked(block, &block.primary)?;
        let primary = self.for_use(block, primary)?;
        let given = self.set.passphrase.is_some();
        let word = match given || old.is_empty() && self.con.batch.get() {
            // The passphrase of the key is that of its subkeys, unless somebody says another one.
            true => old,
            false => self.word_for("the new subkey")?,
        };
        let own = make.key(created)?;
        if !self.set.dry_run {
            self.keep(&own, &word)?;
        }
        or_none(bound(&*primary, &own), &own.key)
    }

    pub fn quick_expire(&mut self, operands: &[OsString]) -> Result<()> {
        if operands.len() < 2 {
            return Err(self.usage("--quick-set-expire FINGERPRINT EXPIRE [SUBKEY-FPRS]"));
        }
        let Ok(block) = self.by_print(&operands[0], "set_expire") else {
            return Ok(());
        };
        let fails = |own: &Self, text: String, code: u32| {
            own.con.error(text);
            own.con.status(format!("ERROR set_expire {code}"));
            Ok(())
        };
        let time = shown(operands[1].as_encoded_bytes());
        // Each key counts from its own time, and the end is the same one for all.
        let from = generate::time();
        let Ok(end) = generate::end(&time, from) else {
            let text = format!("'{time}' is not a valid expiration time");
            return fails(self, text, OWN + 55);
        };
        let end = end.map(|own| from.saturating_add(own));
        let state = self.state(&block);
        let mut wanted = Vec::new();
        for own in &operands[2..] {
            if own == "*" {
                let good = state.subkeys.iter().enumerate().filter(|(_, own)| {
                    own.valid && own.revoked.is_none() && !own.is_expired(self.rules.now)
                });
                wanted.extend(good.map(|own| own.0));
                continue;
            }
            let told = shown(own.as_encoded_bytes());
            let Some(print) = unhex(own.as_encoded_bytes()).filter(|own| own.len() >= 20) else {
                let text = format!("\"{told}\" is not a proper fingerprint");
                return fails(self, text, OWN + 88);
            };
            let found = block.subkeys.iter().enumerate();
            let mut found = found.filter(|own| own.1.key.fingerprint == print);
            match found.next() {
                Some((at, _)) if state.subkeys[at].revoked.is_none() => wanted.push(at),
                _ => return fails(self, format!("subkey \"{told}\" not found"), OWN + 27),
            }
        }
        let wanted: Vec<_> = wanted
            .iter()
            .map(|at| block.subkeys[*at].key.fingerprint.clone())
            .collect();
        let whole = operands.len() == 2;
        let hash = self.set.cert_hash;
        let primary = self.private(&block, &block.primary);
        let done = primary.and_then(|own| {
            self.altered(&block.primary.fingerprint, |gpg, block| {
                let by = Owner { own: &*own, hash };
                let state = gpg.state(block);
                match whole {
                    true => ends(block, &by, &state, end),
                    false => subkey_ends(block, &by, &state, &wanted, end),
                }
            })
        });
        match done {
            Err(e) if e.code != crate::STOPPED => {
                self.con.error(format_args!("signing failed: {}", e.text));
                // What fails with a private key has the front of an agent's numbers.
                let code = if e.code < OWN {
                    2 * OWN + e.code
                } else {
                    e.code
                };
                self.con.status(format!("ERROR set_expire {code}"));
                Ok(())
            }
            own => own,
        }
    }

    /// Where a name stands on a key: a whole one, as it is written there.
    fn name_at(block: &Keyblock, name: &OsString) -> Option<usize> {
        let name = name.as_encoded_bytes();
        let mut users = block.users.iter();
        users.position(|own| own.is_name && own.name == name)
    }
    pub fn quick_add_name(&mut self, operands: &[OsString]) -> Result<()> {
        let [who, name] = operands else {
            return Err(self.usage("--quick-add-uid USER-ID NEW-USER-ID"));
        };
        let block = match self.mine(who) {
            Ok(own) => own,
            Err(_) => return Ok(()),
        };
        let name = name.as_encoded_bytes().trim_ascii();
        if name.is_empty() || name.iter().any(u8::is_ascii_control) {
            self.con.error("Invalid user ID");
            return Ok(());
        }
        if block
            .users
            .iter()
            .any(|own| own.is_name && own.name == name)
        {
            self.con.status("ERROR adduid 33554736");
            self.con.error("Such a user ID already exists on this key!");
            return Ok(());
        }
        let own = User {
            is_name: true,
            name: name.to_vec(),
            sigs: Vec::new(),
        };
        self.changed_by(&block, "adduid", "adding the user ID", |gpg, by, block| {
            gpg.add_user(block, by, own)
        })
    }
    /// A name or a picture more, of which the key says what it says of the first name.
    pub fn add_user(&self, block: &mut Keyblock, by: &dyn Holder, own: User) -> Result<()> {
        let mut own = own;
        let hash = self.set.cert_hash;
        let by = Owner { own: by, hash };
        let state = self.state(block);
        let old = state.main.and_then(|at| {
            let at = (at, state.users.get(at)?.own?);
            block.users.get(at.0)?.sigs.get(at.1)
        });
        let sig = match old {
            Some(old) => certify::another(block, &by, &own, old)?,
            None => {
                let end = state.primary.expires;
                let end = end.and_then(|own| {
                    u32::try_from(own.checked_sub(block.primary.created.into())?).ok()
                });
                let facts = certify::Facts {
                    usage: state.primary.usage,
                    expires: end,
                    likes: &self.likes()?,
                    server: None,
                };
                certify::name(block, &by, &own, generate::time(), &facts)?
            }
        };
        own.sigs.push(sig);
        block.users.push(own);
        Ok(())
    }
    /// Change a key with its private part, and tell what fails with the word for a script.
    fn changed_by(
        &mut self,
        block: &Keyblock,
        word: &str,
        what: &str,
        how: impl FnOnce(&Self, &dyn Holder, &mut Keyblock) -> Result<()>,
    ) -> Result<()> {
        self.checker().look(block, 0);
        let own = self.private(block, &block.primary);
        let done = own.and_then(|own| {
            self.altered(&block.primary.fingerprint, |gpg, block| {
                how(gpg, &*own, block)
            })
        });
        match done {
            Err(e) if e.code != crate::STOPPED => {
                self.con.error(format_args!("{what} failed: {}", e.text));
                self.con.status(format!("ERROR {word} {}", e.code));
                Ok(())
            }
            own => own,
        }
    }
    fn failed(&self, word: &str, what: &str, why: &str, code: u32) -> Result<()> {
        self.con.error(format_args!("{what} failed: {why}"));
        self.con.status(format!("ERROR {word} {}", OWN + code));
        Ok(())
    }
    pub fn quick_first_name(&mut self, operands: &[OsString]) -> Result<()> {
        let (word, what) = ("keyedit.primary", "setting the primary user ID");
        let [who, name] = operands else {
            return Err(self.usage("--quick-set-primary-uid USER-ID PRIMARY-USER-ID"));
        };
        let block = match self.mine(who) {
            Ok(own) => own,
            Err(e) => {
                self.con.status(format!("ERROR {word} {}", OWN + e.code));
                return Ok(());
            }
        };
        let state = self.state(&block);
        let at = Self::name_at(&block, name).filter(|at| state.users[*at].is_valid());
        if at.is_none() {
            return self.failed(word, what, "No user ID", 16);
        }
        let hash = self.set.cert_hash;
        let name = name.clone();
        self.changed_by(&block, word, what, |gpg, by, block| {
            let by = Owner { own: by, hash };
            let state = gpg.state(block);
            let at = Self::name_at(block, &name);
            names_again(block, &by, &state, |one, old| {
                let is_it = Some(one) == at;
                let is_first = matches!(
                    old.sub(bu_pgp::signature::sub::PRIMARY),
                    Some([1..=255, ..])
                );
                (is_it || is_first).then_some(Change::First(is_it))
            })
        })
    }
    pub fn quick_likes(&mut self, operands: &[OsString]) -> Result<()> {
        let word = "keyedit.updpref";
        let [who] = operands else {
            return Err(self.usage("--quick-update-pref USER-ID"));
        };
        let block = match self.mine(who) {
            Ok(own) => own,
            Err(e) => {
                self.con.status(format!("ERROR {word} {}", OWN + e.code));
                return Ok(());
            }
        };
        let likes = self.likes()?;
        let hash = self.set.cert_hash;
        self.changed_by(
            &block,
            word,
            "changing the preferences",
            |gpg, by, block| {
                let by = Owner { own: by, hash };
                let state = gpg.state(block);
                names_again(block, &by, &state, |_, _| Some(Change::Likes(&likes)))
            },
        )
    }
    pub fn quick_end_name(&mut self, operands: &[OsString]) -> Result<()> {
        let (word, what) = ("keyedit.revoke.uid", "revoking the user ID");
        let [who, name] = operands else {
            return Err(self.usage("--quick-revoke-uid USER-ID USER-ID-TO-REVOKE"));
        };
        let block = match self.mine(who) {
            Ok(own) => own,
            Err(e) => return self.failed(word, what, &e.text, e.code),
        };
        let state = self.state(&block);
        let Some(at) = Self::name_at(&block, name) else {
            return self.failed(word, what, "No user ID", 16);
        };
        if state.users[at].revoked.is_some() {
            let name = shown(name.as_encoded_bytes());
            self.con
                .log(format_args!("user ID \"{name}\" is already revoked"));
            return Ok(());
        }
        let others = state.users.iter().enumerate();
        if !others
            .into_iter()
            .any(|own| own.0 != at && own.1.is_valid())
        {
            self.con.error("cannot revoke the last valid user ID.");
            return self.failed(word, what, "Invalid user ID", 37);
        }
        let hash = self.set.cert_hash;
        let name = name.clone();
        self.changed_by(&block, word, what, |_, by, block| {
            let by = Owner { own: by, hash };
            let at = Self::name_at(block, &name);
            let at = at.ok_or_else(|| Failure::new("No user ID", OWN + 16))?;
            let sig = certify::end_name(block, &by, &block.users[at], (32, b""))?;
            block.users[at].sigs.insert(0, sig);
            Ok(())
        })?;
        self.checker().renew();
        Ok(())
    }

    pub fn change_passphrase(&mut self, operands: &[OsString]) -> Result<()> {
        let [name] = operands else {
            return Err(self.usage("--change-passphrase <user-id>"));
        };
        let found = self.who(name).ok();
        let found = found.and_then(|own| Some(self.rings.find(&own)?.0.clone()));
        let done = match found.filter(|own| self.has_private(own)) {
            Some(block) => {
                self.checker().look(&block, 0);
                self.with_new_passphrase(&block)
            }
            None => Err(crate::unlock::no_private()),
        };
        match done {
            Ok(()) => self.con.status("SUCCESS keyedit.passwd"),
            Err(e) if e.code == crate::STOPPED => return Err(e),
            Err(e) => {
                let name = shown(name.as_encoded_bytes());
                self.con.log(format_args!(
                    "error changing the passphrase for '{name}': {}",
                    e.text
                ));
                self.con.status(format!("ERROR keyedit.passwd {}", e.code));
            }
        }
        Ok(())
    }
    pub fn with_new_passphrase(&self, block: &Keyblock) -> Result<()> {
        if !self.set.dry_run && self.asks_agent() {
            let keys: Vec<_> = block.keys().filter(|own| self.has(own)).collect();
            return self.new_passphrases(block, &keys);
        }
        // All of them are open before anything is written, so that no two passphrases are left
        // where one was asked for.
        let mut all = Vec::new();
        for key in block.keys() {
            if self.store.has(key) {
                let kept = self.store.read(key)?;
                let kept = kept.ok_or_else(crate::unlock::no_private)?;
                all.push((self.unlocked_form(block, key, kept.form)?.0, kept.print));
            }
        }
        let name = shown(&block.name(&self.state(block)));
        let word = self.word_for(&format!("the key \"{name}\""))?;
        if self.set.dry_run {
            return Ok(());
        }
        let raw = all.iter().map(|own| store::guarded(&own.0, &word));
        let raw: Vec<_> = raw.collect::<Result<_>>()?;
        let new = all.iter().zip(&raw);
        let new = new.map(|((own, print), raw)| (&own.key, &print[..], &raw[..]));
        let new: Vec<_> = new.collect();
        self.store.change(&new).map_err(|(e, changed)| {
            // Of one that somebody else changed, nobody knows it.
            let is_known = e.code != 70;
            for (at, (own, _)) in all.iter().enumerate().filter(|_| is_known) {
                let word = if at < changed { "new" } else { "old" };
                let id = own.key.long_id();
                self.con
                    .error(format_args!("key {id} has the {word} passphrase"));
            }
            e
        })
    }

    pub fn revocation_of(&mut self, operands: &[OsString]) -> Result<()> {
        let [name] = operands else {
            return Err(self.usage("--generate-revocation user-id"));
        };
        if self.con.batch.get() {
            self.con.error("can't do this in batch mode");
            return Ok(());
        }
        let told = shown(name.as_encoded_bytes());
        let found = self.who(name).ok();
        let found = found.and_then(|own| Some(self.rings.find(&own)?.0.clone()));
        let Some(block) = found else {
            self.con
                .error(format_args!("secret key \"{told}\" not found"));
            return Ok(());
        };
        if !self.has(&block.primary) {
            let text = format!("secret key \"{told}\" not found: No secret key");
            self.con.error(text);
            return Ok(());
        }
        let state = self.checker().look(&block, 0);
        let own = &block.primary;
        self.person(format!(
            "\nsec  {}/{} {} {}\n",
            own.kind(),
            own.long_id(),
            day(own.created.into()),
            shown(&block.name(&state))
        ));
        let text = "Make a certificate that takes this key back?";
        if !self.agrees("gen_revoke.okay", text)? {
            return Ok(());
        }
        let Some((reason, text)) = self.why_back("key")? else {
            return Ok(());
        };
        let armored = self.set.armor == Some(true);
        if !armored {
            self.person("ASCII armored output forced.");
        }
        let done = self.private(&block, &block.primary).and_then(|own| {
            let by = Owner {
                own: &*own,
                hash: self.set.cert_hash,
            };
            let sig = certify::end(&block.primary, &by, reason, text.as_bytes())?;
            let mut to = self.output(None)?;
            to.write_all(&self.revocation_text(&sig.body))?;
            Ok(to.finish()?)
        });
        match done {
            Ok(()) => self.person(WARNING),
            Err(e) if e.code == crate::STOPPED => return Err(e),
            Err(e) => {
                let text = format!("no revocation certificate was made: {}", e.text);
                self.con.error(text);
            }
        }
        Ok(())
    }
    /// A certificate by which one's own key takes the key of somebody else back, who allowed it.
    pub fn revocation_for(&mut self, operands: &[OsString]) -> Result<()> {
        let [name] = operands else {
            return Err(self.usage("--generate-designated-revocation user-id"));
        };
        if self.con.batch.get() {
            self.con.error("can't do this in batch mode");
            return Ok(());
        }
        let told = shown(name.as_encoded_bytes());
        let found = self.who(name).ok();
        let found = found.and_then(|own| Some(self.rings.find(&own)?.0.clone()));
        let Some(block) = found else {
            self.con
                .error(format_args!("key \"{told}\" not found: No public key"));
            return Ok(());
        };
        let state = self.state(&block);
        let mut any = false;
        for (print, secret) in &state.revokers {
            let by = self.rings.find(&Who::Id(print.clone()));
            let by = by.map(|own| own.0.clone());
            let Some(by) = by.filter(|own| self.has(&own.primary)) else {
                continue;
            };
            any = true;
            let line = |word: &str, own: &Keyblock| {
                let (key, name) = (&own.primary, own.name(&self.state(own)));
                format!(
                    "{word}  {}/{} {} {}",
                    key.kind(),
                    key.long_id(),
                    day(key.created.into()),
                    shown(&name)
                )
            };
            self.person(format_args!("\n{}", line("pub", &block)));
            self.person(format_args!("\nYour key that takes it back:\n\n{}\n", line("sec", &by)));
            if *secret {
                self.person("That this key may do so is a secret, which the certificate tells.");
            }
            let text = "Make a certificate that takes the first key back?";
            if !self.agrees("gen_desig_revoke.okay", text)? {
                continue;
            }
            let Some((reason, text)) = self.why_back("key")? else {
                continue;
            };
            let done = self.private(&by, &by.primary).and_then(|own| {
                let by = Owner {
                    own: &*own,
                    hash: self.set.cert_hash,
                };
                let sig = certify::end(&block.primary, &by, reason, text.as_bytes())?;
                let mut own = Keyblock::new(block.primary.clone());
                own.direct.push(sig);
                // The word that allows it goes along, for whoever does not know it.
                let allows = block.direct.iter().filter(|one| {
                    let mut subs = one.subs();
                    one.class == 0x1f
                        && block.is_own(one)
                        && subs.any(|own| {
                            own.kind == sub::REVOKER && own.body.ends_with(print)
                        })
                });
                own.direct.extend(allows.cloned());
                let main = state.main.or((!block.users.is_empty()).then_some(0));
                if let Some(at) = main {
                    let mut user = block.users[at].clone();
                    user.sigs.retain(|one| block.is_own(one));
                    own.users.push(user);
                }
                let mut raw = Vec::new();
                own.write(&mut raw);
                let note = "Comment: This takes a key back, in the name of its owner";
                let mut to = self.output(None)?;
                to.write_all(&self.armored_key(&raw, note))?;
                Ok(to.finish()?)
            });
            match done {
                Ok(()) => self.person("The revocation certificate is made."),
                Err(e) if e.code == crate::STOPPED => return Err(e),
                Err(e) => {
                    let text = format!("no revocation certificate was made: {}", e.text);
                    self.con.error(text);
                }
            }
            return Ok(());
        }
        if !any {
            self.con
                .error(format_args!("no revocation keys found for \"{told}\""));
        }
        Ok(())
    }
    /// Why something is taken back: the number of the reason in the packet, and a text.
    pub fn why_back(&self, what: &str) -> Result<Option<(u8, String)>> {
        loop {
            self.person(format_args!("\nWhy is the {what} taken back?\n"));
            self.person(match what {
                "key" => REASONS,
                _ => FEWER,
            });
            let (code, told) = loop {
                let own = self.ask("GET_LINE", "ask_revocation_reason.code", "Your choice? ")?;
                let Some(own) = own else { return Ok(None) };
                match own.as_encoded_bytes() {
                    b"0" => break (0, "no reason given"),
                    b"4" if what == "name" => break (32, "the name is not right any more"),
                    b"1" | b"2" | b"3" | b"4" if what != "key" => {
                        self.person("There is no such choice.");
                    }
                    b"1" => break (2, "somebody else may have the key"),
                    b"2" => break (1, "there is a new key in its place"),
                    b"3" => break (3, "the key is not used any more"),
                    b"q" | b"Q" => return Ok(None),
                    _ => self.person("There is no such choice."),
                }
            };
            self.person("More words about it, if you like, up to an empty line:");
            let mut lines: Vec<String> = Vec::new();
            loop {
                let own = self.ask("GET_LINE", "ask_revocation_reason.text", "> ")?;
                match own.map(|own| own.to_string_lossy().into_owned()) {
                    None => break,
                    Some(own) if own.is_empty() => break,
                    Some(own) => lines.push(own),
                }
            }
            let text = lines.join("\n");
            self.person(format!("Reason: {told}"));
            self.person(match &text[..] {
                "" => "(no more words about it)",
                own => own,
            });
            if self.agrees("ask_revocation_reason.okay", "Is this right?")? {
                return Ok(Some((code, text)));
            }
            if self.set.commands.is_some() && self.answers.borrow().is_none() {
                return Ok(None);
            }
        }
    }
}
/// Make the signatures over the names again that say what the key is, where `how` has a change.
pub fn names_again<'a>(
    block: &mut Keyblock,
    by: &Owner<'_>,
    state: &State,
    how: impl Fn(usize, &bu_pgp::signature::Signature) -> Option<Change<'a>>,
) -> Result<()> {
    for at in 0..block.users.len() {
        let Some(own) = state.users.get(at).filter(|own| own.is_valid()) else {
            continue;
        };
        let Some(place) = own.own else { continue };
        let Some(old) = block.users[at].sigs.get(place) else {
            continue;
        };
        if let Some(change) = how(at, old) {
            let new = certify::name_again(block, by, &block.users[at], old, change)?;
            block.users[at].sigs[place] = new;
        }
    }
    Ok(())
}
/// The seconds after its time at which a key ends.
fn after(created: u32, end: Option<u32>) -> Result<Option<u32>> {
    let wrong = || Failure::new("Invalid value", OWN + 55);
    let left = |own: u32| own.checked_sub(created).filter(|own| *own > 0);
    end.map(|own| left(own).ok_or_else(wrong)).transpose()
}
/// Another end for a key, which stands in the signatures over its names, and in those over itself.
pub fn ends(block: &mut Keyblock, by: &Owner<'_>, state: &State, end: Option<u32>) -> Result<()> {
    let change = Change::Ends(after(block.primary.created, end)?);
    names_again(block, by, state, |_, _| Some(change))?;
    for at in 0..block.direct.len() {
        let old = &block.direct[at];
        if old.class == 0x1f && block.is_own(old) && old.key_expires().is_some() {
            block.direct[at] = certify::key_again(block, by, old, change)?;
        }
    }
    Ok(())
}
pub fn subkey_ends(
    block: &mut Keyblock,
    by: &Owner<'_>,
    state: &State,
    wanted: &[Vec<u8>],
    end: Option<u32>,
) -> Result<()> {
    for at in 0..block.subkeys.len() {
        let own = &block.subkeys[at];
        if !wanted.contains(&own.key.fingerprint) {
            continue;
        }
        let change = Change::Ends(after(own.key.created, end)?);
        let place = state.subkeys.get(at).and_then(|own| own.own);
        let Some(place) = place.filter(|at| *at < own.sigs.len()) else {
            continue;
        };
        let new = certify::subkey_again(block, by, own, &own.sigs[place], change, None)?;
        block.subkeys[at].sigs[place] = new;
    }
    Ok(())
}

const REASONS: &str = "\
  0  no reason
  1  somebody else may have the private key
  2  there is a new key in its place
  3  the key is not used any more
  q  do not take it back
";
const FEWER: &str = "\
  0  no reason
  4  the name is not right any more, which is for names alone
  q  do not take it back
";
const WARNING: &str = "The revocation certificate is made.

Keep it where nobody else finds it: whoever has it can take your key back. A copy on paper
outlives a broken disk.";
