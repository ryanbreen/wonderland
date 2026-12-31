//! What the menu of --edit-key changes in a key. All of it stays in memory until somebody saves it.
use crate::{
    card::Spot,
    certify::{self, Change, Likes, Owner, Vouch},
    change::{ends, names_again, subkey_ends},
    export::clean,
    generate,
    signing::Note,
    vouch::How,
    Gpg,
};
use bu_pgp::{
    files,
    key::PublicKey,
    keyblock::{
        grouped, Cross, Keyblock, Part, Subkey, User, Verdict, AUTHENTICATES, CERTIFIES,
        ENCRYPTS, SIGNS,
    },
    packet::Packets,
    private,
    ring::{Blocks, Found, Who},
    say::{day, shown, unhex, Failure, Result},
    signature::{sub, Signature},
    store::{self, Form, Over},
};
use std::{ffi::OsString, io::Read, path::PathBuf};

/// The front of the numbers that the program itself gives a failure.
const OWN: u32 = 2 << 24;
/// A picture in a key is small, or everybody carries it along.
const LARGE: usize = 6144;
const LARGEST: u64 = 1 << 24;

/// A key while somebody changes it.
pub struct Work {
    pub block: Keyblock,
    /// The key as it was read.
    old: Vec<u8>,
    is_changed: bool,
    /// Which names and subkeys are marked.
    pub names: Vec<bool>,
    pub keys: Vec<bool>,
    /// Somebody has a private part of the key.
    pub is_mine: bool,
    /// The keys that a card has now, and the places. Their files go when the rest is saved.
    moved: Vec<(PublicKey, u8)>,
}
fn raw(block: &Keyblock) -> Vec<u8> {
    let mut own = Vec::new();
    block.write(&mut own);
    own
}
impl Work {
    pub fn new(old: &Keyblock, block: Keyblock, is_mine: bool) -> Self {
        Self {
            old: raw(old),
            is_changed: false,
            names: vec![false; block.users.len()],
            keys: vec![false; block.subkeys.len()],
            block,
            is_mine,
            moved: Vec::new(),
        }
    }
    pub fn is_changed(&self) -> bool {
        self.is_changed || !self.moved.is_empty()
    }
    fn marked(own: &[bool]) -> Vec<usize> {
        (0..own.len()).filter(|at| own[*at]).collect()
    }
    /// The marked names, or all of them where none is.
    fn some_names(&self) -> Vec<usize> {
        match Self::marked(&self.names) {
            own if own.is_empty() => (0..self.names.len()).collect(),
            own => own,
        }
    }
    /// After something was added or deleted.
    fn settle(&mut self) {
        self.is_changed = true;
        self.names.resize(self.block.users.len(), false);
        self.keys.resize(self.block.subkeys.len(), false);
    }
}

impl Gpg {
    pub fn saved(&mut self, work: Work) -> Result<()> {
        if !work.is_changed() {
            self.person("Key not changed so no update needed.");
            return Ok(());
        }
        let Work {
            block, old, moved, ..
        } = work;
        let print = block.primary.fingerprint.clone();
        if work.is_changed {
            let done = self.altered(&print, |_, own| {
                if raw(own) != old {
                    let text = "another program has changed the key in the meantime";
                    return Err(Failure::new(text, OWN + 1));
                }
                // The names stay in the order of the file.
                let place = |one: &User| {
                    let mut old = own.users.iter();
                    let at = old.position(|own| own.name == one.name);
                    at.unwrap_or(usize::MAX)
                };
                let mut block = block;
                block.users.sort_by_key(place);
                *own = block;
                Ok(())
            });
            if let Err(e) = done {
                self.con
                    .error(format_args!("update failed: {}", e.text));
                return Ok(());
            }
            self.has_new_word()?;
        }
        for (key, place) in &moved {
            if let Err(e) = self.only_in_card(key, *place) {
                let id = key.long_id();
                self.con
                    .error(format_args!("the file of key {id} stays: {}", e.text));
            }
        }
        Ok(())
    }
    /// Carry one word of the menu out. True where the key is to be shown again.
    pub fn reworked(&mut self, work: &mut Work, word: &str, rest: &str) -> Result<bool> {
        match word {
            "uid" => self.mark_name(work, rest),
            "key" => self.mark_key(work, rest),
            "check" => {
                self.checked(work);
                Ok(false)
            }
            "revsig" => self.take_back(work),
            "delsig" => self.delete_sigs(work),
            "adduid" => self.add_name(work),
            "addphoto" => self.add_picture(work, rest),
            "primary" => {
                let [at] = Work::marked(&work.names)[..] else {
                    return self.wants("Mark one name with uid first.");
                };
                self.names_with(work, |one, old| {
                    let is_it = one == at;
                    let is_first = matches!(old.sub(sub::PRIMARY), Some([1..=255, ..]));
                    (is_it || is_first).then_some(Change::First(is_it))
                })
            }
            "revuid" | "revphoto" => self.end_names(work),
            "deluid" | "delphoto" => self.delete_names(work),
            "addkey" => self.add_subkey(work),
            "addcardkey" => {
                let Some((from, usage)) = self.new_card_key()? else {
                    return Ok(false);
                };
                self.with_subkey_from(work, from, usage)
            }
            "keytocard" => self.move_key(work),
            "bkuptocard" => self.key_from_file(rest),
            "addadsk" => self.add_shared(work, rest),
            "change-usage" => self.other_uses(work),
            "expire" => self.other_end(work, rest),
            "revkey" => self.end_keys(work),
            "delkey" => self.delete_keys(work),
            "addrevoker" => self.add_revoker(work, rest),
            "passwd" | "password" => {
                self.with_new_passphrase(&work.block)?;
                Ok(false)
            }
            "pref" | "showpref" => {
                self.likings(work, word == "pref");
                Ok(false)
            }
            "setpref" | "updpref" => self.other_likes(work, rest),
            "keyserver" => self.other_server(work, rest),
            "notation" => self.other_notes(work, rest),
            "cross-certify" | "backsign" => self.cross(work),
            "clean" | "minimize" => self.cleaner(work, word == "minimize"),
            "showphoto" => self.wants("No program here shows pictures."),
            "toggle" | "t" => Ok(true),
            own => self.sign_names(work, own),
        }
    }
    /// Tell what is missing, and leave the key as it is.
    fn wants(&self, text: &str) -> Result<bool> {
        self.con.log(text);
        Ok(false)
    }
    /// Turn the marks of whatever this stands for around.
    fn mark(&self, all: &mut [bool], rest: &str, find: impl Fn(&str) -> Option<usize>) -> bool {
        match (rest, rest.parse::<usize>()) {
            ("*", _) => all.fill(true),
            ("" | "0", _) => all.fill(false),
            (_, Ok(own)) if rest.len() < 8 => match own.checked_sub(1).and_then(|at| all.get_mut(at)) {
                Some(own) => *own = !*own,
                None => return false,
            },
            (own, _) => match find(own) {
                Some(at) => all[at] = !all[at],
                None => return false,
            },
        }
        true
    }
    fn mark_name(&self, work: &mut Work, rest: &str) -> Result<bool> {
        let users = &work.block.users;
        let by_hash = |own: &str| {
            let own = unhex(own.as_bytes()).filter(|own| own.len() == 20)?;
            let mut all = users.iter();
            all.position(|one| bu_pgp::trust::name_hash(one)[..] == own[..])
        };
        match self.mark(&mut work.names, rest, by_hash) {
            true => Ok(true),
            false => self.wants(&format!("There is no name {}.", shown(rest.as_bytes()))),
        }
    }
    fn mark_key(&self, work: &mut Work, rest: &str) -> Result<bool> {
        let keys = &work.block.subkeys;
        let by_id = |own: &str| {
            let own = own.strip_prefix("0x").unwrap_or(own);
            let own = unhex(own.as_bytes()).filter(|own| own.len() >= 4)?;
            keys.iter().position(|one| {
                let print = &one.key.fingerprint;
                *print == own || one.key.id().ends_with(&own)
            })
        };
        match self.mark(&mut work.keys, rest, by_id) {
            true => Ok(true),
            false => self.wants(&format!("There is no subkey {}.", shown(rest.as_bytes()))),
        }
    }
    /// Do something with the private part of the primary key.
    fn signing<T>(
        &self,
        block: &mut Keyblock,
        how: impl FnOnce(&mut Keyblock, &Owner<'_>) -> Result<T>,
    ) -> Result<T> {
        let own = self.private(block, &block.primary)?;
        let by = Owner {
            own: &*own,
            hash: self.set.cert_hash,
        };
        how(block, &by)
    }
    /// Sign what the key says of its names again.
    fn names_with<'a>(
        &self,
        work: &mut Work,
        how: impl Fn(usize, &Signature) -> Option<Change<'a>>,
    ) -> Result<bool> {
        let state = self.state(&work.block);
        self.signing(&mut work.block, |block, by| {
            names_again(block, by, &state, how)
        })?;
        work.is_changed = true;
        Ok(true)
    }

    fn checked(&self, work: &Work) {
        for at in work.some_names() {
            let user = &work.block.users[at];
            self.con
                .line(format!("uid  {}", shown(&user.told())));
            for own in &user.sigs {
                self.sig_shown(&work.block, Part::User(at), own);
            }
        }
        if Work::marked(&work.names).is_empty() {
            for (at, own) in work.block.subkeys.iter().enumerate() {
                self.con.line(format!("sub  {}", own.key.long_id()));
                for own in &own.sigs {
                    self.sig_shown(&work.block, Part::Subkey(at), own);
                }
            }
        }
        self.con.flush();
    }
    fn sign_names(&mut self, work: &mut Work, word: &str) -> Result<bool> {
        let kinds = word.trim_end_matches("sign");
        let mut how = How {
            trusts: kinds.contains('t'),
            ..How::default()
        };
        how.word = Vouch {
            local: kinds.contains('l'),
            fixed: kinds.contains("nr"),
            trust: None,
        };
        let state = self.state(&work.block);
        if state.primary.revoked.is_some() {
            return self.wants("Key is revoked.  Unable to sign.");
        }
        let mut wanted = self.names_of(&work.block, &state);
        let marked = Work::marked(&work.names);
        match marked.is_empty() {
            true if wanted.len() > 1 && !self.set.yes => {
                if !self.agrees("keyedit.sign_all.okay", "Sign all of these names?")? {
                    return self.wants("Mark the names to sign with uid.");
                }
            }
            true => {}
            false => wanted.retain(|own| marked.contains(own)),
        }
        let done = self.vouches(&work.block, &state, &wanted, &how)?;
        if !done.is_empty() {
            done.into_iter().for_each(|own| own.put(&mut work.block));
            work.settle();
        }
        Ok(false)
    }
    /// The signatures over names that are by a key of one's own, and not taken back.
    fn take_back(&self, work: &mut Work) -> Result<bool> {
        let block = &work.block;
        let mut all = Vec::new();
        for at in work.some_names() {
            let sigs = block.users[at].sigs.iter();
            let mut makers: Vec<Vec<u8>> = Vec::new();
            for sig in sigs.filter(|own| matches!(own.class, 0x10..=0x13)) {
                let id = match sig.issuer() {
                    Some(own) => own.to_vec(),
                    None => sig.issuer_id().to_vec(),
                };
                if makers.contains(&id) {
                    continue;
                }
                makers.push(id.clone());
                let found = match block.is_own(sig) {
                    true => Some(block),
                    false => self.rings.find(&Who::Id(id)).map(|own| own.0),
                };
                let Some(by) = found.filter(|own| self.has(&own.primary)) else {
                    continue;
                };
                let last = self.last_word(block, at, &by.primary);
                let last = last.filter(|own| own.class != 0x30);
                if let Some(last) = last {
                    all.push((at, by.clone(), last.clone()));
                }
            }
        }
        let tell = |own: &(usize, Keyblock, Signature)| {
            let name = shown(&block.users[own.0].told());
            let (id, made) = (own.1.primary.long_id(), day(own.2.created.into()));
            let fixed = own.2.sub(sub::REVOCABLE) == Some(&[0]);
            let more = if fixed { ", for ever" } else { "" };
            self.person(format_args!("  {name}\n     signed by {id} on {made}{more}"));
            fixed
        };
        if all.is_empty() {
            return self.wants("None of your keys has signed a name of this one.");
        }
        self.person("Your keys have signed these names:\n");
        all.retain(|own| !tell(own));
        let mut wanted = Vec::new();
        for own in all {
            self.person("");
            tell(&own);
            if self.agrees("ask_revoke_sig.one", "Take this signature back?")? {
                wanted.push(own);
            }
        }
        if wanted.is_empty() {
            return Ok(false);
        }
        self.person("\nThese signatures will be taken back:\n");
        for own in &wanted {
            tell(own);
        }
        if !self.agrees("ask_revoke_sig.okay", "Is this right?")? {
            return Ok(false);
        }
        let Some((code, text)) = self.why_back("signature")? else {
            return Ok(false);
        };
        let mut done = Vec::new();
        for (at, by, last) in wanted {
            let own = self.private(&by, &by.primary)?;
            let by = Owner {
                own: &*own,
                hash: self.set.cert_hash,
            };
            let why = (code, text.as_bytes());
            done.push((
                at,
                certify::taken_back(block, &by, &block.users[at], &last, why)?,
            ));
        }
        for (at, sig) in done {
            work.block.users[at].sigs.insert(0, sig);
        }
        work.settle();
        Ok(true)
    }
    fn delete_sigs(&self, work: &mut Work) -> Result<bool> {
        let marked = Work::marked(&work.names);
        if marked.is_empty() {
            return self.wants("Mark at least one name with uid first.");
        }
        let whole = work.block.clone();
        let mut count = 0;
        for at in marked {
            let user = &whole.users[at];
            let mut kept = Vec::new();
            for sig in &user.sigs {
                self.con
                    .line(format!("uid  {}", shown(&user.told())));
                self.sig_shown(&whole, Part::User(at), sig);
                self.con.flush();
                let word = match self.check_sig(&whole, Part::User(at), sig) {
                    Some(Verdict::Good) => "valid",
                    None => "unknown",
                    Some(_) => "invalid",
                };
                let word = format!("keyedit.delsig.{word}");
                let mut goes = self.agrees(&word, "Delete this signature?")?;
                if goes && whole.is_own(sig) {
                    let text = "It is by the key itself, which may lose the name with it. Really?";
                    goes = self.agrees("keyedit.delsig.selfsig", text)?;
                }
                match goes {
                    true => count += 1,
                    false => kept.push(sig.clone()),
                }
            }
            work.block.users[at].sigs = kept;
        }
        match count {
            0 => self.person("Nothing is deleted."),
            1 => self.person("One signature is deleted."),
            own => self.person(format_args!("{own} signatures are deleted.")),
        }
        if count > 0 {
            work.settle();
        }
        Ok(false)
    }

    fn put_user(&self, work: &mut Work, own: User) -> Result<bool> {
        let private = self.private(&work.block, &work.block.primary)?;
        self.add_user(&mut work.block, &*private, own)?;
        work.settle();
        Ok(true)
    }
    fn add_name(&self, work: &mut Work) -> Result<bool> {
        let Some(name) = self.ask_name(true)? else {
            return Ok(false);
        };
        let mut users = work.block.users.iter();
        if users.any(|own| own.is_name && own.name == name) {
            return self.wants("Such a user ID already exists on this key!");
        }
        let own = User {
            is_name: true,
            name,
            sigs: Vec::new(),
        };
        self.put_user(work, own)
    }
    /// A picture is a file with a JPEG in it (RFC 9580, 5.12.1).
    fn add_picture(&self, work: &mut Work, rest: &str) -> Result<bool> {
        self.person("The picture becomes a part of the key, so it should be small: about 240 by 288 dots.");
        let mut given = Some(rest.to_owned()).filter(|own| !own.is_empty());
        let raw = loop {
            let name = match given.take() {
                Some(own) => own,
                None => match self.line("photoid.jpeg.add", "File with a JPEG: ")? {
                    Some(own) if !own.is_empty() => own,
                    _ => return Ok(false),
                },
            };
            let raw = match some_of(&PathBuf::from(&name)) {
                Ok(own) => own,
                Err(e) => {
                    let name = shown(name.as_bytes());
                    self.con.log(format_args!("can't open '{name}': {}", e.text));
                    continue;
                }
            };
            if !raw.starts_with(&[0xff, 0xd8, 0xff]) {
                self.con.log("this is not a JPEG");
                continue;
            }
            let size = raw.len();
            let text = format!("It has {size} bytes, which is a lot for a key. Take it?");
            if size > LARGE && !self.agrees("photoid.jpeg.size", &text)? {
                continue;
            }
            break raw;
        };
        let mut head = vec![0x10, 0, 1, 1];
        head.resize(16, 0);
        let mut subs = bu_pgp::sign::Subs::default();
        subs.add(1, &[head, raw].concat());
        let own = User {
            is_name: false,
            name: subs.0,
            sigs: Vec::new(),
        };
        self.put_user(work, own)
    }
    fn end_names(&self, work: &mut Work) -> Result<bool> {
        let state = self.state(&work.block);
        let mut marked = Work::marked(&work.names);
        if marked.is_empty() {
            return self.wants("Mark at least one name with uid first.");
        }
        marked.retain(|at| {
            let gone = state.users[*at].revoked.is_some();
            if gone {
                let name = shown(&work.block.users[*at].told());
                self.con
                    .log(format_args!("user ID \"{name}\" is already revoked"));
            }
            !gone
        });
        if marked.is_empty()
            || !self.agrees("keyedit.revoke.uid.okay", "Take the marked names back?")?
        {
            return Ok(false);
        }
        let Some((code, text)) = self.why_back("name")? else {
            return Ok(false);
        };
        self.signing(&mut work.block, |block, by| {
            for at in marked {
                let why = (code, text.as_bytes());
                let sig = certify::end_name(block, by, &block.users[at], why)?;
                block.users[at].sigs.insert(0, sig);
            }
            Ok(())
        })?;
        work.names.fill(false);
        work.settle();
        Ok(true)
    }
    fn delete_names(&self, work: &mut Work) -> Result<bool> {
        let marked = Work::marked(&work.names);
        let state = self.state(&work.block);
        if marked.is_empty() {
            return self.wants("Mark at least one name with uid first.");
        }
        let left = (0..state.users.len()).filter(|own| !marked.contains(own));
        let left: Vec<usize> = left.collect();
        if left.is_empty() {
            return self.wants("You can't delete the last user ID!");
        }
        if !self.agrees("keyedit.remove.uid.okay", "Delete the marked names?")? {
            return Ok(false);
        }
        keep(&mut work.block.users, &left);
        work.names.clear();
        work.settle();
        Ok(true)
    }

    fn add_subkey(&mut self, work: &mut Work) -> Result<bool> {
        let Some((from, usage, _)) = self.ask_kind(true)? else {
            return Ok(false);
        };
        self.with_subkey_from(work, from, usage)
    }
    fn with_subkey_from(
        &self,
        work: &mut Work,
        from: generate::Source,
        usage: u8,
    ) -> Result<bool> {
        let created = generate::time();
        let Some(end) = self.ask_end(created)? else {
            return Ok(false);
        };
        let own = self.new_subkey(&work.block, from, (created, usage, end))?;
        let print = own.key.hex();
        let mut keys = work.block.keys();
        if keys.any(|one| one.fingerprint == own.key.fingerprint) {
            return self.wants("The key has this subkey already.");
        }
        drop(keys);
        work.block.subkeys.push(own);
        work.settle();
        self.con.status(format!("KEY_CREATED S {print}"));
        Ok(true)
    }
    /// The marked subkey, or None for the primary key. An error where more of them are marked.
    fn one_key(&self, work: &Work) -> Result<Option<usize>> {
        match Work::marked(&work.keys)[..] {
            [] => Ok(None),
            [own] => Ok(Some(own)),
            _ => Err(Failure::new("mark one subkey alone", OWN + 1)),
        }
    }
    fn move_key(&self, work: &mut Work) -> Result<bool> {
        let state = self.state(&work.block);
        let at = self.one_key(work)?;
        let (key, own) = match at {
            Some(at) => (&work.block.subkeys[at].key, &state.subkeys[at]),
            None => {
                let text = "No subkey is marked. Move the primary key?";
                if !self.agrees("keyedit.keytocard.use_primary", text)? {
                    return Ok(false);
                }
                (&work.block.primary, &state.primary)
            }
        };
        let place = self.to_card(key, own.usage)?;
        let Some(place) = place else { return Ok(false) };
        let key = key.clone();
        work.moved.push((key, place));
        self.person("The card has the key now. With save, the one on this computer goes away.");
        Ok(true)
    }
    /// Put the copy of a key that was made for a card into this one.
    fn key_from_file(&self, rest: &str) -> Result<bool> {
        if rest.is_empty() {
            return self.wants("usage: bkuptocard FILE");
        }
        let from = files::input(&OsString::from(rest), self.set.special);
        let from = from.map_err(|e| {
            let name = shown(rest.as_bytes());
            Failure::new(format!("can't open '{name}': {}", e.text), e.code)
        })?;
        let mut blocks = Blocks::new(Packets::new(from, true));
        let found = blocks.next()?;
        let Some(Found::Key(block, Some(secret))) = found else {
            return self.wants("There is no private key in this file.");
        };
        let key = &block.primary;
        let Some(own) = secret.iter().find(|own| own.key == *key) else {
            return self.wants("There is no private key in this file.");
        };
        let raw = match private::Part::read(key, &own.raw)? {
            private::Part::Open(own) => store::guarded(&own, b"")?,
            private::Part::Locked(own) => store::kept(key, &own)?,
            _ => return self.wants("There is no private key in this file."),
        };
        let usage = match key.algorithm {
            bu_pgp::algorithm::ECDH => ENCRYPTS,
            own => bu_pgp::algorithm::usage(own),
        };
        let Some(spot) = self.ask_place(key, usage)? else {
            return Ok(false);
        };
        self.into_card_from(key, &raw, &spot)?;
        Ok(false)
    }
    /// The primary key, or the marked subkeys, to which a change belongs.
    fn other_uses(&self, work: &mut Work) -> Result<bool> {
        let state = self.state(&work.block);
        let at = self.one_key(work)?;
        let key = at.map_or(&work.block.primary, |at| &work.block.subkeys[at].key);
        let now = at.map_or(&state.primary, |at| &state.subkeys[at]).usage;
        let mut can = bu_pgp::algorithm::usage(key.algorithm);
        if at.is_some() {
            can &= !CERTIFIES;
        }
        if now & (SIGNS | ENCRYPTS | AUTHENTICATES | CERTIFIES) == 0 {
            return self.wants("This key is for nothing that could change.");
        }
        let Some(own) = self.ask_uses(now, can)? else {
            return Ok(false);
        };
        if own == now {
            return Ok(false);
        }
        let change = Change::Uses(own);
        let Some(at) = at else {
            let state = self.state(&work.block);
            self.signing(&mut work.block, |block, by| {
                names_again(block, by, &state, |_, _| Some(change))?;
                direct_again(block, by, sub::FLAGS, change)
            })?;
            work.settle();
            return Ok(true);
        };
        let signs = own & SIGNS != 0 && now & SIGNS == 0;
        self.subkey_with(work, at, change, signs)
    }
    /// Sign a subkey again, which signs for its key as well where it has to.
    fn subkey_with(
        &self,
        work: &mut Work,
        at: usize,
        change: Change<'_>,
        signs: bool,
    ) -> Result<bool> {
        let state = self.state(&work.block);
        let own = &work.block.subkeys[at];
        let place = state.subkeys[at].own;
        let Some(place) = place else {
            return self.wants("The key does not answer for this subkey.");
        };
        let private = match signs {
            true => Some(self.private(&work.block, &own.key)?),
            false => None,
        };
        let new = self.signing(&mut work.block, |block, by| {
            let own = &block.subkeys[at];
            certify::subkey_again(block, by, own, &own.sigs[place], change, private.as_deref())
        })?;
        work.block.subkeys[at].sigs[place] = new;
        work.settle();
        Ok(true)
    }
    fn cross(&self, work: &mut Work) -> Result<bool> {
        let state = self.state(&work.block);
        let mut any = false;
        for at in 0..work.block.subkeys.len() {
            let own = &state.subkeys[at];
            let id = work.block.subkeys[at].key.long_id();
            if own.usage & SIGNS == 0 {
                self.person(format_args!("Subkey {id} does not sign, and needs nothing."));
            } else if own.cross == Cross::Good {
                self.person(format_args!("Subkey {id} has signed for its key already."));
            } else {
                any |= self.subkey_with(work, at, Change::First(false), true)?;
            }
        }
        Ok(any)
    }
    fn other_end(&self, work: &mut Work, rest: &str) -> Result<bool> {
        let marked = Work::marked(&work.keys);
        self.person(match marked.len() {
            0 => "When does the primary key end?",
            1 => "When does the marked subkey end?",
            _ => "When do the marked subkeys end?",
        });
        let now = generate::time();
        let end = match rest {
            "" => self.ask_end(now)?,
            own => Some(generate::end(own, now)?),
        };
        let Some(end) = end else { return Ok(false) };
        let end = end.map(|own| now.saturating_add(own));
        let state = self.state(&work.block);
        let keys = &work.block.subkeys;
        let marked = marked.iter().map(|at| keys[*at].key.fingerprint.clone());
        let marked: Vec<_> = marked.collect();
        self.signing(&mut work.block, |block, by| match marked.is_empty() {
            true => ends(block, by, &state, end),
            false => subkey_ends(block, by, &state, &marked, end),
        })?;
        work.settle();
        Ok(true)
    }
    fn end_keys(&self, work: &mut Work) -> Result<bool> {
        let state = self.state(&work.block);
        let mut marked = Work::marked(&work.keys);
        marked.retain(|at| state.subkeys[*at].revoked.is_none());
        let whole = Work::marked(&work.keys).is_empty();
        if whole && state.primary.revoked.is_some() || !whole && marked.is_empty() {
            return self.wants("It is revoked already.");
        }
        let text = match whole {
            true => "Take the whole key back?",
            false => "Take the marked subkeys back?",
        };
        if !self.agrees("keyedit.revoke.subkey.okay", text)? {
            return Ok(false);
        }
        let Some((code, text)) = self.why_back("key")? else {
            return Ok(false);
        };
        self.signing(&mut work.block, |block, by| {
            if whole {
                let sig = certify::end(&block.primary, by, code, text.as_bytes())?;
                block.direct.insert(0, sig);
            }
            for at in marked {
                let why = (code, text.as_bytes());
                let sig = certify::end_subkey(block, by, &block.subkeys[at], why)?;
                block.subkeys[at].sigs.insert(0, sig);
            }
            Ok(())
        })?;
        work.keys.fill(false);
        work.settle();
        Ok(true)
    }
    fn delete_keys(&self, work: &mut Work) -> Result<bool> {
        let marked = Work::marked(&work.keys);
        if marked.is_empty() {
            return self.wants("Mark at least one subkey with key first.");
        }
        let text = "Delete the marked subkeys? What is encrypted to them stays closed.";
        if !self.agrees("keyedit.remove.subkey.okay", text)? {
            return Ok(false);
        }
        let left = (0..work.keys.len()).filter(|own| !marked.contains(own));
        let left: Vec<usize> = left.collect();
        keep(&mut work.block.subkeys, &left);
        work.keys.clear();
        work.settle();
        Ok(true)
    }

    /// Whoever may take the key back beside its owner (RFC 9580, 5.2.3.23).
    fn add_revoker(&self, work: &mut Work, rest: &str) -> Result<bool> {
        let secret = rest == "sensitive";
        let text = "Who may take this key back? A key ID, a fingerprint, or a name: ";
        let own = self.line("keyedit.add_revoker", text)?;
        let Some(own) = own.filter(|own| !own.is_empty()) else {
            return Ok(false);
        };
        let found = Who::read(own.as_bytes()).ok();
        let found = found.and_then(|own| Some(self.rings.find(&own)?.0.clone()));
        let Some(found) = found else {
            let own = shown(own.as_bytes());
            return self.wants(&format!("key \"{own}\" not found: No public key"));
        };
        let key = &found.primary;
        if key.fingerprint == work.block.primary.fingerprint {
            return self.wants("A key can take itself back already.");
        }
        let state = self.state(&work.block);
        if state.revokers.iter().any(|own| own.0 == key.fingerprint) {
            return self.wants("This key may do so already.");
        }
        self.person(format_args!(
            "\n{}/{}  {}\n     {}\n",
            key.kind(),
            key.long_id(),
            shown(&found.name(&self.state(&found))),
            grouped(&key.fingerprint)
        ));
        let text = "Nobody can undo this. May this key take yours back?";
        if !self.agrees("keyedit.add_revoker.okay", text)? {
            return Ok(false);
        }
        self.signing(&mut work.block, |block, by| {
            let print = &key.fingerprint;
            let sig = certify::revoker(by, generate::time(), print, key.algorithm, secret)?;
            block.direct.push(sig);
            Ok(())
        })?;
        work.settle();
        Ok(true)
    }
    fn add_shared(&self, work: &mut Work, rest: &str) -> Result<bool> {
        let own = match rest {
            "" => {
                let text = "The fingerprint of the subkey that decrypts as well: ";
                self.line("keyedit.addadsk", text)?.unwrap_or_default()
            }
            own => own.to_owned(),
        };
        if own.is_empty() {
            return Ok(false);
        }
        let key = self.shared_key(&work.block, own.as_bytes())?;
        let sub = self.shared_subkey(&work.block, key)?;
        work.block.subkeys.push(sub);
        work.settle();
        Ok(true)
    }
    /// The encryption subkey of somebody that is to open the messages for a key as well.
    pub fn shared_key(&self, block: &Keyblock, name: &[u8]) -> Result<PublicKey> {
        let name: Vec<u8> = name.iter().copied().filter(|b| *b != b' ').collect();
        let print = unhex(&name).filter(|own| own.len() >= 20);
        let print = print.ok_or_else(|| {
            let own = shown(&name);
            Failure::new(format!("\"{own}\" is not a fingerprint"), OWN + 88)
        })?;
        if block.keys().any(|own| own.fingerprint == print) {
            let own = shown(&name);
            let text = format!("\"{own}\" is a part of this key already");
            return Err(Failure::new(text, OWN + 1));
        }
        // Another key may let this one read along already, which says nothing about it.
        let mut why = Failure::no_key();
        for own in self.rings.keys() {
            let Some(at) = own.keys().position(|own| own.fingerprint == print) else {
                continue;
            };
            let state = self.state(own);
            why = Failure::new("Unusable public key", 53);
            let Some(at) = at.checked_sub(1) else { continue };
            let sub = &state.subkeys[at];
            if sub.valid
                && sub.usage & ENCRYPTS != 0
                && sub.revoked.is_none()
                && !sub.is_expired(self.rules.now)
                && state.primary.revoked.is_none()
            {
                return Ok(own.subkeys[at].key.clone());
            }
        }
        Err(why)
    }
    pub fn shared_subkey(&self, block: &Keyblock, key: PublicKey) -> Result<Subkey> {
        let mut copy = block.clone();
        let sig = self.signing(&mut copy, |block, by| {
            certify::shared(block, by, &key, None)
        })?;
        Ok(Subkey {
            key,
            sigs: vec![sig],
        })
    }

    /// What the owner of a key likes others to use.
    fn likings(&self, work: &Work, short: bool) {
        let state = self.state(&work.block);
        for at in work.some_names() {
            let user = &work.block.users[at];
            self.person(format_args!("({})  {}", at + 1, shown(&user.told())));
            let Some(sig) = state.users[at].own.map(|own| &user.sigs[own]) else {
                continue;
            };
            let own = Likes::of(sig);
            if short {
                self.person(format_args!("     {}", own.short()));
                continue;
            }
            self.person(own.told());
            if let Some(own) = sig.sub(sub::KEYSERVER) {
                self.person(format_args!("     Keyserver: {}", shown(own)));
            }
            for own in notes(sig) {
                self.person(format_args!("     Notation: {}", told(&own)));
            }
        }
        self.person("");
    }
    fn other_likes(&self, work: &mut Work, rest: &str) -> Result<bool> {
        let likes = match rest {
            "" => Some(self.likes()?),
            own => Likes::read(own),
        };
        let Some(likes) = likes else {
            let own = shown(rest.as_bytes());
            return self.wants(&format!("there is something unknown in \"{own}\""));
        };
        self.person("The key will say that you like this:");
        self.person(likes.told());
        let text = match Work::marked(&work.names).is_empty() {
            true => "Change this for all names?",
            false => "Change this for the marked names?",
        };
        if !self.agrees("keyedit.setpref.okay", text)? {
            return Ok(false);
        }
        let some = work.some_names();
        self.names_with(work, |at, _| {
            some.contains(&at).then_some(Change::Likes(&likes))
        })
    }
    fn other_server(&self, work: &mut Work, rest: &str) -> Result<bool> {
        let own = match rest {
            "" => {
                let text = "The address of the keyserver, or \"none\": ";
                self.line("keyedit.add_keyserver", text)?
            }
            own => Some(own.to_owned()),
        };
        let Some(own) = own.filter(|own| !own.is_empty()) else {
            return Ok(false);
        };
        let new = Some(&own[..]).filter(|own| !own.eq_ignore_ascii_case("none"));
        if new.is_some_and(|own| !own.contains(':') || own.contains(char::is_whitespace)) {
            return self.wants("could not parse keyserver URL");
        }
        let state = self.state(&work.block);
        let mut some = Vec::new();
        for at in work.some_names() {
            let user = &work.block.users[at];
            let sig = state.users[at].own.map(|own| &user.sigs[own]);
            let old = sig.and_then(|own| own.sub(sub::KEYSERVER));
            if old == new.map(str::as_bytes) {
                continue;
            }
            if let Some(old) = old {
                let (name, old) = (shown(&user.told()), shown(old));
                self.person(format_args!("\"{name}\" has the keyserver {old} now."));
                let text = match new {
                    Some(_) => "Put the new one in its place?",
                    None => "Delete it?",
                };
                if !self.agrees("keyedit.confirm_keyserver", text)? {
                    continue;
                }
            }
            some.push(at);
        }
        if some.is_empty() {
            return Ok(false);
        }
        self.names_with(work, |at, _| {
            some.contains(&at).then_some(Change::Server(new))
        })
    }
    fn other_notes(&self, work: &mut Work, rest: &str) -> Result<bool> {
        let own = match rest {
            "" => {
                let text = "A notation name@domain=value, one to delete with - in front, or \"none\": ";
                self.line("keyedit.add_notation", text)?
            }
            own => Some(own.to_owned()),
        };
        let Some(own) = own.filter(|own| !own.is_empty()) else {
            return Ok(false);
        };
        let gone = own.strip_prefix('-');
        let all_go = own.eq_ignore_ascii_case("none");
        let new = match gone.is_some() || all_go {
            true => None,
            false => match crate::options::notation(own.as_bytes()) {
                Ok(own) => Some(own),
                Err(why) => return self.wants(why),
            },
        };
        let goes = |one: &Note| {
            let same = |own: &str| told(one) == own || one.name == own.as_bytes();
            all_go || gone.is_some_and(same)
        };
        let state = self.state(&work.block);
        let mut some = Vec::new();
        for at in work.some_names() {
            let user = &work.block.users[at];
            let Some(sig) = state.users[at].own.map(|own| &user.sigs[own]) else {
                continue;
            };
            let old = notes(sig);
            let name = shown(&user.told());
            let mut left: Vec<Note> = old.iter().filter(|own| !goes(own)).cloned().collect();
            if let Some(new) = &new {
                if old.iter().any(|own| told(own) == told(new)) {
                    self.person(format_args!("\"{name}\" has this note already."));
                    continue;
                }
                left.push(new.clone());
            } else {
                if left.len() == old.len() {
                    self.person(format_args!("\"{name}\" has no such note."));
                    continue;
                }
                self.person(format_args!("\"{name}\" has these notes, which go:"));
                for own in old.iter().filter(|own| goes(own)) {
                    self.person(format_args!("     {}", told(own)));
                }
                if !self.agrees("keyedit.confirm_notation", "Delete them?")? {
                    continue;
                }
            }
            some.push((at, left));
        }
        if some.is_empty() {
            return Ok(false);
        }
        self.names_with(work, |at, _| {
            let own = some.iter().find(|own| own.0 == at)?;
            Some(Change::Notes(&own.1))
        })
    }
    fn cleaner(&self, work: &mut Work, minimal: bool) -> Result<bool> {
        let state = self.state(&work.block);
        let mut new = work.block.clone();
        clean(self, &mut new, &state, minimal);
        let marked = work.some_names();
        let mut any = false;
        for (at, user) in work.block.users.iter_mut().enumerate() {
            if !marked.contains(&at) {
                continue;
            }
            let own = new.users.iter().find(|own| own.name == user.name);
            // Without a word of the owner, there is nothing to tell what counts.
            let Some(own) = own else { continue };
            let name = shown(&user.told());
            match user.sigs.len() - own.sigs.len() {
                0 => self.person(format_args!("\"{name}\" has nothing that could go.")),
                1 => self.person(format_args!("\"{name}\" has one signature less.")),
                own => self.person(format_args!("\"{name}\" has {own} signatures less.")),
            }
            any |= own.sigs.len() < user.sigs.len();
            user.sigs.clone_from(&own.sigs);
        }
        if any {
            work.settle();
        }
        Ok(any)
    }
    /// Put a private key that a file has into the card, by way of the agent. What the agent had of
    /// it before is there again if this fails.
    fn into_card_from(&self, key: &PublicKey, raw: &[u8], spot: &Spot) -> Result<()> {
        let kept = self.store.read(key)?;
        let path = self.store.path(&key.keygrip().unwrap_or_default());
        let before = match &kept {
            Some(own) if matches!(own.form, Form::Card(_)) => {
                let old = some_of(&path)?;
                self.store.put(key, raw, Over::Same(&own.print))?;
                Some(old)
            }
            Some(_) => return Err(Failure::new("the key is on this computer already", OWN + 1)),
            None => {
                self.store.put(key, raw, Over::Nothing)?;
                None
            }
        };
        let done = self.put_in(key, spot);
        if let Err(e) = done {
            match before {
                Some(old) => drop(generate::private_file(&path, &old)),
                None => drop(self.store.remove(key)),
            }
            return Err(e);
        }
        self.only_in_card(key, spot.place)
    }

    /// --quick-add-adsk: let a subkey of somebody else open what is encrypted to a key.
    pub fn quick_share(&mut self, operands: &[OsString]) -> Result<()> {
        let [name, other] = operands else {
            return Err(self.usage("--quick-add-adsk FINGERPRINT ADSK-FINGERPRINT"));
        };
        let Ok(block) = self.by_print(name, "keyedit.addadsk") else {
            return Ok(());
        };
        let fails = |own: &Self, e: Failure| match e.code {
            crate::STOPPED => Err(e),
            code => {
                own.con.error(&e.text);
                let word = match code {
                    53 | 9 => "add_adsk",
                    _ => "keyedit.addadsk",
                };
                own.con.status(format!("ERROR {word} {code}"));
                Ok(())
            }
        };
        if self.state(&block).primary.revoked.is_some() {
            let e = Failure::new("the key is revoked", OWN + 94);
            return fails(self, e);
        }
        let own = self.shared_key(&block, other.as_encoded_bytes());
        let own = own.and_then(|own| self.shared_subkey(&block, own));
        let own = match own {
            Ok(own) => own,
            Err(e) => return fails(self, e),
        };
        self.altered(&block.primary.fingerprint, |_, block| {
            block.subkeys.push(own);
            Ok(())
        })
    }
}
/// The signatures of a key over itself alone, where they say something of this kind.
fn direct_again(
    block: &mut Keyblock,
    by: &Owner<'_>,
    kind: u8,
    change: Change<'_>,
) -> Result<()> {
    for at in 0..block.direct.len() {
        let old = &block.direct[at];
        if old.class == 0x1f && block.is_own(old) && old.sub(kind).is_some() {
            block.direct[at] = certify::key_again(block, by, old, change)?;
        }
    }
    Ok(())
}
fn keep<T>(all: &mut Vec<T>, left: &[usize]) {
    let mut at = 0;
    all.retain(|_| {
        at += 1;
        left.contains(&(at - 1))
    });
}
/// The notes in a signature.
fn notes(sig: &Signature) -> Vec<Note> {
    let all = sig.notations().map(|own| Note {
        critical: own.critical,
        name: own.name.to_vec(),
        text: own.value.to_vec(),
    });
    all.collect()
}
fn told(own: &Note) -> String {
    let front = if own.critical { "!" } else { "" };
    format!("{front}{}={}", shown(&own.name), shown(&own.text))
}
/// A file with a limit.
fn some_of(path: &std::path::Path) -> Result<Vec<u8>> {
    let mut raw = Vec::new();
    let from = std::fs::File::open(path)?;
    from.take(LARGEST).read_to_end(&mut raw)?;
    Ok(raw)
}
