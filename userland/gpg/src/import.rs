//! --import and --show-keys: keys from files, checked before they are put into a keyring.
use crate::{
    export::{clean, is_local},
    filter::{of_sig, of_user, Filter},
    options::Imports,
    Gpg,
};
use bu_pgp::{
    algorithm, files,
    keyblock::{joined, merged, Keyblock, News, Part, State, User, Verdict, Why},
    packet::Packets,
    private,
    ring::{Behind, Blocks, Entry, Found, Stored, Who},
    say::{quoted, shown, Console, Failure, Result},
    signature::{mailbox, Signature},
    store,
    trust::Model,
};
use bu_secret::Secret;
use std::{ffi::OsString, io::Read, os::unix::ffi::OsStrExt};

/// What became of all the keys.
#[derive(Clone, Copy, Default)]
pub struct Count {
    all: usize,
    nameless: usize,
    new: usize,
    same: usize,
    names: usize,
    subkeys: usize,
    sigs: usize,
    revocations: usize,
    private: usize,
    new_private: usize,
    old_private: usize,
    skipped: usize,
    old: usize,
}
impl Count {
    fn add(&mut self, own: &Self) {
        self.all += own.all;
        self.nameless += own.nameless;
        self.new += own.new;
        self.same += own.same;
        self.names += own.names;
        self.subkeys += own.subkeys;
        self.sigs += own.sigs;
        self.revocations += own.revocations;
        self.private += own.private;
        self.new_private += own.new_private;
        self.old_private += own.old_private;
        self.skipped += own.skipped;
        self.old += own.old;
    }
}
/// What is taken of the keys that come in.
#[derive(Clone, Default)]
pub struct Taking {
    pub imports: Imports,
    /// The keys that somebody was asked for, who may send others, and private ones, as well.
    pub wanted: Option<Vec<Who>>,
    pub public: bool,
    /// Only a key with this address in one of its names is taken.
    pub mail: Option<Vec<u8>>,
    /// Its other names are not taken.
    pub only_mail: bool,
    /// A script does not hear of each look at a key.
    pub quiet: bool,
    /// The keys that are in a keyring now.
    pub taken: Vec<Vec<u8>>,
}
impl Taking {
    pub fn all(imports: &Imports) -> Self {
        Self {
            imports: imports.clone(),
            ..Self::default()
        }
    }
}
/// Whether a key has a name with this address, which it signed and did not take back.
pub fn bears(block: &Keyblock, state: &State, mail: &[u8]) -> bool {
    let mut all = block.users.iter().zip(&state.users);
    all.any(|(own, state)| {
        let good = state.own.is_some() && state.revoked.is_none();
        good && own.is_name && mailbox(&own.name).as_deref() == Some(mail)
    })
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
/// What one file brings.
struct Batch {
    /// The keys of the file, and what became of those that no keyring got.
    count: Count,
    rings: Vec<Change>,
    /// Keys that only pass through.
    through: Vec<Keyblock>,
}
/// What becomes of a keyring.
#[derive(Default)]
struct Change {
    count: Count,
    /// Why nothing can be changed in it.
    fault: Option<Failure>,
    is_new: bool,
    /// Whether this can change what is known of other keys.
    matters: bool,
    /// Keys whose owners were trusted once, before the keys were deleted.
    strangers: Vec<Vec<u8>>,
}

impl Gpg {
    pub fn import(&mut self, operands: &[OsString]) -> Result<()> {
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
        if self.taking.imports.only_show {
            return Ok(());
        }
        if self.taking.imports.export {
            self.con
                .info(format_args!("Total number processed: {}", count.all));
            return self.write_out(through);
        }
        self.imported(&count);
        Ok(())
    }
    /// Take the keys of an answer. What is wrong with it is told.
    pub fn take_in(&mut self, raw: Vec<u8>, count: &mut Count) -> Result<()> {
        let filters = Filter::read(&self.set.import_filters, ["keep-uid", "drop-sig"]);
        let filters = filters.map_err(|e| self.dies(e.text))?;
        if raw.is_empty() {
            self.con.error("no valid OpenPGP data found.");
            self.con.status("NODATA 1");
            return Ok(());
        }
        let from = Box::new(std::io::Cursor::new(raw));
        match self.file(from, &filters, count, &mut Vec::new()) {
            Err(e) if e.code == crate::STOPPED => Err(e),
            Err(_) => {
                self.con.set_failed();
                Ok(())
            }
            Ok(()) => Ok(()),
        }
    }
    /// Tell what became of all keys, and look again at what others say of them.
    pub fn imported(&self, count: &Count) {
        self.totals(count);
        let renews = !self.taking.imports.fast && self.set.checks_trust && !self.set.dry_run;
        let trust = self.trust.borrow();
        let builds = matches!(trust.model, Model::Pgp | Model::Classic);
        let stale = builds && trust.is_there && trust.is_stale(self.rules.now);
        drop(trust);
        if renews && stale {
            self.checker().find_out();
        }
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
            ("secret keys imported", count.new_private),
            ("secret keys unchanged", count.old_private),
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
            count.new_private,
            count.old_private,
            count.skipped,
            0,
            count.old,
        ];
        con.status(format!(
            "IMPORT_RES {}",
            all.map(|own| own.to_string()).join(" ")
        ));
    }
    /// All keys of one file. Nothing is said of a change before the keyring has it.
    fn file(
        &mut self,
        mut from: Box<dyn std::io::Read + Send>,
        filters: &[Option<Filter>; 2],
        count: &mut Count,
        through: &mut Vec<Keyblock>,
    ) -> Result<()> {
        let mut first = Vec::new();
        from.by_ref().take(1).read_to_end(&mut first)?;
        if first.is_empty() {
            self.con.error("no valid OpenPGP data found.");
            self.con.status("NODATA 1");
            return Ok(());
        }
        let from = Box::new(std::io::Cursor::new(first).chain(from));
        let mut blocks = Blocks::new(Packets::new(from, true));
        if self.taking.imports.only_show {
            return self.shown(&mut blocks, count);
        }
        let rings = &self.rings.0;
        let mut batch = Batch {
            count: Count::default(),
            rings: rings.iter().map(|_| Change::default()).collect(),
            through: std::mem::take(through),
        };
        self.con.hold();
        let done = self.blocks(&mut blocks, filters, &mut batch);
        batch.count.all += blocks.old;
        batch.count.old += blocks.old;
        count.add(&batch.count);
        *through = batch.through;
        let mut faults = Vec::new();
        for (ring, own) in self.rings.0.iter_mut().zip(&batch.rings) {
            let saved = match own.is_new {
                true => ring.save(),
                false => Ok(()),
            };
            faults.push(saved.err());
        }
        self.unlock_all();
        self.con.release(|own| faults[own].is_none());
        let (mut matters, mut strangers) = (false, Vec::new());
        for ((own, fault), ring) in batch.rings.iter().zip(&faults).zip(&self.rings.0) {
            if let Some(e) = fault {
                self.con.error(format_args!(
                    "error writing keyring '{}': {}",
                    ring.shown, e.text
                ));
                continue;
            }
            count.add(&own.count);
            matters |= own.matters;
            strangers.extend(own.strangers.iter().map(|own| (own.clone(), 0)));
        }
        if !strangers.is_empty() {
            self.trust_owners(&strangers)?;
        } else if matters {
            self.trust.borrow_mut().set_stale()?;
        }
        done
    }
    /// The next one of a file, with everything told that is wrong with it.
    fn next(&self, blocks: &mut Blocks) -> Result<Option<Found>> {
        let next = blocks.next();
        let notes = blocks.notes().take();
        notes.into_iter().for_each(|own| own.tell(&self.con));
        next.map_err(|e| {
            if e.code != Failure::invalid_packet().code {
                return e;
            }
            self.con
                .error(format_args!("read_block: read error: {}", e.text));
            Failure::new("Invalid keyring", 0)
        })
    }
    fn shown(&self, blocks: &mut Blocks, count: &mut Count) -> Result<()> {
        let mut first = true;
        while let Some(next) = self.next(blocks)? {
            if std::mem::take(&mut first) {
                self.need_trust()?;
                self.checker().renew();
            }
            count.all += 1;
            match next {
                Found::Key(own, secret) if self.is_foreign(&own, secret.is_some()) => {}
                Found::Key(own, secret) => self.show_file(&own, secret.is_some()),
                Found::Revocation(own) => self.show_revocation(&own),
            }
        }
        Ok(())
    }
    fn blocks(
        &mut self,
        blocks: &mut Blocks,
        filters: &[Option<Filter>; 2],
        batch: &mut Batch,
    ) -> Result<()> {
        let mut writes = !(self.taking.imports.export || self.set.dry_run);
        while let Some(next) = self.next(blocks)? {
            // The keyrings stay locked from the first key to the last one.
            if std::mem::take(&mut writes) {
                let Some(at) = self.takes else {
                    self.con.error("no writable keyring found: Not found");
                    return Err(Failure::general());
                };
                let faults = self.lock_all();
                if let Some(e) = &faults[at] {
                    self.unwritable(at, e);
                    return Err(Failure::general());
                }
                for (own, fault) in batch.rings.iter_mut().zip(faults) {
                    own.fault = fault;
                }
            }
            if self.taking.imports.show && batch.count.all == 0 {
                self.need_trust()?;
                self.checker().renew();
            }
            batch.count.all += 1;
            match next {
                Found::Key(own, secret) => self.add(own, secret, filters, batch)?,
                Found::Revocation(own) => self.revocation(own, batch)?,
            }
        }
        Ok(())
    }
    fn unwritable(&self, at: usize, why: &Failure) {
        let ring = &self.rings.0[at].shown;
        let text = format!("error writing keyring '{ring}': {}", why.text);
        self.con.error(text);
    }
    /// Whether nobody asked for a key that somebody sent, which is told.
    fn is_foreign(&self, block: &Keyblock, secret: bool) -> bool {
        let own = &self.taking;
        let is_it = |who: &Who| who.fits(block).is_some();
        let word = match () {
            () if secret && own.public => "secret key",
            () if own
                .wanted
                .as_ref()
                .is_some_and(|all| !all.iter().any(is_it)) =>
            {
                "key"
            }
            () => return false,
        };
        let id = block.primary.long_id();
        self.con
            .error(format_args!("{word} {id}: rejected by import screener"));
        true
    }
    /// What can be believed of a key that comes in.
    fn looked(&self, block: &Keyblock) -> State {
        match self.taking.quiet {
            true => self.state(block),
            false => self.checker().look(block, 0),
        }
    }
    /// One key. An error ends the file.
    fn add(
        &mut self,
        mut block: Keyblock,
        secret: Option<Vec<Behind>>,
        filters: &[Option<Filter>; 2],
        batch: &mut Batch,
    ) -> Result<()> {
        if self.is_foreign(&block, secret.is_some()) {
            return Ok(());
        }
        if self.taking.only_mail {
            let mail = &self.taking.mail;
            let is_it = |own: &User| own.is_name && mailbox(&own.name) == *mail;
            block.users.retain(is_it);
        }
        let id = block.primary.long_id();
        let print = block.primary.fingerprint.clone();
        let found = self.place_of(&print);
        let count = &mut batch.count;
        if algorithm::usage(block.primary.algorithm) == 0 {
            self.con
                .error(format_args!("key {id}: Unknown algorithm - skipped"));
            count.skipped += 1;
            return Ok(());
        }
        count.private += usize::from(secret.is_some());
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
        // The names that are left are those that the key vouches for.
        if let Some(mail) = &self.taking.mail {
            if !bears(&block, &self.state(&block), mail) {
                self.con.error(format_args!(
                    "key {id}: not taken, as it has no valid user ID with the address '{}'",
                    shown(mail)
                ));
                count.skipped += 1;
                return Ok(());
            }
        }
        if found.is_none() && self.taking.imports.merge_only {
            count.skipped += 1;
            return Ok(());
        }
        if self.taking.imports.show {
            self.show_file(&block, secret.is_some());
        }
        if self.taking.imports.export {
            batch.through.push(block);
            return Ok(());
        }
        if self.set.dry_run {
            return Ok(());
        }
        // Whom the owner trusts, and who vouches for whom, changes what follows from it.
        let foreign = block.all_sigs().any(|own| !block.is_own(own));
        let owned = self.trust.borrow().given(&print).unwrap_or(0) != 0;
        let matters = foreign || owned;
        if matters || !self.taking.imports.keep_owner {
            self.need_trust()?;
        }
        let Some((ring, entry)) = found else {
            let at = self.takes.ok_or_else(Failure::general)?;
            let state = self.looked(&block);
            let name = block.name(&state);
            let hex = block.primary.hex();
            let entry_block = block.clone();
            let new = match Stored::new(block, self.rings.0[at].kind) {
                Ok(own) => own,
                Err(e) => return self.refused(&id, &e),
            };
            self.taking.taken.push(print.clone());
            let own = &mut batch.rings[at];
            if owned && !self.taking.imports.keep_owner {
                own.strangers.push(print);
            }
            own.matters |= matters;
            own.count.new += 1;
            own.is_new = true;
            self.rings.0[at].entries.push(Entry::Key(new));
            self.con.claim(Some(at));
            if !self.taking.imports.show {
                self.con.info(format_args!(
                    "key {id}: public key \"{}\" imported",
                    quoted(&name)
                ));
            }
            self.con.status(format!("IMPORTED {id} {}", shown(&name)));
            self.con.status(format!("IMPORT_OK 1 {hex}"));
            self.con.claim(None);
            return self.put_away(at, entry_block, secret, batch);
        };
        let Entry::Key(own) = &self.rings.0[ring].entries[entry] else {
            return Err(Failure::general());
        };
        self.taking.taken.push(print);
        let mut whole = own.block.clone();
        let name = quoted(&own.block.name(&self.state(&own.block)));
        let news = merged(&mut whole, block);
        let set = &self.taking.imports;
        if set.clean || set.minimal {
            let state = self.state(&whole);
            clean(self, &mut whole, &state, set.minimal);
        }
        let hex = whole.primary.hex();
        let flags = 2 * usize::from(news.names > 0)
            + 4 * usize::from(news.sigs + news.revocations > 0)
            + 8 * usize::from(news.subkeys > 0);
        if flags == 0 {
            self.con.claim(Some(ring));
            self.con.status(format!("IMPORT_OK 0 {hex}"));
            self.con.claim(None);
            self.looked(&whole);
            self.con.claim(Some(ring));
            self.con
                .info(format_args!("key {id}: \"{name}\" not changed"));
            self.con.claim(None);
            batch.rings[ring].count.same += 1;
        } else if self.changed(ring, entry, &whole, batch)? {
            self.con.claim(Some(ring));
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
            self.con.claim(None);
            let own = &mut batch.rings[ring];
            own.matters |= matters;
            own.count.names += news.names;
            own.count.sigs += news.sigs;
            own.count.subkeys += news.subkeys;
            own.count.revocations += news.revocations;
            self.looked(&whole);
            self.con.claim(Some(ring));
            self.con.status(format!("IMPORT_OK {flags} {hex}"));
            self.con.claim(None);
        }
        self.put_away(ring, whole, secret, batch)
    }
    /// Put a key with new parts in the place of the old one. False where this cannot be, which is
    /// told.
    fn changed(
        &mut self,
        ring: usize,
        entry: usize,
        block: &Keyblock,
        batch: &mut Batch,
    ) -> Result<bool> {
        if let Some(e) = &batch.rings[ring].fault {
            self.unwritable(ring, e);
            return Ok(false);
        }
        let Entry::Key(own) = &mut self.rings.0[ring].entries[entry] else {
            return Err(Failure::general());
        };
        if let Err(e) = own.change(block.clone()) {
            self.refused(&block.primary.long_id(), &e)?;
            return Ok(false);
        }
        batch.rings[ring].is_new = true;
        Ok(true)
    }
    /// A key that stays as it is, because its file has no room for the change.
    fn refused(&self, id: &str, why: &Failure) -> Result<()> {
        self.con
            .error(format_args!("key {id}: {} - skipped", why.text));
        Ok(())
    }
    /// Put the private parts of a key into their files. What is there stays as it is.
    fn put_away(
        &self,
        ring: usize,
        block: Keyblock,
        secret: Option<Vec<Behind>>,
        batch: &mut Batch,
    ) -> Result<()> {
        let Some(secret) = secret else { return Ok(()) };
        let id = block.primary.long_id();
        let (mut new, mut old, mut carded) = (false, false, false);
        for own in &secret {
            // A subkey that its key does not answer for is not there any more.
            let key = &own.key;
            if !block.keys().any(|one| one.fingerprint == key.fingerprint) {
                continue;
            }
            let raw = private::Part::read(key, &own.raw).and_then(|part| match part {
                private::Part::Open(own) => store::guarded(&own, b"").map(Some),
                private::Part::Locked(own) => store::kept(key, &own).map(Some),
                private::Part::Missing => Ok(None),
                private::Part::Card => {
                    carded = true;
                    Ok(None)
                }
            });
            let done = raw.and_then(|raw| {
                let put = |raw: Secret| self.store.put(key, &raw, store::Over::Nothing);
                raw.map(put).transpose()
            });
            match done {
                Ok(None) => {}
                Ok(Some(true)) => new = true,
                Ok(Some(false)) => old = true,
                Err(e) => self.con.error(format_args!(
                    "key {id}: private part of {}: {} - skipped",
                    key.long_id(),
                    e.text
                )),
            }
        }
        if carded {
            self.con.info(format_args!(
                "key {id}: its private part is in a card, and --card-status makes that card known"
            ));
        }
        let count = &mut batch.rings[ring].count;
        count.new_private += usize::from(new);
        count.old_private += usize::from(old);
        if new || old || carded {
            self.checker().look(&block, 0);
            self.con.claim(Some(ring));
            if new || old {
                self.con.info(format_args!("key {id}: secret key imported"));
            }
            let flags = 16 + usize::from(new);
            let hex = block.primary.hex();
            self.con.status(format!("IMPORT_OK {flags} {hex}"));
            self.con.claim(None);
        }
        Ok(())
    }
    /// Check what a key consists of, and take out what is of no use.
    fn prepared(&self, block: &mut Keyblock, filters: &[Option<Filter>; 2]) {
        let con = &self.con;
        let id = block.primary.long_id();
        let set = &self.taking.imports;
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
        if missing > 0 && !self.taking.quiet {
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
    fn revocation(&mut self, sig: Signature, batch: &mut Batch) -> Result<()> {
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
        self.need_trust()?;
        block.direct.insert(0, sig);
        if !self.changed(ring, entry, &block, batch)? {
            return Ok(());
        }
        let own = &mut batch.rings[ring];
        own.count.revocations += 1;
        own.matters = true;
        let id = block.primary.long_id();
        let name = quoted(&block.name(&self.state(&block)));
        self.con.claim(Some(ring));
        self.con.info(format_args!(
            "key {id}: \"{name}\" revocation certificate imported"
        ));
        self.con.claim(None);
        self.checker().look(&block, 0);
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
                Some(Found::Key(own, secret)) => self.show_bare(&own, secret.is_some()),
                Some(Found::Revocation(own)) => self.show_revocation(&own),
            }
        }
    }
}
