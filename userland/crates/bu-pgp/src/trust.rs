//! How far the owner of a home folder trusts the owners of other keys, and which names on keys
//! can be believed because of that. The file has records of 40 bytes: the first with the settings,
//! 29 with a table by the first byte of a fingerprint, and then one for each key and each name.
use crate::{
    algorithm::Hash,
    key::PublicKey,
    keyblock::{Keyblock, Part, Rules, State, User, Verdict, CERTIFIES},
    packet::Bytes,
    ring::{replace, Lock, Rings},
    say::{day, now, Console, Failure, Result},
    signature::Signature,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::OpenOptions,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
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
/// The records with the table.
const TABLE: usize = 29;
#[derive(Clone, Debug, Default, PartialEq)]
struct Row {
    owner: u8,
    depth: u8,
    least: u8,
    flags: u8,
    names: Vec<Name>,
}
#[derive(Clone, Debug, PartialEq)]
struct Name {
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
    /// What was asked for in the place of the settings in the file: marginals, completes, and depth.
    pub wanted: [Option<u8>; 3],
    /// Keys that are as good as one's own for this run.
    pub mine: HashSet<Vec<u8>>,
    rows: BTreeMap<Vec<u8>, Row>,
    /// The order of the rows in the file.
    order: Vec<Vec<u8>>,
    pub is_there: bool,
}
impl Trust {
    /// What a file says, or nothing where there is none.
    pub fn open(path: PathBuf, wanted: [Option<u8>; 3]) -> Result<Self> {
        let mut own = Self {
            wanted,
            mine: HashSet::new(),
            path,
            model: Model::Pgp,
            marginals: 3,
            completes: 1,
            depth: 5,
            created: crate::say::now() as u32,
            next: 0,
            least: 2,
            rows: BTreeMap::new(),
            order: Vec::new(),
            is_there: false,
        };
        own.fill()?;
        Ok(own)
    }
    fn fill(&mut self) -> Result<()> {
        let done = self.filled();
        let now = [self.marginals, self.completes, self.depth];
        let [marginals, completes, depth] =
            std::array::from_fn(|at| self.wanted[at].unwrap_or(now[at]));
        if [marginals, completes, depth] != now {
            (self.marginals, self.completes, self.depth) = (marginals, completes, depth);
            if self.is_there {
                self.next = 1;
            }
        }
        if self.is_there && self.mine.iter().any(|own| !self.is_mine(own)) {
            self.next = 1;
        }
        done
    }
    /// Whether the last look at the keys knew that a key is one's own.
    fn is_mine(&self, key: &[u8]) -> bool {
        let row = self.rows.get(key);
        row.is_some_and(|own| own.names.iter().any(|own| own.level == level::ULTIMATE))
    }
    /// Take a key for one's own in this run. True where this is news.
    pub fn add_mine(&mut self, fingerprint: &[u8]) -> bool {
        let key = cut(fingerprint);
        let new = !self.is_mine(&key);
        self.mine.insert(key);
        if new && self.is_there {
            self.next = 1;
        }
        new
    }
    fn filled(&mut self) -> Result<()> {
        self.rows.clear();
        self.order.clear();
        let raw = match std::fs::read(&self.path) {
            Ok(raw) if raw.is_empty() => return Ok(()),
            Ok(raw) => raw,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        let bad = || Failure::new("trustdb: invalid", 0);
        if raw.len() < SIZE || !raw.starts_with(b"\x01gpg\x03") {
            return Err(bad());
        }
        self.is_there = true;
        (self.marginals, self.completes, self.depth, self.least) = (raw[5], raw[6], raw[7], raw[9]);
        self.created = Bytes(&raw[12..]).word().unwrap_or(0);
        self.next = Bytes(&raw[16..]).word().unwrap_or(0);
        let record = |at: usize| raw.get(at.checked_mul(SIZE)?..)?.get(..SIZE);
        let count = raw.len() / SIZE;
        for at in 1..count {
            let Some([12, _, own @ ..]) = record(at) else {
                continue;
            };
            let mut row = Row {
                owner: own[20],
                depth: own[21],
                least: own[22],
                flags: own[23],
                names: Vec::new(),
            };
            let mut next = Bytes(&own[24..]).word().unwrap_or(0) as usize;
            // A list that leads back into itself ends as well.
            while next != 0 && row.names.len() < count {
                let Some([13, _, own @ ..]) = record(next) else {
                    break;
                };
                row.names.push(Name {
                    hash: own[..20].to_vec(),
                    level: own[20],
                    full: own[25],
                    marginal: own[26],
                });
                next = Bytes(&own[21..]).word().unwrap_or(0) as usize;
            }
            let key = own[..20].to_vec();
            if self.rows.insert(key.clone(), row).is_none() {
                self.order.push(key);
            }
        }
        Ok(())
    }
    fn written(&self) -> Vec<u8> {
        let mut own = b"\x01gpg\x03".to_vec();
        let model = u8::from(self.model != Model::Classic);
        own.extend([
            self.marginals,
            self.completes,
            self.depth,
            model,
            self.least,
            0,
            0,
        ]);
        own.extend(self.created.to_be_bytes());
        own.extend(self.next.to_be_bytes());
        own.extend([0; 16]);
        own.extend(1_u32.to_be_bytes());
        for _ in 0..TABLE {
            own.push(10);
            own.resize(own.len() + SIZE - 1, 0);
        }
        // The rows with the same first byte are in lists of seven.
        let mut table: BTreeMap<u8, Vec<u32>> = BTreeMap::new();
        for key in &self.order {
            let row = &self.rows[key];
            let at = (own.len() / SIZE) as u32;
            table.entry(key[0]).or_default().push(at);
            own.extend([12, 0]);
            own.extend(key);
            own.extend([row.owner, row.depth, row.least, row.flags]);
            let first = if row.names.is_empty() { 0 } else { at + 1 };
            own.extend(first.to_be_bytes());
            own.extend([0; 10]);
            for (n, name) in row.names.iter().enumerate() {
                own.extend([13, 0]);
                own.extend(&name.hash);
                own.push(name.level);
                let next = if n + 1 < row.names.len() {
                    at + 2 + n as u32
                } else {
                    0
                };
                own.extend(next.to_be_bytes());
                own.extend([name.full, name.marginal]);
                own.extend([0; 11]);
            }
        }
        for (first, all) in table {
            let mut to = all[0];
            if all.len() > 1 {
                to = (own.len() / SIZE) as u32;
                let lists = all.chunks(7);
                let last = lists.len() - 1;
                for (n, list) in lists.enumerate() {
                    let next = if n < last { to + n as u32 + 1 } else { 0 };
                    own.extend([11, 0]);
                    own.extend(next.to_be_bytes());
                    let start = own.len();
                    for at in list {
                        own.extend(at.to_be_bytes());
                    }
                    own.resize(start + SIZE - 6, 0);
                }
            }
            let at = SIZE * (1 + usize::from(first) / 9) + 2 + usize::from(first) % 9 * 4;
            own[at..at + 4].copy_from_slice(&to.to_be_bytes());
        }
        own
    }
    /// Make the file, unless there is one.
    pub fn make(&mut self, con: &Console) -> Result<()> {
        if self.is_there {
            return Ok(());
        }
        let mut to = OpenOptions::new();
        match to.write(true).create_new(true).mode(0o600).open(&self.path) {
            Ok(mut file) => {
                file.write_all(&self.written())?;
                let shown = crate::say::shown(self.path.as_os_str().as_encoded_bytes());
                con.info(format_args!("{shown}: trustdb created"));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => self.fill()?,
            Err(e) => return Err(e.into()),
        }
        self.is_there = true;
        Ok(())
    }
    /// Change the file under its lock.
    fn change<T>(&mut self, how: impl FnOnce(&mut Self) -> T) -> Result<T> {
        let _lock = Lock::new(&self.path)?;
        self.fill()?;
        let own = how(self);
        replace(&self.path, &self.written())?;
        Ok(own)
    }
    pub fn owner(&self, fingerprint: &[u8]) -> u8 {
        let key = cut(fingerprint);
        if self.mine.contains(&key) {
            return level::ULTIMATE;
        }
        self.rows.get(&key).map_or(0, |own| own.owner)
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
    pub fn set_owner(&mut self, fingerprint: &[u8], owner: u8) -> Result<()> {
        let key = cut(fingerprint);
        self.change(|own| {
            if !own.rows.contains_key(&key) {
                own.order.push(key.clone());
            }
            own.rows.entry(key).or_default().owner = owner;
            own.next = 1;
        })
    }
    /// What others say of a key may have changed.
    pub fn set_stale(&mut self) -> Result<()> {
        if self.next == 1 || !self.is_there {
            return Ok(());
        }
        self.change(|own| own.next = 1)
    }
    pub fn is_stale(&self, now: u64) -> bool {
        self.next != 0 && u64::from(self.next) <= now
    }
    /// How far the name of a key can be believed.
    pub fn name(&self, block: &Keyblock, at: usize) -> u8 {
        let key = cut(&block.primary.fingerprint);
        let Some(row) = self.rows.get(&key) else {
            return level::UNKNOWN;
        };
        match self.model {
            Model::Direct => return row.owner,
            // Nobody looked.
            Model::Always => return level::UNKNOWN,
            _ => {}
        }
        let hash = name_hash(&block.users[at]);
        let own = row.names.iter().find(|own| own.hash == hash);
        own.map_or(level::UNKNOWN, |own| own.level)
    }
    /// The same for the key: as far as its best name.
    pub fn key(&self, block: &Keyblock, state: &State) -> u8 {
        if self.model == Model::Direct {
            return self.owner(&block.primary.fingerprint);
        }
        let own = (0..block.users.len()).filter(|at| state.users[*at].revoked.is_none());
        own.map(|at| self.name(block, at)).max().unwrap_or(0)
    }
    /// Whether anything here is trusted without a question.
    pub fn has_ultimate(&self) -> bool {
        let mut rows = self.rows.values();
        !self.mine.is_empty() || rows.any(|own| own.owner & 15 == level::ULTIMATE)
    }
    /// Find out again which names can be believed: those on one's own keys, and those that enough
    /// trusted keys vouch for.
    pub fn check(&mut self, rings: &Rings, rules: &Rules, con: &Console) -> Result<()> {
        let quiet = Console::silent();
        if !self.has_ultimate() {
            con.info("no ultimately trusted keys found");
            return self.change(|own| {
                (own.next, own.created) = (0, now() as u32);
                own.rows.values_mut().for_each(|own| own.names.clear());
            });
        }
        con.info(format_args!(
            "marginals needed: {}  completes needed: {}  trust model: {}",
            self.marginals,
            self.completes,
            self.model.name()
        ));
        let find = |own: &[u8]| rings.key(own);
        let blocks: Vec<&Keyblock> = rings.keys().collect();
        let states: Vec<State> = blocks
            .iter()
            .map(|own| own.state(rules, &find, &quiet))
            .collect();
        let print = |at: usize| cut(&blocks[at].primary.fingerprint);
        // The keys that can vouch, by their key IDs.
        let mut vouch: HashMap<[u8; 8], Vec<usize>> = HashMap::new();
        let mut done: HashSet<usize> = HashSet::new();
        let mut names: HashMap<usize, Vec<Name>> = HashMap::new();
        let mut until: Option<u64> = None;
        let mut keep = |own: Option<u64>| until = [until, own].into_iter().flatten().min();
        let mut level: Vec<usize> = Vec::new();
        for at in 0..blocks.len() {
            if self.owner(&print(at)) & 15 != level::ULTIMATE || !done.insert(at) {
                continue;
            }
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
            // A name that somebody else put on the key is none of one's own.
            let users = blocks[at].users.iter().zip(&state.users);
            let users = users.filter(|own| own.1.own.is_some());
            let all = users.map(|(own, _)| Name {
                hash: name_hash(own),
                level: level::ULTIMATE,
                full: 0,
                marginal: 0,
            });
            names.insert(at, all.collect());
            level.push(at);
        }
        for depth in 0..usize::from(self.depth) {
            if level.is_empty() {
                break;
            }
            for at in &level {
                vouch.entry(blocks[*at].primary.id()).or_default().push(*at);
            }
            let mut signed = 0;
            let mut next = Vec::new();
            for at in 0..blocks.len() {
                let state = &states[at];
                if done.contains(&at) || state.primary.revoked.is_some() {
                    continue;
                }
                if state.primary.is_expired(rules.now) {
                    continue;
                }
                let block = blocks[at];
                let mut found = Vec::new();
                for (n, user) in block.users.iter().enumerate() {
                    if state.users[n].revoked.is_some() {
                        continue;
                    }
                    let Some(own) = self.vouched(block, n, &vouch, &blocks, &states, rules, &quiet)
                    else {
                        continue;
                    };
                    let (full, marginal, end) = own;
                    keep(end);
                    found.push(Name {
                        hash: name_hash(user),
                        level: match () {
                            () if full >= self.completes || marginal >= self.marginals => {
                                level::FULL
                            }
                            () if full + marginal > 0 => level::MARGINAL,
                            () => level::UNDEFINED,
                        },
                        full,
                        marginal,
                    });
                }
                if found.is_empty() {
                    continue;
                }
                signed += 1;
                if found.iter().any(|own| own.level == level::FULL) {
                    done.insert(at);
                    keep(state.primary.expires);
                    next.push(at);
                }
                names.insert(at, found);
            }
            let count = |wanted: u8| {
                let own = level
                    .iter()
                    .filter(|at| self.owner(&print(**at)) & 15 == wanted);
                own.count()
            };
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
        if let Some(own) = until {
            con.info(format_args!("next trustdb check due at {}", day(own)));
        }
        self.change(|own| {
            own.created = now() as u32;
            own.next = until.map_or(0, |own| own.min(u64::from(u32::MAX)) as u32);
            own.rows.values_mut().for_each(|own| own.names.clear());
            let mut all: Vec<_> = names.into_iter().collect();
            all.sort_by_key(|own| own.0);
            for (at, names) in all {
                let key = print(at);
                if !own.rows.contains_key(&key) {
                    own.order.push(key.clone());
                }
                own.rows.entry(key).or_default().names = names;
            }
        })
    }
    /// How many keys vouch for a name, fully and a little, and until when. None vouches without
    /// any good signature.
    #[allow(clippy::too_many_arguments)]
    fn vouched(
        &self,
        block: &Keyblock,
        user: usize,
        vouch: &HashMap<[u8; 8], Vec<usize>>,
        blocks: &[&Keyblock],
        states: &[State],
        rules: &Rules,
        con: &Console,
    ) -> Option<(u8, u8, Option<u64>)> {
        // The last word of each key counts.
        let mut last: BTreeMap<usize, &Signature> = BTreeMap::new();
        for sig in &block.users[user].sigs {
            let Some(from) = vouch.get(&sig.issuer_id()) else {
                continue;
            };
            for by in from {
                let fits = !matches!(last.get(by), Some(own) if own.created > sig.created);
                let key = &blocks[*by].primary;
                let is_it =
                    !blocks[*by].is_own(sig) || key.fingerprint == block.primary.fingerprint;
                if is_it || !fits || !counts(sig, rules) {
                    continue;
                }
                if block.over(Part::User(user), sig, key, rules, con) == Verdict::Good {
                    last.insert(*by, sig);
                }
            }
        }
        let (mut full, mut marginal, mut until) = (0_u8, 0_u8, None);
        let mut any = false;
        for (by, sig) in last {
            let able = states[by].primary.usage & CERTIFIES != 0;
            let level = sig.class - 0x10;
            if sig.class == 0x30 || sig.is_expired(rules.now) || !able {
                continue;
            }
            // Zero says nothing about the care that was taken.
            if level != 0 && level < self.least {
                continue;
            }
            any = true;
            until = [until, sig.expires()].into_iter().flatten().min();
            match self.owner(&blocks[by].primary.fingerprint) & 15 {
                level::ULTIMATE | level::FULL => full = full.saturating_add(1),
                level::MARGINAL => marginal = marginal.saturating_add(1),
                _ => {}
            }
        }
        any.then_some((full, marginal, until))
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
