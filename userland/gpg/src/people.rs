//! Who a message is for: the keys that the options name, which of their subkeys take the message,
//! and what all of them can read.
use crate::{
    options::{packing_name, Settings, To},
    servers::address,
    Gpg,
};
use bu_pgp::{
    algorithm,
    cipher::Cipher,
    files,
    key::PublicKey,
    keyblock::{Keyblock, State, ENCRYPTS, SHARES},
    packet::Packets,
    ring::{Blocks, Found, Who},
    say::{day, hex, shown, Console, Failure, Result},
    signature::mailbox,
    trust::{level, Model},
};
use std::ffi::{OsStr, OsString};

/// The preferences in the signature of an owner.
const CIPHERS: u8 = 11;
const HASHES: u8 = 21;
const PACKINGS: u8 = 22;

/// The front of the numbers that the program itself gives a failure.
const OWN: u32 = 2 << 24;

/// One of those that a message is for.
pub struct Person {
    pub key: PublicKey,
    pub name: Vec<u8>,
    pub hidden: bool,
    /// The lists of what its owner likes, without what everybody has to know.
    ciphers: Vec<u8>,
    packings: Vec<u8>,
    pub hashes: Vec<u8>,
}
/// How a key fits what it is wanted for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fit {
    /// With this part of it.
    Good(usize),
    Unsuitable,
    /// It is expired or revoked, or its owner did not sign it.
    Gone,
}
fn no_key() -> Failure {
    Failure::new("No public key", 9)
}
fn unusable() -> Failure {
    Failure::new("Unusable public key", 53)
}
/// The one that comes first in the lists of all, where the last ones are known to everybody. Of two
/// that are liked the same, the one with the lower number is taken.
pub fn first_of_all<'a>(
    lists: impl Iterator<Item = &'a [u8]> + Clone,
    known: &[u8],
    here: impl Fn(u8) -> bool,
) -> Option<u8> {
    let place = |list: &[u8], one: u8| {
        let mut all = list
            .iter()
            .chain(known.iter().filter(|b| !list.contains(b)));
        all.position(|own| *own == one)
    };
    let rank = |one: u8| {
        let places = lists.clone().map(|own| place(own, one));
        Some((places.sum::<Option<usize>>()?, one))
    };
    let own = (0..=110).filter(|own| here(*own)).filter_map(rank).min();
    own.map(|own| own.1)
}

impl Gpg {
    /// Whether a key can be used for something, and which part of it is the one: the newest subkey
    /// that does it, or else the primary key.
    pub fn fit(&self, block: &Keyblock, state: &State, usage: u8, exactly: Option<usize>) -> Fit {
        self.fit_of(block, state, usage, exactly, &|_| true)
    }
    /// The same among those parts that are `here`.
    pub fn fit_of(
        &self,
        block: &Keyblock,
        state: &State,
        usage: u8,
        exactly: Option<usize>,
        here: &dyn Fn(&PublicKey) -> bool,
    ) -> Fit {
        let now = self.rules.now;
        let parts = std::iter::once(&state.primary).chain(&state.subkeys);
        let all: Vec<_> = block.keys().zip(parts).collect();
        let is_there = |at: usize| {
            let (key, own) = all[at];
            let made = u64::from(key.created) <= now || self.rules.any_time;
            own.valid && own.revoked.is_none() && !own.is_expired(now) && made
        };
        if !is_there(0) {
            return Fit::Gone;
        }
        let does = |at: usize| {
            all[at].1.usage & usage != 0 && algorithm::usage(all[at].0.algorithm) & usage != 0
        };
        if let Some(at) = exactly {
            return match () {
                () if !is_there(at) => Fit::Gone,
                () if !does(at) => Fit::Unsuitable,
                () if here(all[at].0) => Fit::Good(at),
                () => Fit::Gone,
            };
        }
        let does = |at: usize| does(at) && here(all[at].0);
        let fits = (1..all.len()).filter(|at| does(*at) && is_there(*at));
        let newest = fits.max_by_key(|at| (all[*at].0.created, *at));
        match newest.or(does(0).then_some(0)) {
            Some(at) => Fit::Good(at),
            None => Fit::Unsuitable,
        }
    }
    /// What the owners say of a key, without a word about it.
    pub fn state_of(&self, block: &Keyblock) -> State {
        let find = |own: &[u8]| self.rings.key(own);
        block.state(&self.rules, &find, &Console::silent())
    }
    /// The key that a name stands for, and the part of it that encrypts. `asked` is false for one
    /// that is always added.
    pub fn found(&self, name: &OsStr, asked: bool) -> Result<(&Keyblock, usize)> {
        let raw = name.as_encoded_bytes();
        if raw.is_empty() {
            return Err(Failure::new("Invalid user ID", OWN + 37));
        }
        let who = Who::read(raw)?;
        let bare = matches!(who, Who::Part(_)) && !raw.contains(&b'<') && mailbox(raw).is_some();
        let is_mail = bare || matches!(who, Who::Mail(_));
        let named = !matches!(who, Who::Id(_) | Who::Exactly(_) | Who::Grip(_));
        let checker = self.checker();
        let mut best: Option<(&Keyblock, usize, (u8, u32))> = None;
        let mut why = no_key();
        // A script hears of a key each time that others look at it, so this does as well.
        let twice = asked && named;
        for block in self.rings.keys() {
            let Some(at) = who.fits(block) else { continue };
            let state = self.state_of(block);
            let exactly = matches!(who, Who::Exactly(_)).then_some(at);
            let fit = self.fit(block, &state, ENCRYPTS, exactly);
            if twice {
                checker.look(block, 0);
            }
            match fit {
                Fit::Good(at) => {
                    checker.look(block, 0);
                    // Of the keys with an address, the one that can be believed most, and then the
                    // newest one. Another name stands for the first one that will do.
                    if !(is_mail && twice) {
                        return Ok((block, at));
                    }
                    let level = self.trust.borrow().key(block, &state);
                    let rank = (level, block.primary.created);
                    if best.as_ref().is_none_or(|own| own.2 < rank) {
                        best = Some((block, at, rank));
                    }
                }
                Fit::Unsuitable => {
                    checker.look(block, if exactly.is_some() { 1 } else { 3 });
                    why = unusable();
                }
                Fit::Gone if twice => {}
                Fit::Gone => drop(checker.look(block, 3)),
            }
        }
        let (block, at, _) = best.ok_or(why)?;
        if bare {
            checker.look(block, 0);
        }
        Ok((block, at))
    }
    /// The same for somebody whom a person names, whose key others may have.
    fn found_or_asked(&mut self, name: &OsStr) -> Result<(Keyblock, usize)> {
        let why = match self.found(name, true) {
            Ok((block, at)) => return Ok((block.clone(), at)),
            Err(e) => e,
        };
        let Some(mail) = address(name.as_encoded_bytes()) else {
            return Err(why);
        };
        let taken = |gpg: &mut Self, print: &[u8]| {
            let own = OsString::from(hex(print));
            let (block, at) = gpg.found(&own, false)?;
            Ok((block.clone(), at))
        };
        self.fetched(&shown(name.as_encoded_bytes()), &mail, taken)
            .unwrap_or(Err(why))
    }
    /// Whether a key belongs to its name, as far as anybody knows, or a person takes it
    /// nevertheless.
    fn believes(&self, block: &Keyblock, at: usize, again: bool) -> Result<bool> {
        let con = &self.con;
        let state = self.state_of(block);
        let own = self.trust.borrow().key(block, &state);
        if self.trust.borrow().model == Model::Always {
            con.verbose("No trust check due to '--trust-model always' option");
            return Ok(true);
        }
        match own {
            level::ULTIMATE => con.verbose("This key belongs to us"),
            level::FULL => con.verbose("This key probably belongs to the named user"),
            level::MARGINAL => {
                let id = block.keys().nth(at).unwrap_or(&block.primary).long_id();
                con.info(format_args!(
                    "{id}: There is limited assurance this key belongs to the named user"
                ));
            }
            _ => {
                let key = block.keys().nth(at).unwrap_or(&block.primary);
                let id = key.long_id();
                con.log(format_args!(
                    "{id}: There is no assurance this key belongs to the named user"
                ));
                if con.batch.get() {
                    return Ok(false);
                }
                if again {
                    self.checker().look(block, 0);
                }
                let name = block.name(&state);
                con.status_of(format!("USERID_HINT {id}"), &name);
                self.person(format_args!(
                    "\n{}/{id} {} {}",
                    key.kind(),
                    day(key.created.into()),
                    shown(&name)
                ));
                let print = bu_pgp::keyblock::grouped(&block.primary.fingerprint);
                self.person(format_args!(" Primary key fingerprint: {print}"));
                if at > 0 {
                    let print = bu_pgp::keyblock::grouped(&key.fingerprint);
                    self.person(format_args!("      Subkey fingerprint: {print}"));
                }
                self.person("\nNobody whom you trust says that this key belongs to that name.\n");
                return self.agrees("untrusted_key.override", "Use this key anyway?");
            }
        }
        Ok(true)
    }
    /// Whoever gets a message for this part of a key: its owner, and behind that those whom the
    /// owner lets read along.
    fn person_of(&self, block: &Keyblock, at: usize, hidden: bool) -> Vec<Person> {
        let state = self.state_of(block);
        let main = state.main.and_then(|at| {
            let own = state.users.get(at)?.own?;
            block.users.get(at)?.sigs.get(own)
        });
        let direct = state.primary.own.and_then(|own| block.direct.get(own));
        let list = |kind: u8| {
            let own = main.or(direct).and_then(|own| own.sub(kind));
            own.unwrap_or_default().to_vec()
        };
        let now = self.rules.now;
        let shares = (1..).zip(&state.subkeys).filter(|(one, own)| {
            let is_good = own.valid && own.revoked.is_none() && !own.is_expired(now);
            *one != at && own.usage & SHARES != 0 && is_good
        });
        let all = std::iter::once(at).chain(shares.map(|own| own.0));
        let all = all.filter_map(|at| block.keys().nth(at));
        let all = all.map(|key| Person {
            key: key.clone(),
            name: block.name(&state),
            hidden,
            ciphers: list(CIPHERS),
            packings: list(PACKINGS),
            hashes: list(HASHES),
        });
        all.collect()
    }
    /// The first key in a file.
    fn in_file(&self, name: &OsStr) -> Result<Keyblock> {
        let from = files::input(name, self.set.special).map_err(|e| {
            let name = shown(name.as_encoded_bytes());
            self.con
                .log(format_args!("can't open '{name}': {}", e.text));
            Failure::new("No public key", OWN + 9)
        })?;
        let mut all = Blocks::new(Packets::new(from, true));
        loop {
            let next = all.next();
            all.notes()
                .take()
                .into_iter()
                .for_each(|own| own.tell(&self.con));
            match next? {
                Some(Found::Key(own, _)) => return Ok(own),
                Some(_) => {}
                None => return Err(Failure::new("No public key", OWN + 9)),
            }
        }
    }
    /// The names of a group, or the one that is no group.
    fn members(&self, name: &OsStr) -> Vec<OsString> {
        let is_it = |own: &&(String, Vec<OsString>)| name.eq_ignore_ascii_case(&own.0);
        let all = self.set.groups.iter().filter(is_it);
        let all: Vec<_> = all.flat_map(|own| own.1.iter().cloned()).collect();
        match all.is_empty() {
            true => vec![name.to_owned()],
            false => all,
        }
    }
    /// The key that is one's own where nobody says which: the last of those that the options
    /// name, with its name, or the first one with a private part.
    pub fn own_key(&self) -> Option<(&Keyblock, Option<&OsStr>)> {
        let checker = self.checker();
        let good = |own: &Keyblock| {
            let state = self.state_of(own);
            self.fit(own, &state, bu_pgp::keyblock::ALL, None) != Fit::Gone
        };
        for name in self.set.own_keys.iter().rev() {
            let Ok(who) = Who::read(name.as_encoded_bytes()) else {
                continue;
            };
            let told = shown(name.as_encoded_bytes());
            let all = || self.rings.keys().filter(|own| who.fits(own).is_some());
            let Some(first) = all().next() else {
                continue;
            };
            if let Some(block) = all().find(|own| self.has_private(own) && good(own)) {
                self.con.info(format_args!(
                    "using \"{told}\" as default secret key for signing"
                ));
                checker.look(block, 0);
                return Some((block, Some(name)));
            }
            if !self.has_private(first) {
                self.con.log(format_args!(
                    "Warning: not using '{told}' as default key: No secret key"
                ));
            }
        }
        if !self.set.own_keys.is_empty() {
            self.con
                .info("all values passed to '--default-key' ignored");
        }
        for block in self.rings.keys().filter(|own| self.has_private(own)) {
            checker.look(block, 0);
            if good(block) {
                return Some((block, None));
            }
        }
        None
    }
    /// The same for a message to oneself.
    fn own_print(&self) -> Option<OsString> {
        let (block, name) = self.own_key()?;
        if name.is_none() {
            self.checker().look(block, 0);
        }
        Some(block.primary.hex().into())
    }
    /// All that a message is for, in the order in which it names them.
    pub fn people(&mut self) -> Result<Vec<Person>> {
        let desk = self.desk.clone();
        let con = &desk.con;
        self.need_trust()?;
        self.checker().renew();
        let set: &Settings = &desk.set;
        let mut all: Vec<Person> = Vec::new();
        let is_there = |all: &[Person], key: &PublicKey| {
            all.iter().any(|own| own.key.fingerprint == key.fingerprint)
        };
        let add = |all: &mut Vec<Person>, name: &str, own: Vec<Person>| {
            for (at, own) in own.into_iter().enumerate() {
                match is_there(all, &own.key) {
                    true if at > 0 => {}
                    true => con.info(format_args!("{name}: skipped: public key already present")),
                    false => all.push(own),
                }
            }
        };
        // What is no good is told to a script as well: how, and whom it is about.
        let fails = |name: &OsStr, e: Failure, code: u8| {
            let raw = name.as_encoded_bytes();
            con.log(format_args!("{}: skipped: {}", shown(raw), e.text));
            con.status_of(format!("INV_RECP {code}"), raw);
            Err(e)
        };
        let is_empty = |e: &Failure| e.code == OWN + 37;
        let why = |e: &Failure| match e.code {
            37 => 14,
            9 => 1,
            _ => 0,
        };
        let mut always: Vec<(OsString, bool)> = Vec::new();
        if !set.no_always_to {
            always.extend(set.always_to.iter().cloned());
            if set.to_own_key {
                always.extend(self.own_print().map(|own| (own, false)));
            }
        }
        for (name, hidden) in always.iter().rev() {
            let (block, at) = match self.found(name, false) {
                Ok(own) => own,
                Err(e) if is_empty(&e) => return Err(e),
                Err(e) => return fails(name, e, 0),
            };
            let told = shown(name.as_encoded_bytes());
            add(&mut all, &told, self.person_of(block, at, *hidden));
        }
        let mut wanted: Vec<(OsString, bool, bool)> = Vec::new();
        for To { name, file, hidden } in set.to.iter().rev() {
            let names = if *file {
                vec![name.clone()]
            } else {
                self.members(name)
            };
            wanted.extend(names.into_iter().map(|own| (own, *file, *hidden)));
        }
        let mut asked = !wanted.is_empty();
        if wanted.is_empty() {
            if let Some(own) = &set.usual_to {
                wanted.push((own.clone(), false, false));
            } else if set.to_self {
                wanted.extend(self.own_print().map(|own| (own, false, false)));
            }
            asked = false;
        }
        if wanted.is_empty() && !con.batch.get() {
            self.asked_people(&mut all)?;
        } else if wanted.is_empty() {
            // Those that are always added are nobody to write to.
            all.clear();
        }
        for (name, file, hidden) in &wanted {
            let told = shown(name.as_encoded_bytes());
            if *file {
                let block = match self.in_file(name) {
                    Ok(own) => own,
                    Err(e) => {
                        let code = u8::from(e.code == OWN + 9);
                        return fails(name, e, code);
                    }
                };
                let state = self.state_of(&block);
                let fit = self.fit(&block, &state, ENCRYPTS, None);
                let answer = if fit == Fit::Unsuitable { 3 } else { 0 };
                self.checker().look(&block, answer);
                let Fit::Good(at) = fit else {
                    return fails(name, Failure::new(unusable().text, OWN + 53), 0);
                };
                add(&mut all, &told, self.person_of(&block, at, *hidden));
                continue;
            }
            let found = match asked {
                true => self.found_or_asked(name),
                false => self.found(name, false).map(|own| (own.0.clone(), own.1)),
            };
            let (block, at) = match found {
                Ok(own) => own,
                Err(e) if is_empty(&e) => return Err(e),
                Err(e) => {
                    let code = why(&e);
                    return fails(name, e, code);
                }
            };
            // Whoever set a key for this knows whose it is.
            if asked && !self.believes(&block, at, true)? {
                con.status_of("INV_RECP 10", name.as_encoded_bytes());
                return Err(unusable());
            }
            add(&mut all, &told, self.person_of(&block, at, *hidden));
        }
        if all.is_empty() {
            con.log("no valid addressees");
            con.status("NO_RECP 0");
            return Err(Failure::new("No user ID", 16));
        }
        all.reverse();
        if set.hides {
            all.iter_mut().for_each(|own| own.hidden = true);
        }
        Ok(all)
    }
    /// Those whom a person names one after the other.
    fn asked_people(&mut self, all: &mut Vec<Person>) -> Result<()> {
        self.person("Nobody was named for this message (with -r).");
        let before = all.len();
        loop {
            for own in &all[before..] {
                let (kind, id, name) = (own.key.kind(), own.key.long_id(), shown(&own.name));
                self.person(format_args!("  for {kind}/{id} \"{name}\""));
            }
            let text = "\nWho may read it? An empty line ends the list: ";
            let own = self.ask("GET_LINE", "pklist.user_id.enter", text)?;
            let Some(own) = own.filter(|own| !own.is_empty()) else {
                if all.len() == before {
                    all.clear();
                }
                return Ok(());
            };
            for name in self.members(&own) {
                let (block, at) = match self.found_or_asked(&name) {
                    Ok(own) => own,
                    Err(e) => {
                        self.person(format_args!("There is no such key: {}.", e.text));
                        continue;
                    }
                };
                let own = self.person_of(&block, at, false);
                let has = |own: &Person| {
                    let print = &own.key.fingerprint;
                    all.iter().any(|one| one.key.fingerprint == *print)
                };
                if own.first().is_some_and(has) {
                    self.con.log("skipped: public key already set");
                    continue;
                }
                if self.believes(&block, at, false)? {
                    // The last one that is named comes first.
                    let new: Vec<_> = own.into_iter().filter(|own| !has(own)).collect();
                    all.extend(new);
                }
            }
        }
    }
    /// The cipher that all of them can read.
    pub fn shared_cipher(&self, all: &[Person]) -> Result<Cipher> {
        let lists = all.iter().map(|own| &own.ciphers[..]);
        // Everybody has to know this one.
        let known = [Cipher::AES.0];
        if let Some(own) = self.set.cipher {
            if first_of_all(lists, &known, |one| one == own.0).is_none() {
                self.con.log(format_args!(
                    "WARNING: forcing symmetric cipher {} ({}) violates recipient preferences",
                    own.name(),
                    own.0
                ));
            }
            return self.allowed(own);
        }
        let old = self.set.allows_old;
        let here = |own: u8| Cipher(own).key().is_some() && (old || !Cipher(own).is_old());
        let liked = |own: &&Cipher| {
            let one = |one: u8| one == own.0 && here(one);
            first_of_all(lists.clone(), &known, one).is_some()
        };
        if let Some(own) = self.set.ciphers.iter().find(liked) {
            return Ok(*own);
        }
        let own = first_of_all(lists.clone(), &known, here);
        Ok(own.map_or(Cipher::AES, Cipher))
    }
    /// How the data for them are compressed, where nobody said it.
    pub fn shared_packing(&self, all: &[Person]) -> u8 {
        let lists = all.iter().map(|own| &own.packings[..]);
        if let Some(own) = self.set.packing {
            if first_of_all(lists, &[0], |one| one == own).is_none() {
                self.con.log(format_args!(
                    "WARNING: forcing compression algorithm {} ({own}) violates recipient preferences",
                    packing_name(own)
                ));
            }
            return own;
        }
        let liked = |own: &&u8| first_of_all(lists.clone(), &[], |one| one == **own).is_some();
        if let Some(own) = self.set.packings.iter().find(liked) {
            return *own;
        }
        first_of_all(lists.clone(), &[0], |own| own <= 3).unwrap_or(0)
    }
}

#[test]
fn all_can_read_what_is_chosen() {
    let choice = |lists: &[&[u8]]| first_of_all(lists.iter().copied(), &[7], |_| true).unwrap();
    // What Debian's program chose for such lists.
    for (lists, want) in [
        (&[&[7, 9][..]][..], 7),
        (&[&[8, 9, 7]], 8),
        (&[&[]], 7),
        (&[&[7, 9], &[9, 7]], 7),
        (&[&[9, 7], &[8, 9, 7]], 9),
        (&[&[7, 9], &[9, 7], &[8, 9, 7]], 9),
        (&[&[13, 11], &[]], 7),
        (&[&[9], &[7, 9]], 7),
        (&[&[13, 11], &[7, 9, 10, 2]], 7),
    ] {
        assert_eq!(choice(lists), want, "{lists:?}");
    }
}
