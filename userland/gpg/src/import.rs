//! --import and --show-keys: keys from files, checked before they are put into a keyring.
use crate::{
    export::{clean, is_local},
    filter::{of_sig, of_user, Filter},
    Gpg,
};
use bu_pgp::{
    algorithm, files,
    keyblock::{Keyblock, Part, Subkey, User, Verdict, Why},
    packet::Packets,
    ring::{Blocks, Entry, Found, Lock, Stored},
    say::{quoted, shown, Console, Failure, Result},
    signature::Signature,
};
use std::{ffi::OsString, os::unix::ffi::OsStrExt};

/// What became of all the keys.
#[derive(Default)]
struct Count {
    all: usize,
    nameless: usize,
    new: usize,
    same: usize,
    names: usize,
    subkeys: usize,
    sigs: usize,
    revocations: usize,
    private: usize,
    skipped: usize,
    old: usize,
}
/// What a key brings that was not there.
#[derive(Default)]
struct News {
    names: usize,
    subkeys: usize,
    sigs: usize,
    revocations: usize,
}
/// How often there is something, in words.
fn times(count: usize, one: &str) -> String {
    let end = match one.strip_suffix("y") {
        _ if count == 1 => one.to_owned(),
        Some(own) if !one.ends_with("key") => format!("{own}ies"),
        _ => format!("{one}s"),
    };
    format!("{count} {end}")
}
/// Put the signatures that are not there yet to the others.
fn joined(old: &mut Vec<Signature>, new: Vec<Signature>, news: &mut News) {
    for sig in new {
        if !old.iter().any(|own| own.body == sig.body) {
            match sig.class {
                0x20 => news.revocations += 1,
                _ => news.sigs += 1,
            }
            old.push(sig);
        }
    }
}
/// Put what a key has of its own to what is known of it.
fn merged(old: &mut Keyblock, new: Keyblock) -> News {
    let mut news = News::default();
    joined(&mut old.direct, new.direct, &mut news);
    for user in new.users {
        let same = |own: &&mut User| own.is_name == user.is_name && own.name == user.name;
        match old.users.iter_mut().find(same) {
            Some(own) => joined(&mut own.sigs, user.sigs, &mut news),
            None => {
                news.names += 1;
                news.sigs += user.sigs.len();
                old.users.push(user);
            }
        }
    }
    for subkey in new.subkeys {
        let same = |own: &&mut Subkey| own.key.fingerprint == subkey.key.fingerprint;
        match old.subkeys.iter_mut().find(same) {
            Some(own) => joined(&mut own.sigs, subkey.sigs, &mut news),
            None => {
                news.subkeys += 1;
                news.sigs += subkey.sigs.len();
                old.subkeys.push(subkey);
            }
        }
    }
    news
}

impl Gpg {
    pub fn import(&mut self, operands: &[OsString]) -> Result<()> {
        self.set.imports.only_show |= self.set.command == "show-keys";
        let filters = Filter::read(&self.set.import_filters, ["keep-uid", "drop-sig"]);
        let filters = filters.map_err(|e| self.dies(e.text))?;
        let hyphen = [OsString::from("-")];
        let names = if operands.is_empty() {
            &hyphen
        } else {
            operands
        };
        let mut count = Count::default();
        // Keys that only pass through.
        let mut through = Vec::new();
        for name in names {
            let from = match files::input(name, self.set.special) {
                Ok(own) => own,
                Err(e) => {
                    let name = shown(name.as_bytes());
                    self.con
                        .error(format_args!("can't open '{name}': {}", e.text));
                    continue;
                }
            };
            if let Err(e) = self.file(from, &filters, &mut count, &mut through) {
                if e.code == crate::STOPPED {
                    return Err(e);
                }
                let name = if name == "-" {
                    "[stdin]".into()
                } else {
                    shown(name.as_bytes())
                };
                self.con
                    .error(format_args!("import from '{name}' failed: {}", e.text));
            }
        }
        if self.set.imports.only_show {
            return Ok(());
        }
        if self.set.imports.export {
            self.con
                .info(format_args!("Total number processed: {}", count.all));
            return self.write_out(through);
        }
        self.totals(&count);
        let renews = !self.set.imports.fast && self.set.checks_trust && !self.set.dry_run;
        let mut trust = self.trust.borrow_mut();
        if renews && trust.is_there && trust.is_stale(self.rules.now) {
            trust.check(&self.rings, &self.rules, &self.con)?;
        }
        Ok(())
    }
    fn totals(&self, count: &Count) {
        let con = &self.con;
        con.info(format_args!("Total number processed: {}", count.all));
        let rows = [
            ("skipped PGP-2 keys", count.old),
            ("skipped new keys", count.skipped),
            ("w/o user IDs", count.nameless),
            ("imported", count.new),
            ("unchanged", count.same),
            ("new user IDs", count.names),
            ("new subkeys", count.subkeys),
            ("new signatures", count.sigs),
            ("new key revocations", count.revocations),
            ("secret keys read", count.private),
        ];
        for (label, own) in rows.iter().filter(|own| own.1 > 0) {
            con.info(format_args!("{label:>22}: {own}"));
        }
        let all = [
            count.all,
            count.nameless,
            count.new,
            0,
            count.same,
            count.names,
            count.subkeys,
            count.sigs,
            count.revocations,
            count.private,
            0,
            0,
            count.skipped,
            0,
            count.old,
        ];
        con.status(format!(
            "IMPORT_RES {}",
            all.map(|own| own.to_string()).join(" ")
        ));
    }
    fn file(
        &mut self,
        from: Box<dyn std::io::Read + Send>,
        filters: &[Option<Filter>; 2],
        count: &mut Count,
        through: &mut Vec<Keyblock>,
    ) -> Result<()> {
        let set = &self.set.imports;
        let writes = !(set.only_show || set.export || self.set.dry_run);
        let mut blocks = Blocks::new(Packets::new(from, true));
        // The keyring stays locked from the first key to the last one.
        let mut lock: Option<Lock> = None;
        let mut changed = vec![false; self.rings.0.len()];
        let done = loop {
            let next = blocks.next();
            blocks
                .notes()
                .take()
                .into_iter()
                .for_each(|own| own.tell(&self.con));
            let next = match next {
                Ok(Some(own)) => own,
                Ok(None) => break Ok(()),
                Err(e) if e.code == Failure::invalid_packet().code => {
                    self.con
                        .error(format_args!("read_block: read error: {}", e.text));
                    break Err(Failure::new("Invalid keyring", 0));
                }
                own => break own.map(drop),
            };
            if self.set.imports.only_show {
                self.need_trust()?;
                match next {
                    Found::Key(own, secret) => self.show_file(&own, secret),
                    Found::Revocation(own) => self.show_revocation(&own),
                }
                continue;
            }
            count.all += 1;
            if writes && lock.is_none() {
                let Some(at) = self.new_keys_go() else {
                    count.all -= 1;
                    self.con.error("no writable keyring found: Not found");
                    break Err(Failure::general());
                };
                match self.locked(at) {
                    Ok(own) => lock = Some(own),
                    Err(e) => break Err(e),
                }
            }
            let done = match next {
                Found::Key(own, secret) => {
                    self.add(own, secret, filters, count, &mut changed, through)
                }
                Found::Revocation(own) => self.revocation(own, count, &mut changed),
            };
            if let Err(e) = done {
                break Err(e);
            }
        };
        count.all += blocks.old;
        count.old += blocks.old;
        if let Some(lock) = lock {
            for (at, _) in changed.iter().enumerate().filter(|own| *own.1) {
                let ring = &mut self.rings.0[at];
                if let Err(e) = ring.save(&lock) {
                    let text = format!("error writing keyring '{}': {}", ring.shown, e.text);
                    self.con.error(text);
                }
            }
        }
        done
    }
    /// All keyrings for this run alone, by the one that takes new keys.
    fn locked(&mut self, at: usize) -> Result<Lock> {
        let ring = &mut self.rings.0[at];
        let done = ring.lock();
        done.map_err(|e| {
            let text = format!("error writing keyring '{}': {}", ring.shown, e.text);
            self.con.error(text);
            Failure::general()
        })
    }
    /// One key. An error ends the file.
    fn add(
        &mut self,
        mut block: Keyblock,
        secret: bool,
        filters: &[Option<Filter>; 2],
        count: &mut Count,
        changed: &mut [bool],
        through: &mut Vec<Keyblock>,
    ) -> Result<()> {
        let id = block.primary.long_id();
        let print = block.primary.fingerprint.clone();
        let same =
            |own: &&Entry| matches!(own, Entry::Key(own) if own.block.primary.fingerprint == print);
        let mut found = None;
        for (at, ring) in self.rings.0.iter().enumerate() {
            if let Some(own) = ring.entries.iter().position(|own| same(&own)) {
                found = Some((at, own));
                break;
            }
        }
        if algorithm::usage(block.primary.algorithm) == 0 {
            self.con
                .error(format_args!("key {id}: Unknown algorithm - skipped"));
            count.skipped += 1;
            return Ok(());
        }
        count.private += usize::from(secret);
        if self.con.verbose.get() > 0 {
            let (kind, made) = (
                block.primary.kind(),
                bu_pgp::say::day(block.primary.created.into()),
            );
            let name = shown(&block.users.first().map(User::told).unwrap_or_default());
            self.con
                .log(format_args!("pub  {kind}/{id} {made}  {name}"));
        }
        if block.users.is_empty() && found.is_none() {
            self.con.log(format_args!(
                "key {id}: new key but contains no user ID - skipped"
            ));
            count.nameless += 1;
            return Ok(());
        }
        self.prepared(&mut block, filters);
        if block.users.is_empty() && found.is_none() {
            self.con.log(format_args!("key {id}: no valid user IDs"));
            self.con
                .log("this may be caused by a missing self-signature");
            count.nameless += 1;
            return Ok(());
        }
        if found.is_none() && self.set.imports.merge_only {
            count.skipped += 1;
            return Ok(());
        }
        if self.set.imports.show {
            self.show_file(&block, secret);
        }
        if self.set.imports.export {
            through.push(block);
            return Ok(());
        }
        if self.set.dry_run {
            return Ok(());
        }
        // Whom the owner trusts, and who vouches for whom, changes what follows from it.
        let foreign = block.all_sigs().any(|own| !block.is_own(own));
        let matters = foreign || self.trust.borrow().owner(&print) != 0;
        if matters || !self.set.imports.keep_owner {
            self.need_trust()?;
        }
        let Some((ring, entry)) = found else {
            if !self.set.imports.keep_owner && self.trust.borrow().owner(&print) != 0 {
                self.trust_owner(&print, 0)?;
            }
            if matters {
                self.trust.borrow_mut().set_stale()?;
            }
            let state = self.checker().look(&block, 0);
            let name = block.name(&state);
            if !self.set.imports.show {
                self.con.info(format_args!(
                    "key {id}: public key \"{}\" imported",
                    quoted(&name)
                ));
            }
            self.con.status(format!("IMPORTED {id} {}", shown(&name)));
            self.con
                .status(format!("IMPORT_OK 1 {}", block.primary.hex()));
            count.new += 1;
            let at = self.new_keys_go().unwrap_or(0);
            self.rings.0[at]
                .entries
                .push(Entry::Key(Stored::new(block)));
            changed[at] = true;
            return self.public_only(&id, secret);
        };
        let Entry::Key(own) = &self.rings.0[ring].entries[entry] else {
            return Err(Failure::general());
        };
        let mut whole = own.block.clone();
        let name = quoted(&own.block.name(&self.state(&own.block)));
        let news = merged(&mut whole, block);
        let set = &self.set.imports;
        if set.clean || set.minimal {
            let state = self.state(&whole);
            clean(self, &mut whole, &state, set.minimal);
        }
        let hex = whole.primary.hex();
        let flags = 2 * usize::from(news.names > 0)
            + 4 * usize::from(news.sigs + news.revocations > 0)
            + 8 * usize::from(news.subkeys > 0);
        if flags == 0 {
            self.con
                .info(format_args!("key {id}: \"{name}\" not changed"));
            self.con.status(format!("IMPORT_OK 0 {hex}"));
            self.checker().look(&whole, 0);
            count.same += 1;
        } else {
            let rows = [
                (news.names, "new user ID"),
                (news.sigs, "new signature"),
                (news.subkeys, "new subkey"),
                (news.revocations, "new key revocation"),
            ];
            for (own, word) in rows.iter().filter(|own| own.0 > 0) {
                self.con
                    .info(format_args!("key {id}: \"{name}\" {}", times(*own, word)));
            }
            count.names += news.names;
            count.sigs += news.sigs;
            count.subkeys += news.subkeys;
            count.revocations += news.revocations;
            self.checker().look(&whole, 0);
            self.con.status(format!("IMPORT_OK {flags} {hex}"));
            self.changed(ring, entry, whole, changed);
            if matters {
                self.trust.borrow_mut().set_stale()?;
            }
        }
        self.public_only(&id, secret)
    }
    fn changed(&mut self, ring: usize, entry: usize, block: Keyblock, changed: &mut [bool]) {
        if let Entry::Key(own) = &mut self.rings.0[ring].entries[entry] {
            own.change(block);
            changed[ring] = true;
        }
    }
    /// Nobody may believe that a private key was put away here.
    fn public_only(&self, id: &str, secret: bool) -> Result<()> {
        if secret {
            self.con.error(format_args!(
                "key {id}: its private part is left out: this gpg keeps public keys only"
            ));
        }
        Ok(())
    }
    /// Check what a key consists of, and take out what is of no use.
    fn prepared(&self, block: &mut Keyblock, filters: &[Option<Filter>; 2]) {
        let con = &self.con;
        let id = block.primary.long_id();
        let set = &self.set.imports;
        // A name that is there twice is one name.
        let mut users: Vec<User> = Vec::new();
        let before = block.users.len();
        for user in std::mem::take(&mut block.users) {
            let same = users
                .iter_mut()
                .find(|own| own.is_name == user.is_name && own.name == user.name);
            match same {
                Some(own) => joined(&mut own.sigs, user.sigs, &mut News::default()),
                None => users.push(user),
            }
        }
        block.users = users;
        if block.users.len() < before {
            con.info(format_args!(
                "key {id}: duplicated user ID detected - merged"
            ));
        }
        let primary = block.clone();
        let [keep, drop] = filters;
        let state = self.state(&primary);
        if let Some(own) = keep {
            let mut at = 0;
            block.users.retain(|_| {
                at += 1;
                own.holds(&|name| of_user(&primary, &state, at - 1, name))
            });
        }
        let now = self.rules.now;
        let stays = |sig: &Signature| {
            (set.local || !is_local(sig))
                && (!(set.own_sigs || set.minimal) || primary.is_own(sig))
                && drop
                    .as_ref()
                    .is_none_or(|own| !own.holds(&|name| of_sig(sig, now, name)))
        };
        block.direct.retain(stays);
        block
            .users
            .iter_mut()
            .for_each(|own| own.sigs.retain(stays));
        block
            .subkeys
            .iter_mut()
            .for_each(|own| own.sigs.retain(stays));

        let (mut bad, mut missing) = (0, 0);
        let whole = block.clone();
        let mut good = |part: Part, sig: &Signature| {
            let verdict = match whole.is_own(sig) {
                true => Some(whole.over(part, sig, &whole.primary, &self.rules, con)),
                false => self.check_sig(&whole, part, sig),
            };
            match verdict {
                None => missing += 1,
                Some(Verdict::Bad | Verdict::Unusable(Why::Hash | Why::Usage)) => {
                    bad += 1;
                    return false;
                }
                // Which kinds of signatures there are may change.
                Some(_) => {}
            }
            true
        };
        block.direct.retain(|own| good(Part::Primary, own));
        for (at, user) in block.users.iter_mut().enumerate() {
            user.sigs.retain(|own| good(Part::User(at), own));
        }
        for (at, subkey) in block.subkeys.iter_mut().enumerate() {
            subkey.sigs.retain(|own| good(Part::Subkey(at), own));
        }
        if missing > 0 {
            let (s, why) = if missing == 1 {
                ("", "a missing key")
            } else {
                ("s", "missing keys")
            };
            con.info(format_args!(
                "key {id}: {missing} signature{s} not checked due to {why}"
            ));
        }
        if bad > 0 {
            con.info(format_args!("key {id}: {}", times(bad, "bad signature")));
        }
        let quiet = Console::silent();
        let whole = block.clone();
        let is_good = |part: Part, sig: &Signature| {
            whole.is_own(sig)
                && whole.over(part, sig, &whole.primary, &self.rules, &quiet) == Verdict::Good
        };
        let mut at = 0;
        block.users.retain(|user| {
            at += 1;
            if user.sigs.iter().any(|own| is_good(Part::User(at - 1), own)) {
                return true;
            }
            if !self.set.no_own_word {
                let name = quoted(&user.told());
                con.log(format_args!(
                    "key {id}: accepted non self-signed user ID \"{name}\""
                ));
            }
            !self.set.no_own_word
        });
        // A subkey that its key does not answer for could be anybody's.
        let mut at = 0;
        block.subkeys.retain(|subkey| {
            at += 1;
            let mut sigs = subkey.sigs.iter().filter(|own| own.class == 0x18);
            sigs.any(|own| is_good(Part::Subkey(at - 1), own))
        });
        if set.clean || set.minimal {
            let state = self.state(block);
            clean(self, block, &state, set.minimal);
        }
    }
    /// A revocation that came without its key.
    fn revocation(
        &mut self,
        sig: Signature,
        count: &mut Count,
        changed: &mut [bool],
    ) -> Result<()> {
        let id = sig.long_id();
        let by = sig.issuer_id();
        // Where the key itself is: that of the issuer, or one that lets the issuer revoke it.
        let mut any = false;
        let mut found = None;
        'all: for (ring, own) in self.rings.0.iter().enumerate() {
            for (entry, own) in own.entries.iter().enumerate() {
                let Entry::Key(own) = own else { continue };
                let block = &own.block;
                let may = || {
                    self.state(block)
                        .revokers
                        .iter()
                        .any(|own| own.0.ends_with(&by))
                };
                if !block.is_own(&sig) && !may() {
                    continue;
                }
                any = true;
                if self.check_sig(block, Part::Primary, &sig) == Some(Verdict::Good) {
                    found = Some((ring, entry));
                    break 'all;
                }
            }
        }
        let Some((ring, entry)) = found else {
            let text = match any {
                true => "invalid revocation certificate: Bad signature - rejected",
                false => "no public key - can't apply revocation certificate",
            };
            self.con.error(format_args!("key {id}: {text}"));
            return Ok(());
        };
        let Entry::Key(own) = &self.rings.0[ring].entries[entry] else {
            return Err(Failure::general());
        };
        let mut block = own.block.clone();
        if self.set.dry_run {
            return Ok(());
        }
        if block.direct.iter().any(|own| own.body == sig.body) {
            self.checker().look(&block, 0);
            return Ok(());
        }
        count.revocations += 1;
        block.direct.insert(0, sig);
        let id = block.primary.long_id();
        let name = quoted(&block.name(&self.state(&block)));
        self.con.info(format_args!(
            "key {id}: \"{name}\" revocation certificate imported"
        ));
        self.checker().look(&block, 0);
        self.changed(ring, entry, block, changed);
        self.need_trust()?;
        self.trust.borrow_mut().set_stale()?;
        Ok(())
    }
    /// A key without a word about what to do with it: show it, and nothing else.
    pub fn guess(&self, packets: Packets) -> Result<()> {
        let mut blocks = Blocks::new(packets);
        loop {
            let next = blocks.next();
            blocks
                .notes()
                .take()
                .into_iter()
                .for_each(|own| own.tell(&self.con));
            match next? {
                None => return Ok(()),
                Some(Found::Key(own, secret)) => self.show_bare(&own, secret),
                Some(Found::Revocation(own)) => self.show_revocation(&own),
            }
        }
    }
}
