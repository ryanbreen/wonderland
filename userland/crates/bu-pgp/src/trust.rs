//! How far the owner of a home folder trusts the owners of other keys, and which names on keys
//! can be believed because of that. The file has records of 40 bytes: the first with the settings,
//! 29 with a table by the first byte of a fingerprint, and then one for each key and each name.
//!
//! A change writes into the records that it is about, and puts new ones behind the others. All
//! the rest of the file stays as it was, whatever program wrote it.
use crate::{
    algorithm::Hash,
    key::PublicKey,
    keyblock::{merged, Keyblock, Part, Rules, State, User, Verdict, CERTIFIES},
    packet::Bytes,
    ring::{replace, Lock, Rings},
    say::{day, now, Console, Failure, Result},
    signature::{mailbox, sub, Signature},
};
use bu_regex::{Options, Regex};
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
    fs::OpenOptions,
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    rc::Rc,
};

/// How far a name or an owner is trusted, as the file has it.
pub mod level {
    pub const UNKNOWN: u8 = 0;
    pub const EXPIRED: u8 = 1;
    pub const UNDEFINED: u8 = 2;
    pub const NEVER: u8 = 3;
    pub const MARGINAL: u8 = 4;
    pub const FULL: u8 = 5;
    pub const ULTIMATE: u8 = 6;
}
pub fn letter(own: u8) -> char {
    match own {
        level::EXPIRED => 'e',
        level::UNDEFINED => 'q',
        level::NEVER => 'n',
        level::MARGINAL => 'm',
        level::FULL => 'f',
        level::ULTIMATE => 'u',
        _ => '-',
    }
}
pub fn word(own: u8) -> &'static str {
    match own {
        level::EXPIRED => "expired",
        level::UNDEFINED => "undefined",
        level::NEVER => "never",
        level::MARGINAL => "marginal",
        level::FULL => "full",
        level::ULTIMATE => "ultimate",
        _ => "unknown",
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Model {
    Pgp,
    Classic,
    Direct,
    Always,
}
impl Model {
    pub fn name(self) -> &'static str {
        match self {
            Self::Pgp => "pgp",
            Self::Classic => "classic",
            Self::Direct => "direct",
            Self::Always => "always",
        }
    }
}

const SIZE: usize = 40;
/// The records with the table, each with nine numbers of others.
const TABLE: usize = 29;
const PLACES: usize = 9;
/// How many numbers a list has room for, behind that of the next one.
const LIST: usize = 6;
#[derive(Clone, Debug, PartialEq)]
struct Row {
    /// The number of its record.
    at: usize,
    owner: u8,
    /// What the trust signatures of others make of it.
    lent: u8,
    names: Vec<Name>,
    /// Whether the list of names ends as it should.
    whole: bool,
}
#[derive(Clone, Debug, PartialEq)]
struct Name {
    at: usize,
    hash: Vec<u8>,
    level: u8,
    full: u8,
    marginal: u8,
}
/// A fingerprint as the file has it: the first 20 bytes of a long one.
fn cut(fingerprint: &[u8]) -> Vec<u8> {
    let mut own = fingerprint.to_vec();
    own.resize(20, 0);
    own
}
pub fn name_hash(user: &User) -> Vec<u8> {
    Hash(3).of(&[&user.name])
}

/// What the trust of owners gives: the names of each key that can be believed, the owners that
/// trust signatures make trusted, and until when.
struct Web {
    names: BTreeMap<Vec<u8>, Vec<Name>>,
    lent: HashMap<Vec<u8>, u8>,
    until: Option<u64>,
}

pub struct Trust {
    pub path: PathBuf,
    pub model: Model,
    /// How many keys must vouch for another one that are trusted a little, or fully, and how long
    /// the way from one's own key may be.
    pub marginals: u8,
    pub completes: u8,
    pub depth: u8,
    pub created: u32,
    /// When to look at everything again. 1 is at once, and 0 never.
    pub next: u32,
    /// The least care with which others have to look at a name.
    least: u8,
    /// Keys that are as good as one's own in every run, and in this one.
    trusted: HashSet<Vec<u8>>,
    lent: HashSet<Vec<u8>>,
    /// False where nothing may be written.
    pub writes: bool,
    /// The file as it was read.
    raw: Vec<u8>,
    rows: BTreeMap<Vec<u8>, Row>,
    /// The order of the rows in the file.
    order: Vec<Vec<u8>>,
    /// What this run found out, which the file may not have.
    web: Option<Web>,
    pub is_there: bool,
    /// The file has a key as one's own that this run does not take for that.
    foreign: bool,
}
fn bad() -> Failure {
    Failure::new("trustdb: invalid", 0)
}
/// What cannot be changed without a guess at what it means.
fn unknown() -> Failure {
    Failure::new("the trustdb has a form that cannot be changed", 0)
}
impl Trust {
    /// What a file says, or nothing where there is none. Without a model, that of the file counts.
    pub fn open(path: PathBuf, wanted: [Option<u8>; 3], model: Option<Model>) -> Result<Self> {
        let wanted: [u8; 3] = std::array::from_fn(|at| wanted[at].unwrap_or([3, 1, 5][at]));
        let mut own = Self {
            path,
            model: model.unwrap_or(Model::Pgp),
            marginals: wanted[0],
            completes: wanted[1],
            depth: wanted[2],
            created: now() as u32,
            next: 0,
            least: 2,
            trusted: HashSet::new(),
            lent: HashSet::new(),
            writes: true,
            raw: Vec::new(),
            rows: BTreeMap::new(),
            order: Vec::new(),
            web: None,
            is_there: false,
            foreign: false,
        };
        match std::fs::read(&own.path) {
            Ok(raw) => {
                if model.is_none() && raw.get(8) == Some(&0) {
                    own.model = Model::Classic;
                }
                own.fill(raw)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        Ok(own)
    }
    /// Take what a file has.
    fn fill(&mut self, raw: Vec<u8>) -> Result<()> {
        self.raw = raw;
        self.is_there = !self.raw.is_empty();
        self.parse()?;
        self.weigh();
        Ok(())
    }
    /// Whether what the file says of the names still holds for this run.
    fn weigh(&mut self) {
        if !self.is_there {
            return;
        }
        let mut names = self.rows.iter().flat_map(|(key, own)| {
            let is_own = self.is_own(key, own.owner);
            own.names.iter().map(move |own| (own.level, is_own))
        });
        // A name can only be one's own where the key is.
        self.foreign = names.any(|own| own == (level::ULTIMATE, false));
        let mine = self.trusted.iter().chain(&self.lent);
        let missing = mine.clone().any(|own| !self.has_mine(own));
        if missing {
            self.next = 1;
        }
    }
    /// The model and the numbers of this run, as the file has them.
    fn rules(&self) -> [u8; 4] {
        let model = u8::from(self.model != Model::Classic);
        [self.marginals, self.completes, self.depth, model]
    }
    /// The same as the last look at the keys left them.
    pub fn old_rules(&self) -> [u8; 4] {
        let own = self.raw.get(5..9).and_then(|own| own.try_into().ok());
        own.unwrap_or(self.rules())
    }
    /// Whether anything is found out from what keys say of each other.
    pub fn builds(&self) -> bool {
        matches!(self.model, Model::Pgp | Model::Classic)
    }
    /// Whether the file was made by other rules than those of this run, which may give other
    /// results.
    pub fn is_other(&self) -> bool {
        self.is_there && self.builds() && self.web.is_none() && self.old_rules() != self.rules()
    }
    /// Whether a key that was one's own is there and is no longer, for a reason of its own or not:
    /// a revoked one keeps the word that it had, and nobody goes by that.
    pub fn look_for_foreign(&mut self, rings: &Rings, rules: &Rules) {
        if !std::mem::take(&mut self.foreign) {
            return;
        }
        let find = |own: &[u8]| rings.key(own);
        let counts = |block: &Keyblock| {
            let key = cut(&block.primary.fingerprint);
            let row = self.rows.get(&key).filter(|own| !self.is_own(&key, own.owner));
            row.is_some_and(|own| own.names.iter().any(|own| own.level == level::ULTIMATE))
                && block.state(rules, &find, &Console::silent()).primary.revoked.is_none()
        };
        if rings.keys().any(counts) {
            self.next = 1;
        }
    }
    fn is_own(&self, key: &[u8], owner: u8) -> bool {
        owner & 15 == level::ULTIMATE || self.trusted.contains(key) || self.lent.contains(key)
    }
    /// Whether the last look at the keys knew that a key is one's own.
    fn has_mine(&self, key: &[u8]) -> bool {
        let row = self.rows.get(key);
        row.is_some_and(|own| own.names.iter().any(|own| own.level == level::ULTIMATE))
    }
    /// Take a key for one's own, in every run or in this one alone. True where this is news.
    pub fn add_mine(&mut self, fingerprint: &[u8], always: bool) -> bool {
        let key = cut(fingerprint);
        let new = !self.has_mine(&key);
        if always {
            self.trusted.insert(key);
        } else if !self.is_own(&key, self.owner(fingerprint)) {
            self.lent.insert(key);
        }
        self.weigh();
        new
    }
    fn number(&self, at: usize) -> usize {
        let own = self.raw.get(at..).and_then(|own| Bytes(own).word());
        own.unwrap_or(0) as usize
    }
    fn record(&self, at: usize) -> Option<&[u8]> {
        self.raw.get(at.checked_mul(SIZE)?..)?.get(..SIZE)
    }
    fn parse(&mut self) -> Result<()> {
        self.rows.clear();
        self.order.clear();
        self.web = None;
        if self.raw.is_empty() {
            return Ok(());
        }
        if self.raw.len() < SIZE || !self.raw.starts_with(b"\x01gpg\x03") {
            self.is_there = false;
            return Err(bad());
        }
        self.least = self.raw[9];
        self.created = self.number(12) as u32;
        self.next = self.number(16) as u32;
        let count = self.raw.len() / SIZE;
        for at in 1..count {
            let Some([12, _, own @ ..]) = self.record(at) else {
                continue;
            };
            let (key, owner, lent) = (own[..20].to_vec(), own[20], own[22]);
            let mut names = Vec::new();
            let mut next = self.number(at * SIZE + 26);
            // A list that leads back into itself ends as well.
            while next != 0 && names.len() < count {
                let Some([13, _, own @ ..]) = self.record(next) else {
                    break;
                };
                names.push(Name {
                    at: next,
                    hash: own[..20].to_vec(),
                    level: own[20],
                    full: own[25],
                    marginal: own[26],
                });
                next = self.number(next * SIZE + 23);
            }
            let whole = next == 0;
            let row = Row {
                at,
                owner,
                lent,
                names,
                whole,
            };
            // Of two for the same key, the one that the table leads to counts.
            if !self.rows.contains_key(&key) {
                self.order.push(key.clone());
                self.rows.insert(key, row);
            } else if self.place(&key).is_ok_and(|own| own.0 == Some(at)) {
                self.rows.insert(key, row);
            }
        }
        Ok(())
    }
    /// The record that the table leads to for a key, or where the number of a new one goes, and
    /// what is in this place now.
    fn place(&self, key: &[u8]) -> Result<(Option<usize>, usize, usize)> {
        let mut table = self.number(36);
        for digit in key {
            let digit = usize::from(*digit);
            let (own, at) = (table + digit / PLACES, digit % PLACES);
            if self.record(own).is_none_or(|own| own[0] != 10) {
                return Err(unknown());
            }
            let place = own * SIZE + 2 + 4 * at;
            let there = self.number(place);
            if there == 0 {
                return Ok((None, place, 0));
            }
            match self.record(there) {
                Some([10, ..]) => table = there,
                Some([12, _, own @ ..]) => {
                    let is_it = own[..20] == *key;
                    return Ok((is_it.then_some(there), place, there));
                }
                Some([11, ..]) => return self.listed(key, there),
                _ => return Err(unknown()),
            }
        }
        Err(unknown())
    }
    /// The same within a list. A place in front of the first number stands for a new list.
    fn listed(&self, key: &[u8], first: usize) -> Result<(Option<usize>, usize, usize)> {
        let (mut list, mut free) = (first, None);
        for _ in 0..self.raw.len() / SIZE {
            if self.record(list).is_none_or(|own| own[0] != 11) {
                return Err(unknown());
            }
            for at in 0..LIST {
                let place = list * SIZE + 6 + 4 * at;
                let there = self.number(place);
                if there == 0 {
                    free = free.or(Some(place));
                } else if self.record(there).is_some_and(|own| own[2..22] == *key) {
                    return Ok((Some(there), place, there));
                }
            }
            match self.number(list * SIZE + 2) {
                0 => return Ok((None, free.unwrap_or(list * SIZE + 2), 0)),
                next => list = next,
            }
        }
        Err(unknown())
    }
    /// A new record behind all others.
    fn append(&mut self, front: &[u8]) -> Result<usize> {
        if self.raw.len() % SIZE != 0 {
            return Err(unknown());
        }
        let at = self.raw.len() / SIZE;
        self.raw.extend(front);
        self.raw.resize((at + 1) * SIZE, 0);
        Ok(at)
    }
    fn put(&mut self, at: usize, raw: &[u8]) {
        if let Some(own) = self.raw.get_mut(at..at + raw.len()) {
            own.copy_from_slice(raw);
        }
    }
    fn put_number(&mut self, at: usize, number: usize) -> Result<()> {
        let own = u32::try_from(number).map_err(|_| unknown())?;
        self.put(at, &own.to_be_bytes());
        Ok(())
    }
    /// The record of a key, which is made where it is missing.
    fn row(&mut self, key: &[u8]) -> Result<usize> {
        if let Some(own) = self.rows.get(key) {
            return Ok(own.at);
        }
        let (own, place, there) = self.place(key)?;
        if own.is_some() {
            return Err(unknown());
        }
        let at = self.append(&[&[12, 0], key].concat())?;
        if there != 0 {
            // Two keys in one place make a list.
            let list = self.append(&[11, 0])?;
            self.put_number(list * SIZE + 6, there)?;
            self.put_number(list * SIZE + 10, at)?;
            self.put_number(place, list)?;
        } else if place % SIZE == 2 && self.raw[place - 2] == 11 {
            let list = self.append(&[11, 0])?;
            self.put_number(list * SIZE + 6, at)?;
            self.put_number(place, list)?;
        } else {
            self.put_number(place, at)?;
        }
        self.order.push(key.to_vec());
        let row = Row {
            at,
            owner: 0,
            lent: 0,
            names: Vec::new(),
            whole: true,
        };
        self.rows.insert(key.to_vec(), row);
        Ok(at)
    }
    /// What the names of a key are worth. Those that nobody has a word on are worth nothing.
    fn put_names(&mut self, key: &[u8], new: &[Name]) -> Result<()> {
        let at = self.row(key)?;
        let Row { names, whole, .. } = self.rows[key].clone();
        for own in &names {
            let fits = new.iter().find(|one| one.hash == own.hash);
            let worth = fits.map_or([0; 3], |own| [own.level, own.full, own.marginal]);
            self.put(own.at * SIZE + 22, &worth[..1]);
            self.put(own.at * SIZE + 27, &worth[1..]);
        }
        let mut last = names
            .last()
            .map_or(at * SIZE + 26, |own| own.at * SIZE + 23);
        let mut there: Vec<&[u8]> = names.iter().map(|own| &own.hash[..]).collect();
        for own in new {
            if there.contains(&&own.hash[..]) {
                continue;
            }
            there.push(&own.hash);
            if !whole {
                return Err(unknown());
            }
            let front = [&[13, 0], &own.hash[..], &[own.level, 0, 0, 0, 0]].concat();
            let next = self.append(&[&front[..], &[own.full, own.marginal]].concat())?;
            self.put_number(last, next)?;
            last = next * SIZE + 23;
        }
        Ok(())
    }
    /// Make the file, unless there is one.
    pub fn make(&mut self, con: &Console) -> Result<()> {
        if self.is_there {
            return Ok(());
        }
        if !self.writes {
            return self.fill(self.fresh());
        }
        let mut to = OpenOptions::new();
        match to.write(true).create_new(true).mode(0o600).open(&self.path) {
            Ok(mut file) => {
                file.write_all(&self.fresh())?;
                self.fill(self.fresh())?;
                let shown = crate::say::shown(self.path.as_os_str().as_encoded_bytes());
                con.info(format_args!("{shown}: trustdb created"));
            }
            // It may be empty, or somebody else's who was faster.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => self.change(|_| Ok(()))?,
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }
    /// A file that says nothing about any key.
    fn fresh(&self) -> Vec<u8> {
        let mut own = b"\x01gpg\x03".to_vec();
        own.extend(self.rules());
        own.extend([self.least, 0, 0]);
        own.extend((now() as u32).to_be_bytes());
        own.extend([0; 20]);
        own.extend(1_u32.to_be_bytes());
        for _ in 0..TABLE {
            own.push(10);
            own.resize(own.len() + SIZE - 1, 0);
        }
        own
    }
    /// Read the file again under its lock.
    fn locked(&mut self) -> Result<Lock> {
        let lock = Lock::new(&self.path)?;
        let mut raw = Vec::new();
        lock.file().read_to_end(&mut raw)?;
        self.fill(raw)?;
        Ok(lock)
    }
    /// Change the file under its lock.
    fn change(&mut self, how: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let lock = match self.writes {
            true => Some(self.locked()?),
            false => None,
        };
        self.edited(lock, how)
    }
    /// The same with the lock at hand. After an error, everything is as it was.
    fn edited(
        &mut self,
        lock: Option<Lock>,
        how: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let old = self.raw.clone();
        if old.is_empty() {
            self.raw = self.fresh();
            self.parse()?;
        }
        let mut done = how(self);
        if done.is_ok() && lock.is_some() && self.raw != old {
            done = replace(&self.path, &self.raw)
                .map(drop)
                .map_err(Failure::from);
        }
        if done.is_err() {
            self.raw = old;
        }
        let raw = std::mem::take(&mut self.raw);
        self.fill(raw)?;
        done
    }
    pub fn owner(&self, fingerprint: &[u8]) -> u8 {
        let key = cut(fingerprint);
        if self.trusted.contains(&key) || self.lent.contains(&key) {
            return level::ULTIMATE;
        }
        self.rows.get(&key).map_or(0, |own| own.owner)
    }
    /// The same with what trust signatures lend, which counts where it is more.
    pub fn trusted(&self, fingerprint: &[u8]) -> u8 {
        let own = self.owner(fingerprint);
        let key = cut(fingerprint);
        let lent = match &self.web {
            Some(web) => web.lent.get(&key).copied(),
            None => self.rows.get(&key).map(|own| own.lent),
        };
        own & 0xf0 | (own & 15).max(lent.unwrap_or(0) & 15)
    }
    /// What the file has for a key, which may be nothing.
    pub fn given(&self, fingerprint: &[u8]) -> Option<u8> {
        self.rows.get(&cut(fingerprint)).map(|own| own.owner)
    }
    /// All that was given, in the order of the file: each fingerprint with its number.
    pub fn owners(&self) -> impl Iterator<Item = (&[u8], u8)> {
        let own = self
            .order
            .iter()
            .map(|own| (&own[..], self.rows[own].owner));
        own.filter(|own| own.1 != 0)
    }
    /// Give keys another ownertrust.
    pub fn set_owners(&mut self, all: &[(Vec<u8>, u8)]) -> Result<()> {
        self.change(|own| {
            for (print, owner) in all {
                let at = own.row(&cut(print))?;
                own.put(at * SIZE + 22, &[*owner]);
            }
            own.put_number(16, 1)
        })
    }
    /// What others say of a key may have changed.
    pub fn set_stale(&mut self) -> Result<()> {
        match self.is_there {
            true => self.change(|own| own.put_number(16, 1)),
            false => Ok(()),
        }
    }
    pub fn is_stale(&self, now: u64) -> bool {
        self.is_other() || self.next != 0 && u64::from(self.next) <= now
    }
    /// How far the name of a key can be believed.
    pub fn name(&self, block: &Keyblock, at: usize) -> u8 {
        match self.model {
            Model::Direct => return self.owner(&block.primary.fingerprint) & 15,
            // Nobody looked.
            Model::Always => return level::UNKNOWN,
            _ => {}
        }
        let key = cut(&block.primary.fingerprint);
        let names = match &self.web {
            Some(own) => own.names.get(&key),
            None => self.rows.get(&key).map(|own| &own.names),
        };
        let hash = name_hash(&block.users[at]);
        let own = names.and_then(|own| own.iter().find(|own| own.hash == hash));
        own.map_or(level::UNKNOWN, |own| own.level)
    }
    /// The same for the key: as far as its best name.
    pub fn key(&self, block: &Keyblock, state: &State) -> u8 {
        if self.model == Model::Direct {
            return self.owner(&block.primary.fingerprint) & 15;
        }
        let own = (0..block.users.len()).filter(|at| state.users[*at].revoked.is_none());
        own.map(|at| self.name(block, at)).max().unwrap_or(0)
    }
    /// A line for each record of the file, for a person who looks for a mistake in it.
    pub fn records(&self) -> impl Iterator<Item = String> + '_ {
        let all = self.raw.chunks_exact(SIZE).enumerate();
        all.map(|(at, own)| {
            let word = |at: usize| Bytes(&own[at..]).word().unwrap_or(0);
            let words = |from: usize, count: usize| {
                let all = (0..count).map(|own| word(from + 4 * own).to_string());
                all.collect::<Vec<_>>().join(" ")
            };
            let front = format!("rec {at:5}, ");
            front
                + &match own[0] {
                    0 => "blank".to_owned(),
                    1 => format!(
                        "version, td={}, f={}, m/c/d={}/{}/{} tm={} mcl={} nc={} ({})",
                        word(36),
                        word(20),
                        own[5],
                        own[6],
                        own[7],
                        own[8],
                        own[9],
                        word(16),
                        day(word(16).into())
                    ),
                    10 => format!("htbl, {}", words(2, PLACES)),
                    11 => format!("hlst, next={}, {}", word(2), words(6, LIST)),
                    12 => format!(
                        "trust {}, ot={}, d={}, vl={}, mo={}, f={:02x}",
                        crate::say::hex(&own[2..22]),
                        own[22],
                        own[23],
                        word(26),
                        own[24],
                        own[25]
                    ),
                    13 => format!(
                        "valid {}, v={}, next={}, f={}, m={}",
                        crate::say::hex(&own[2..22]),
                        own[22],
                        word(23),
                        own[27],
                        own[28]
                    ),
                    254 => format!("free, next={}", word(2)),
                    kind => format!("unknown type {kind}"),
                }
        })
    }
    /// Whether anything here is trusted without a question.
    fn has_ultimate(&self) -> bool {
        let mut rows = self.rows.values();
        !self.trusted.is_empty()
            || !self.lent.is_empty()
            || rows.any(|own| own.owner & 15 == level::ULTIMATE)
    }
    /// Find out again which names can be believed, and write it down for the next run, unless this
    /// one takes keys for one's own that the next one does not. An error tells that this was not
    /// done.
    pub fn check(&mut self, rings: &Rings, rules: &Rules, con: &Console) -> Result<()> {
        let lock = match self.writes && self.lent.is_empty() {
            true => self.locked().map(Some),
            false => Ok(None),
        };
        let web = self.web(rings, rules, con);
        let next = web
            .until
            .map_or(0, |own| own.min(u64::from(u32::MAX)) as u32);
        let created = now() as u32;
        let done = match lock {
            Ok(Some(lock)) => self.edited(Some(lock), |own| {
                let rules = own.rules();
                own.put(5, &rules);
                own.put_number(12, created as usize)?;
                // Somebody may have changed a key since it was read.
                let next = if rings.are_current() { next } else { 1 };
                own.put_number(16, next as usize)?;
                let rows: Vec<_> = own.rows.keys().cloned().collect();
                for key in rows.iter().filter(|own| !web.names.contains_key(*own)) {
                    own.put_names(key, &[])?;
                }
                for (key, row) in &own.rows.clone() {
                    let lent = web.lent.get(key).copied().unwrap_or(0);
                    if row.lent != lent {
                        own.put(row.at * SIZE + 24, &[lent]);
                    }
                }
                let all = web.names.iter();
                all.into_iter()
                    .try_for_each(|(key, names)| own.put_names(key, names))
            }),
            own => own.map(drop),
        };
        (self.created, self.next) = (created, next);
        self.web = Some(web);
        done
    }
    /// Which names can be believed: those on one's own keys, and those that enough trusted keys
    /// vouch for.
    fn web(&self, rings: &Rings, rules: &Rules, con: &Console) -> Web {
        let quiet = Console::silent();
        let mut web = Web {
            names: BTreeMap::new(),
            lent: HashMap::new(),
            until: None,
        };
        if !self.has_ultimate() {
            con.info("no ultimately trusted keys found");
            return web;
        }
        let owners: Vec<_> = self.owners().filter(|own| own.1 & 15 == level::ULTIMATE).collect();
        for (print, _) in owners.iter().rev() {
            let mut keys = rings.keys();
            let Some(own) = keys.find(|own| cut(&own.primary.fingerprint) == **print) else {
                continue;
            };
            let state = own.state(rules, &|own| rings.key(own), &quiet);
            state.tell(own, rules, 0, con);
            if state.primary.is_expired(rules.now) {
                let id = own.primary.long_id();
                con.info(format_args!("Note: ultimately trusted key {id} expired"));
            }
        }
        con.info(format_args!(
            "marginals needed: {}  completes needed: {}  trust model: {}",
            self.marginals,
            self.completes,
            self.model.name()
        ));
        let find = |own: &[u8]| rings.key(own);
        // A key that is in several files is one key, with all that any of them has of it.
        let mut blocks: Vec<Cow<'_, Keyblock>> = Vec::new();
        let mut places: HashMap<&[u8], usize> = HashMap::new();
        for own in rings.keys() {
            match places.get(&own.primary.fingerprint[..]) {
                Some(at) => drop(merged(blocks[*at].to_mut(), own.clone())),
                None => {
                    places.insert(&own.primary.fingerprint, blocks.len());
                    blocks.push(Cow::Borrowed(own));
                }
            }
        }
        let states: Vec<State> = blocks
            .iter()
            .map(|own| own.state(rules, &find, &quiet))
            .collect();
        let owners = blocks.iter().map(|own| self.owner(&own.primary.fingerprint) & 15);
        let owners = owners.collect();
        let mut work = Vouching {
            trust: self,
            blocks: &blocks,
            states: &states,
            rules,
            quiet: &quiet,
            vouch: HashMap::new(),
            seen: RefCell::default(),
            owners,
            lent: vec![None; blocks.len()],
        };
        // What is known of each name so far.
        let mut names: Vec<Vec<Option<Name>>> = blocks
            .iter()
            .map(|own| vec![None; own.users.len()])
            .collect();
        let mut until: Option<u64> = None;
        let mut keep = |own: Option<u64>| until = [until, own].into_iter().flatten().min();
        let mut level: Vec<usize> = Vec::new();
        let mut done: HashSet<usize> = HashSet::new();
        for at in 0..blocks.len() {
            if work.owners[at] != level::ULTIMATE {
                continue;
            }
            done.insert(at);
            let state = &states[at];
            if state.primary.is_expired(rules.now) {
                let id = blocks[at].primary.long_id();
                con.info(format_args!("Note: ultimately trusted key {id} expired"));
                continue;
            }
            if state.primary.revoked.is_some() {
                continue;
            }
            keep(state.primary.expires);
            for (n, own) in state.users.iter().enumerate() {
                // A name that somebody else put on the key is none of one's own.
                if own.own.is_some() {
                    names[at][n] = Some(Name {
                        at: 0,
                        hash: name_hash(&blocks[at].users[n]),
                        level: level::ULTIMATE,
                        full: 0,
                        marginal: 0,
                    });
                }
            }
            level.push(at);
        }
        // The keys that vouch for others already.
        let mut vouches = done.clone();
        for depth in 0..usize::from(self.depth) {
            if level.is_empty() {
                break;
            }
            for at in &level {
                let id = blocks[*at].primary.id();
                work.vouch.entry(id).or_default().push(*at);
            }
            let mut signed = 0;
            let mut next = Vec::new();
            for at in 0..blocks.len() {
                let state = &states[at];
                if done.contains(&at)
                    || state.primary.revoked.is_some()
                    || state.primary.is_expired(rules.now)
                {
                    continue;
                }
                let (mut any, mut is_full, mut lent) = (false, false, None);
                for n in 0..blocks[at].users.len() {
                    // Each name counts for itself, and one that is believed stays so.
                    let is_done = names[at][n]
                        .as_ref()
                        .is_some_and(|own| own.level == level::FULL);
                    if is_done || state.users[n].revoked.is_some() {
                        continue;
                    }
                    let Some(Votes {
                        full,
                        marginal,
                        until: end,
                        lent: own,
                    }) = work.of(at, n)
                    else {
                        continue;
                    };
                    Lent::join(&mut lent, own);
                    any = true;
                    keep(end);
                    let level = match () {
                        () if full >= self.completes || marginal >= self.marginals => level::FULL,
                        () if full > 0 || marginal > 0 => level::MARGINAL,
                        () => level::UNDEFINED,
                    };
                    is_full |= level == level::FULL;
                    names[at][n] = Some(Name {
                        at: 0,
                        hash: name_hash(&blocks[at].users[n]),
                        level,
                        full,
                        marginal,
                    });
                }
                signed += usize::from(any);
                // What a key is worth stays as it was when it began to vouch.
                if !vouches.contains(&at) {
                    work.lent[at] = lent;
                }
                if is_full && vouches.insert(at) {
                    keep(state.primary.expires);
                    next.push(at);
                }
            }
            let count = |wanted: u8| level.iter().filter(|at| work.trust_in(**at) == wanted).count();
            con.info(format_args!(
                "depth: {depth}  valid: {:3}  signed: {signed:3}  trust: {}-, {}q, {}n, {}m, {}f, {}u",
                level.len(),
                count(0),
                count(2),
                count(3),
                count(4),
                count(5),
                count(6)
            ));
            level = next;
        }
        // Nobody goes on from the keys at the end of the way, whatever others make of them.
        for at in level {
            work.lent[at] = None;
        }
        if let Some(own) = until {
            con.info(format_args!("next trustdb check due at {}", day(own)));
        }
        web.until = until;
        for (own, names) in blocks.iter().zip(names) {
            let names: Vec<Name> = names.into_iter().flatten().collect();
            if !names.is_empty() {
                web.names.insert(cut(&own.primary.fingerprint), names);
            }
        }
        for (at, own) in blocks.iter().enumerate() {
            // Only a key that can be believed gets anything.
            if let Some(lent) = work.lent[at].as_ref().filter(|_| vouches.contains(&at)) {
                web.lent.insert(cut(&own.primary.fingerprint), lent.value);
            }
        }
        web
    }
}
/// What a trust signature makes of the owner of a key: somebody who may vouch for others.
#[derive(Clone)]
struct Lent {
    value: u8,
    /// How many steps the way from this key may have.
    depth: u8,
    /// For which names alone.
    limit: Option<Rc<Limit>>,
}
impl Lent {
    /// Of several, the last one counts, though with the limit that an earlier one had.
    fn join(own: &mut Option<Self>, next: Option<Self>) {
        if let Some(mut next) = next {
            next.limit = next.limit.or_else(|| own.take()?.limit);
            *own = Some(next);
        }
    }
}
/// The pattern of a trust signature. One that cannot be read fits no name.
struct Limit(Option<Regex>);
impl Limit {
    /// The syntax is that of RFC 9580, section 8: there are no intervals in it, and a backslash
    /// takes any meaning from the character behind it.
    fn new(raw: &[u8]) -> Self {
        let raw = raw.strip_suffix(b"\0").unwrap_or(raw);
        let mut own = Vec::new();
        let mut left = raw.iter().copied().enumerate();
        while let Some((at, one)) = left.next() {
            match one {
                b'\\' => {
                    let next = left.next().map_or(b'\\', |own| own.1);
                    if b"^.[]$()|*+?{}\\".contains(&next) {
                        own.push(b'\\');
                    }
                    own.push(next);
                }
                b'{' => own.extend(b"\\{"),
                b'[' => {
                    // A bracket at the front of a set is in it.
                    let front = 1 + usize::from(raw.get(at + 1) == Some(&b'^'));
                    let rest = raw.get(at + front + 1..).unwrap_or(&[]);
                    let end = rest.iter().position(|own| *own == b']');
                    let end = at + front + 1 + end.unwrap_or(rest.len());
                    own.extend(&raw[at..raw.len().min(end + 1)]);
                    left.by_ref().take(end - at).for_each(drop);
                }
                _ => own.push(one),
            }
        }
        let how = Options {
            icase: true,
            ..Options::default()
        };
        Self(Regex::new_bytes(&own, how).ok())
    }
    fn fits(&self, name: &[u8]) -> bool {
        // A name that is an address and no more is one all the same.
        let bare = !name.contains(&b'<') && mailbox(name).is_some();
        let whole = bare.then(|| [b"<", name, b">"].concat());
        let name = whole.as_deref().unwrap_or(name);
        let own = self.0.as_ref().map(|own| own.is_match_bytes(name));
        matches!(own, Some(Ok(true)))
    }
}
/// What the keys that vouch for a name give it: how many do so fully and a little, until when,
/// and what they make of the owner.
struct Votes {
    full: u8,
    marginal: u8,
    until: Option<u64>,
    lent: Option<Lent>,
}
/// Who vouches for whom.
struct Vouching<'a> {
    trust: &'a Trust,
    blocks: &'a [Cow<'a, Keyblock>],
    states: &'a [State],
    rules: &'a Rules,
    quiet: &'a Console,
    /// The keys that can vouch, by their key IDs.
    vouch: HashMap<[u8; 8], Vec<usize>>,
    /// What became of each signature by each key, which nobody has to find out twice: those on a
    /// name of a key, by their places.
    seen: RefCell<HashMap<(usize, usize, usize, usize), bool>>,
    /// The trust in the owner of each key that was given, and what others lend it.
    owners: Vec<u8>,
    lent: Vec<Option<Lent>>,
}
impl Vouching<'_> {
    fn trust_in(&self, at: usize) -> u8 {
        let lent = self.lent[at].as_ref().map_or(0, |own| own.value);
        self.owners[at].max(lent)
    }
    /// What a trust signature by a key that counts makes of the owner of another.
    fn lends(&self, by: usize, sig: &Signature) -> Option<Lent> {
        let &[depth, amount, ..] = sig.sub(sub::TRUST)? else {
            return None;
        };
        let value = match amount {
            120.. => level::FULL,
            60.. => level::MARGINAL,
            _ => return None,
        };
        let depth = match (self.owners[by], &self.lent[by]) {
            (level::ULTIMATE, _) => depth,
            (_, Some(own)) => depth.min(own.depth.saturating_sub(1)),
            _ => 0,
        };
        let limit = sig.sub(sub::REGEX).map(|own| Rc::new(Limit::new(own)));
        (depth > 0 && self.trust.model == Model::Pgp).then_some(Lent {
            value,
            depth,
            limit,
        })
    }
    /// What the keys that can vouch have to say of a name. None without any good signature.
    fn of(&self, at: usize, user: usize) -> Option<Votes> {
        let block = &self.blocks[at];
        // The last word of each key counts.
        let mut last: BTreeMap<usize, (usize, &Signature)> = BTreeMap::new();
        for (n, sig) in block.users[user].sigs.iter().enumerate() {
            // One without enough care says nothing, not even that an earlier one is over. Zero says
            // nothing about the care that was taken.
            if (0x11..0x10 + self.trust.least).contains(&sig.class) {
                continue;
            }
            let Some(from) = self.vouch.get(&sig.issuer_id()) else {
                continue;
            };
            for by in from {
                let fits = !matches!(last.get(by), Some((_, own)) if own.created > sig.created);
                let is_it = !self.blocks[*by].is_own(sig) || *by == at;
                if is_it || !fits || !counts(sig, self.rules) {
                    continue;
                }
                let holds = || {
                    let key = &self.blocks[*by].primary;
                    let own = block.over(Part::User(user), sig, key, self.rules, self.quiet);
                    own == Verdict::Good
                };
                let place = (at, user, n, *by);
                if *self.seen.borrow_mut().entry(place).or_insert_with(holds) {
                    last.insert(*by, (n, sig));
                }
            }
        }
        let (mut full, mut marginal, mut until) = (0_u8, 0_u8, None);
        let (mut any, mut lent) = (false, None);
        let mut last: Vec<_> = last.into_iter().collect();
        last.sort_by_key(|own| own.1 .0);
        for (by, (_, sig)) in last {
            let able = self.states[by].primary.usage & CERTIFIES != 0;
            if sig.class == 0x30 || sig.is_expired(self.rules.now) || !able {
                continue;
            }
            let limit = self.lent[by].as_ref().and_then(|own| own.limit.as_ref());
            if limit.is_some_and(|own| !own.fits(&block.users[user].name)) {
                continue;
            }
            Lent::join(&mut lent, self.lends(by, sig));
            any = true;
            until = [until, sig.expires()].into_iter().flatten().min();
            match self.trust_in(by) {
                // One's own word is enough.
                level::ULTIMATE => full = full.max(self.trust.completes),
                level::FULL => full = full.saturating_add(1),
                level::MARGINAL => marginal = marginal.saturating_add(1),
                _ => {}
            }
        }
        any.then_some(Votes {
            full,
            marginal,
            until,
            lent,
        })
    }
}
/// Whether the signature of another key counts at all: nobody vouches with SHA-1 any more since
/// it became cheap to have two names with the same digest.
pub fn counts(sig: &Signature, rules: &Rules) -> bool {
    /// 2019-01-19.
    const SINCE: u32 = 1_547_856_000;
    rules.weak_vouchers || sig.hash != Hash::SHA1 || sig.created < SINCE
}
/// The key that made a signature, among others.
///
/// The second part tells whether this is a primary key: no other may vouch for a name.
pub fn signer<'a>(rings: &'a Rings, sig: &Signature) -> Option<(&'a PublicKey, bool)> {
    let id = match sig.issuer() {
        Some(own) => own.to_vec(),
        None => sig.issuer_id().to_vec(),
    };
    let (block, at) = rings.find(&crate::ring::Who::Id(id))?;
    Some((block.keys().nth(at)?, at == 0))
}

#[cfg(test)]
mod tests {
    use super::Limit;

    #[test]
    fn a_trust_signature_is_for_the_names_that_fit() {
        let cases: [(&str, &str, &str); 7] = [
            (
                r"<[^>]+[@.]example\.org>$",
                "Up <up@Example.ORG>|bare@example.org|S <s@mail.example.org>",
                "N <n@badexample.org>|T <t@example.org> (tail)|example.org|",
            ),
            // There are no intervals, no classes by a letter, and no references.
            ("a{2}", "a{2}", "aa"),
            (r"\w\<", "w<", "a"),
            (r"(a)\1", "a1", "aa"),
            ("^[]x]$", "]|X", "a"),
            ("^[^]x]$", "a", "]|x"),
            // One that is broken fits nothing.
            ("a(", "", "a|a(|"),
        ];
        for (own, yes, no) in cases {
            let own = Limit::new(own.as_bytes());
            for name in yes.split('|').filter(|own| !own.is_empty()) {
                assert!(own.fits(name.as_bytes()), "{name}");
            }
            for name in no.split('|') {
                assert!(!own.fits(name.as_bytes()), "{name}");
            }
        }
    }
}
