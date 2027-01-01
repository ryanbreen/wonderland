//! The keys, and what the agent answers (RFC 9987).
use bu_ssh::{
    agent::{message::*, Limits, SHA_256, SHA_512},
    ask::{ask_apart, Secret},
    bound::{self, Path, Route},
    card::{self, Knows, Pin},
    certificate::Certificate,
    hard::{self, Person, Place, TOUCH, VERIFY},
    key::{title, Print},
    log, patterns,
    wire::{Fields, Put},
    Error, Key, Kind, Result,
};
use std::{sync::Arc, time::Duration};

/// The time since the machine started. It goes on while the machine sleeps, so that no key lives
/// longer than its owner wants.
pub fn now() -> Duration {
    let now = bu_sys::klog::boot_time().ok();
    now.map_or(Duration::MAX, |now| {
        Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
    })
}

/// The longest message. A list of keys that does not fit into one is of use to nobody: ssh and ssh-add
/// of OpenSSH read no longer one, and then none of the keys counts. So no key comes in that would make
/// the list longer.
pub const MOST: usize = 256 * 1024;

struct Entry {
    key: Key,
    /// What the agent shows of it: the public key, or a certificate for it.
    shown: Vec<u8>,
    comment: Vec<u8>,
    until: Option<Duration>,
    confirm: bool,
    /// The hosts that it is for, or none if it is for all.
    routes: Vec<Route>,
    /// Where the security key is that has it.
    place: Place,
    /// What the request called the smart card that has it, and the PIN.
    card: Option<(Vec<u8>, Arc<Pin>)>,
}
impl Entry {
    /// What it takes in a list of the keys.
    fn size(&self) -> usize {
        8 + self.shown.len() + self.comment.len()
    }
    fn is_over(&self, now: Duration) -> bool {
        self.until.is_some_and(|until| until <= now)
    }
}
/// A password as this keeps it: 32 random bytes, and the hash of them and the password.
type Lock = ([u8; 32], Vec<u8>);

/// What a key signs, and what the agent shows of the key.
pub struct Task {
    shown: Vec<u8>,
    key: Key,
    message: Vec<u8>,
}
/// The work of a security key or of a smart card, which waits for the user while the agent goes on.
pub enum Job {
    Hard {
        task: Task,
        place: Place,
        person: Person,
    },
    Card {
        task: Task,
        algorithm: &'static str,
        pin: Arc<Pin>,
        prompt: String,
    },
    /// Look which keys a card has, and whether its PIN is right.
    Fetch(Fetch),
}
pub struct Fetch {
    place: card::Place,
    provider: Vec<u8>,
    pin: Arc<Pin>,
    limits: Limits,
}
/// What came of it.
pub enum Done {
    Signed(Vec<u8>, std::result::Result<Vec<u8>, String>),
    Fetched(Fetch, std::result::Result<Vec<(Key, String)>, String>),
}
impl Job {
    pub fn work(self) -> Done {
        match self {
            Self::Hard {
                task,
                place,
                mut person,
            } => {
                let made = hard::sign(&task.key, &place, &task.message, &mut person);
                Done::Signed(task.shown, made.map_err(|why| why.to_string()))
            }
            Self::Card {
                task,
                algorithm,
                pin,
                prompt,
            } => {
                let mut ask = || -> Option<Secret> { ask_apart(&prompt) };
                let mut own = None;
                let pin = match pin.is_empty() {
                    true => Knows::Asked(&mut own, &mut ask),
                    false => Knows::Kept(&pin),
                };
                let made = card::sign(&task.key, algorithm, &task.message, pin);
                Done::Signed(task.shown, made.map_err(|why| why.to_string()))
            }
            Self::Fetch(own) => {
                let all = card::checked(&own.place, &own.pin);
                Done::Fetched(own, all.map_err(|why| why.to_string()))
            }
        }
    }
}
/// What the user lets others do with the agent, beside the limits of each key.
pub struct Trust {
    /// The security keys that a request may name by a path, or by a number of macOS.
    pub providers: Vec<u8>,
    /// Whether a client on another host may do that, too.
    pub far: bool,
    /// The applications whose keys sign anything. The keys of others sign only what is of use for
    /// SSH, because a website could be behind anything else. None lets all of them.
    pub applications: Option<Vec<u8>>,
}
impl Trust {
    /// What no website asks for begins like this.
    pub const APPLICATIONS: &[u8] = b"ssh:*";
    /// A number opens nothing but a security key, and one that is plugged in needs no name at all.
    #[cfg(target_os = "macos")]
    pub const PROVIDERS: &[u8] = b"/usr/lib*/*,/usr/local/lib*/*,0x*";
    #[cfg(not(target_os = "macos"))]
    pub const PROVIDERS: &[u8] = b"/usr/lib*/*,/usr/local/lib*/*";
}
impl Default for Trust {
    fn default() -> Self {
        Self {
            providers: Self::PROVIDERS.into(),
            far: false,
            applications: Some(Self::APPLICATIONS.into()),
        }
    }
}

/// What becomes of a message.
pub enum Reply {
    Now(Vec<u8>),
    /// The answer goes out at this time. Without one, the message is to come here again then.
    Late(Duration, Option<Vec<u8>>),
    /// The user has to answer this first. The message is to come again with that.
    Ask(String),
    /// A security key or a smart card has to do this first.
    Work(Box<Job>),
}

pub struct Store {
    entries: Vec<Entry>,
    lock: Option<Lock>,
    /// How often in a row a wrong password came.
    wrong: u32,
    /// Until when no other password counts.
    closed: Duration,
    /// How long a key stays that comes without a limit.
    pub life: Option<u32>,
    pub print: Print,
    trust: Trust,
}
impl Store {
    pub fn new(life: Option<u32>, print: Print, trust: Trust) -> Self {
        Self {
            entries: Vec::new(),
            lock: None,
            wrong: 0,
            closed: Duration::ZERO,
            life,
            print,
            trust,
        }
    }
    pub fn clear(&mut self) {
        self.entries.clear();
    }
    /// Forget the keys whose time is over, and say when the next one's is.
    pub fn expire(&mut self) -> Option<Duration> {
        let now = now();
        let entries = &mut self.entries;
        entries.retain(|entry| !entry.is_over(now));
        let next = entries.iter().filter_map(|entry| entry.until).min();
        next.map(|next| next.saturating_sub(now))
    }
    /// The answer to a message. `path` is the way that whoever asks came. `allowed` is what the user
    /// said about it, if that was asked.
    pub fn answer(&mut self, path: &mut Path, message: &[u8], allowed: Option<bool>) -> Reply {
        self.expire();
        let Some((&number, rest)) = message.split_first() else {
            return Reply::Now(vec![FAILURE]);
        };
        log::debug(&format!("request {number}"));
        let mut time = Duration::ZERO;
        let done = match (number, &self.lock) {
            (UNLOCK, Some(_)) if now() < self.closed => return Reply::Late(self.closed, None),
            (UNLOCK, _) => {
                let done = self.unlock(rest);
                time = self.closed;
                done
            }
            // Nobody learns from the list that there are keys.
            (REQUEST_IDENTITIES, Some(_)) => {
                return Reply::Now([&[IDENTITIES_ANSWER][..], &[0; 4]].concat())
            }
            // This is about the connection, which can go on after that.
            (EXTENSION, _) => extend(path, rest),
            (_, Some(_)) => Err(Error::Refused("anything while it is locked")),
            (REQUEST_IDENTITIES, None) => return Reply::Now(self.list(path)),
            (SIGN_REQUEST, None) => match self.sign(path, rest, allowed) {
                Ok(reply) => return reply,
                Err(why) => Err(why),
            },
            (ADD_IDENTITY | ADD_ID_CONSTRAINED, None) => self.add(path, rest, number),
            (REMOVE_IDENTITY, None) => self.remove(path, rest),
            (ADD_CARD | ADD_CARD_CONSTRAINED, None) => match self.fetch(path, rest, number) {
                Ok(job) => return Reply::Work(Box::new(job)),
                Err(why) => Err(why),
            },
            (REMOVE_CARD, None) => self.remove_card(path, rest),
            (REMOVE_ALL_IDENTITIES, None) => {
                self.clear();
                Ok(())
            }
            (LOCK, None) => self.lock(rest),
            _ => Err(Error::Refused("a request that it does not know")),
        };
        match done {
            Ok(()) => Reply::Now(vec![SUCCESS]),
            Err(why) => {
                let why = match why {
                    Error::Refused(what) => format!("refused {what}"),
                    Error::Wrong(what) => format!("got {what}"),
                    why => why.to_string(),
                };
                log::debug(&format!("request {number} failed: {why}"));
                Reply::Late(time, Some(vec![FAILURE]))
            }
        }
    }
    /// The answer once a security key or a smart card is done with its part.
    pub fn finish(&mut self, done: Done) -> Reply {
        match done {
            Done::Signed(shown, done) => self.signed(&shown, done),
            Done::Fetched(own, done) => {
                let done = done.and_then(|all| match self.lock {
                    None => self.add_card(own, all).map_err(|why| why.to_string()),
                    Some(_) => Err("the agent is locked".into()),
                });
                let own = done.map_err(|why| log::error(&format!("add: {why}")));
                Reply::Now(vec![if own.is_ok() { SUCCESS } else { FAILURE }])
            }
        }
    }
    /// The key can be gone meanwhile.
    fn signed(&mut self, shown: &[u8], done: std::result::Result<Vec<u8>, String>) -> Reply {
        self.expire();
        let there = self.lock.is_none() && self.entries.iter().any(|own| own.shown == shown);
        Reply::Now(match done {
            Ok(signature) if there => {
                let mut answer = vec![SIGN_RESPONSE];
                answer.string(&signature);
                answer
            }
            Ok(_) => vec![FAILURE],
            Err(why) => {
                log::error(&format!("sign: {why}"));
                vec![FAILURE]
            }
        })
    }
    fn list(&self, path: &Path) -> Vec<u8> {
        let mut answer = vec![IDENTITIES_ANSWER];
        let seen = || self.entries.iter().filter(|own| path.sees(&own.routes));
        answer.number(seen().count() as u32);
        for entry in seen() {
            answer.string(&entry.shown);
            answer.string(&entry.comment);
        }
        answer
    }
    fn add(&mut self, path: &Path, fields: &[u8], number: u8) -> Result<()> {
        let mut fields = Fields(fields);
        let unknown = Error::Refused("a key of a kind that it does not know");
        let (key, shown) = Key::given(&mut fields)?.ok_or(unknown)?;
        let comment = fields.string()?.to_vec();
        let limits = match number {
            ADD_ID_CONSTRAINED => Limits::read(&mut fields)?,
            _ if fields.0.is_empty() => Limits::default(),
            _ => return Err(Error::Wrong("more than a key")),
        };
        if !limits.certificates.is_empty() {
            return Err(Error::Wrong("certificates beside a key"));
        }
        let life = limits.life.filter(|life| *life > 0).or(self.life);
        log::debug(&format!(
            "add {} \"{}\" (life: {}) (confirm: {})",
            self.print.text(key.public()),
            log::shown(&String::from_utf8_lossy(&comment)),
            life.unwrap_or(0),
            limits.confirm
        ));
        let place = match &limits.provider {
            None => Place::Any,
            Some(_) if !key.kind().is_hard() => {
                return Err(Error::Wrong("a security key that has another kind of key"));
            }
            Some(own) => self.place(path, own)?,
        };
        self.put(Entry {
            until: until(life),
            confirm: limits.confirm,
            routes: limits.routes,
            place,
            key,
            shown,
            comment,
            card: None,
        })
    }
    fn put(&mut self, entry: Entry) -> Result<()> {
        let at = self.entries.iter().position(|old| old.shown == entry.shown);
        let others = self.entries.iter().enumerate();
        let others = others.filter(|(place, _)| Some(*place) != at);
        let size: usize = others.map(|(_, old)| old.size()).sum();
        if 5 + size + entry.size() > MOST {
            return Err(Error::Refused("more keys than a list of them can have"));
        }
        match at.map(|at| &mut self.entries[at]) {
            Some(old) => *old = entry,
            None => self.entries.push(entry),
        }
        Ok(())
    }
    /// The smart card that a request names.
    fn card(&self, path: &Path, provider: &[u8]) -> Result<card::Place> {
        if path.is_far() && !self.trust.far {
            return Err(Error::Refused("a smart card from another host"));
        }
        let place = card::Place::named(provider).map_err(|why| {
            log::error(&format!("add: {why}"));
            Error::Refused("a smart card that it cannot reach")
        })?;
        match &place {
            card::Place::In(own)
                if own.contains('/') && !patterns::list(&self.trust.providers, own.as_bytes()) =>
            {
                log::error(&format!("add: {own} is not among the providers of -P"));
                Err(Error::Refused("the path of a reader"))
            }
            _ => Ok(place),
        }
    }
    fn fetch(&self, path: &Path, fields: &[u8], number: u8) -> Result<Job> {
        let mut fields = Fields(fields);
        let provider = fields.string()?.to_vec();
        let pin = Pin::new(fields.string()?.to_vec());
        let limits = match number {
            ADD_CARD_CONSTRAINED => Limits::read(&mut fields)?,
            _ if fields.0.is_empty() => Limits::default(),
            _ => return Err(Error::Wrong("more than a smart card")),
        };
        if limits.provider.is_some() {
            return Err(Error::Wrong("a security key for a smart card"));
        }
        Ok(Job::Fetch(Fetch {
            place: self.card(path, &provider)?,
            provider,
            pin: Arc::new(pin),
            limits,
        }))
    }
    fn add_card(&mut self, own: Fetch, keys: Vec<(Key, String)>) -> Result<()> {
        let limits = own.limits;
        let until = until(limits.life.filter(|life| *life > 0).or(self.life));
        let mut count = 0;
        for (key, name) in keys {
            let fits = |own: &&Vec<u8>| Certificate::read(own).is_ok_and(|own| own.key == key.public());
            let mut all: Vec<Vec<u8>> = limits.certificates.iter().filter(fits).cloned().collect();
            if !limits.certified {
                all.push(key.public().to_vec());
            }
            for shown in all {
                let Some(key) = key.twin() else { continue };
                self.put(Entry {
                    until,
                    confirm: limits.confirm,
                    routes: limits.routes.clone(),
                    place: Place::Any,
                    key,
                    shown,
                    comment: name.clone().into_bytes(),
                    card: Some((own.provider.clone(), own.pin.clone())),
                })?;
                count += 1;
            }
        }
        match count {
            0 => Err(Error::Refused("a smart card without a key for it")),
            _ => Ok(()),
        }
    }
    fn remove_card(&mut self, path: &Path, fields: &[u8]) -> Result<()> {
        let provider = Fields(fields).string()?;
        if path.is_far() && !self.trust.far {
            return Err(Error::Refused("a smart card from another host"));
        }
        self.entries
            .retain(|own| own.card.as_ref().is_none_or(|(name, _)| name != provider));
        Ok(())
    }
    /// The security key that a request names.
    fn place(&self, path: &Path, provider: &[u8]) -> Result<Place> {
        let place = Place::named(provider).map_err(|why| {
            log::error(&format!("add: {why}"));
            Error::Refused("a security key that it cannot reach")
        })?;
        let Place::At(own) = &place else {
            return Ok(place);
        };
        if path.is_far() && !self.trust.far {
            return Err(Error::Refused(
                "the path of a security key from another host",
            ));
        }
        // Another name of the file is not a way around the list.
        let own = Place::sole_name(own)?;
        if !patterns::list(&self.trust.providers, own.as_os_str().as_encoded_bytes()) {
            let own = own.display();
            log::error(&format!("add: {own} is not among the providers of -P"));
            return Err(Error::Refused("the path of a security key"));
        }
        Ok(Place::At(own))
    }
    fn remove(&mut self, path: &Path, fields: &[u8]) -> Result<()> {
        let key = Fields(fields).string()?;
        let mut all = self.entries.iter();
        // Nobody learns whether there is a key that is hidden.
        let at = all.position(|own| own.shown == key && path.sees(&own.routes));
        self.entries.remove(at.ok_or(UNKNOWN)?);
        Ok(())
    }
    fn sign(&self, path: &Path, fields: &[u8], allowed: Option<bool>) -> Result<Reply> {
        let mut fields = Fields(fields);
        let key = fields.string()?;
        let message = fields.string()?;
        let flags = fields.number()?;
        let entry = self.entries.iter().find(|entry| entry.shown == key);
        let entry = entry.ok_or(UNKNOWN)?;
        if !path.signs(&entry.routes, key, message) {
            return Err(Error::Refused("a key for something that it is not for"));
        }
        if let (Some(own), Some(all)) = (
            hard::application(entry.key.public()),
            &self.trust.applications,
        ) {
            if !patterns::list(all, own) && !bound::is_ours(message) {
                return Err(Error::Refused("what a website could have asked for"));
            }
        }
        let algorithm = match entry.key.kind() {
            Kind::Rsa if flags & SHA_256 != 0 => "rsa-sha2-256",
            Kind::Rsa if flags & SHA_512 != 0 => "rsa-sha2-512",
            // Without a flag, a program asks for the old kind, which has SHA-1.
            Kind::Rsa => "ssh-rsa",
            kind => kind.algorithms(),
        };
        match allowed {
            None if entry.confirm => {
                // A comment could else look like more of the question.
                let comment = String::from_utf8_lossy(&entry.comment).replace(['\n', '\t'], " ");
                return Ok(Reply::Ask(format!(
                    "Allow use of key {}?\nKey fingerprint {}.",
                    log::shown(&comment),
                    self.print.text(entry.key.public())
                )));
            }
            Some(false) => {
                log::error("the user refused the use of a key");
                return Err(Error::Refused("what the user did not allow"));
            }
            _ => {}
        }
        // What is in a card or in a security key is work for another thread.
        let task = entry.key.twin().map(|key| Task {
            shown: entry.shown.clone(),
            key,
            message: message.to_vec(),
        });
        let Some(task) = task else {
            let mut answer = vec![SIGN_RESPONSE];
            answer.string(&entry.key.sign(algorithm, message)?);
            return Ok(Reply::Now(answer));
        };
        let job = if let Some((_, pin)) = &entry.card {
            let comment = String::from_utf8_lossy(&entry.comment);
            Job::Card {
                task,
                algorithm,
                pin: pin.clone(),
                prompt: format!("Enter PIN for '{}': ", log::shown(&comment)),
            }
        } else {
            let own = entry.key.hard().ok_or(UNKNOWN)?;
            let public = entry.key.public();
            let (kind, print) = (title(public), self.print.text(public));
            let more = if own.flags & TOUCH != 0 {
                " and confirm user presence"
            } else {
                ""
            };
            let touch = format!("Confirm user presence for key {kind} {print}");
            // After the PIN, the user knows what to touch already.
            let touch = Some(touch).filter(|_| own.flags & VERIFY == 0);
            let prompt = format!("Enter PIN{more} for {kind} key {print}: ");
            Job::Hard {
                task,
                place: entry.place.clone(),
                person: Person::new(prompt, touch).apart(),
            }
        };
        Ok(Reply::Work(Box::new(job)))
    }
    fn lock(&mut self, fields: &[u8]) -> Result<()> {
        let password = Fields(fields).string()?;
        if password.is_empty() {
            return Err(Error::Refused("an empty password"));
        }
        let salt = bu_cipher::random()?;
        let hash = hash(&salt, password);
        self.lock = Some((salt, hash));
        self.wrong = 0;
        self.closed = Duration::ZERO;
        Ok(())
    }
    /// Whoever tries passwords has to wait longer after each one, up to ten seconds.
    fn unlock(&mut self, fields: &[u8]) -> Result<()> {
        let Some((salt, own)) = &self.lock else {
            return Err(Error::Refused("to open what is not locked"));
        };
        if hash(salt, Fields(fields).string()?) == *own {
            self.lock = None;
            self.closed = Duration::ZERO;
            return Ok(());
        }
        self.wrong = (self.wrong + 1).min(100);
        self.closed = now().saturating_add(Duration::from_millis(100) * self.wrong);
        Err(Error::Refused("a wrong password"))
    }
}
/// When a key goes that stays for so many seconds.
fn until(life: Option<u32>) -> Option<Duration> {
    life.map(|life| now().saturating_add(Duration::from_secs(life.into())))
}
/// What is not in the RFC, but in what OpenSSH's programs say.
fn extend(path: &mut Path, fields: &[u8]) -> Result<()> {
    let mut fields = Fields(fields);
    match fields.string()? {
        bound::BIND => path.bind(&mut fields),
        _ => Err(Error::Refused("an extension that it does not know")),
    }
}
const UNKNOWN: Error = Error::Refused("a key that it does not have");
fn hash(salt: &[u8; 32], password: &[u8]) -> Vec<u8> {
    // The password stays in no buffer that grows.
    let mut text = Vec::with_capacity(salt.len() + password.len());
    text.extend(salt);
    text.extend(password);
    let hash = bu_cipher::hash(512, &text);
    bu_sys::wipe(&mut text);
    hash
}

#[cfg(test)]
mod tests {
    use super::*;
    use bu_ssh::is_signed_by;
    use bu_testcard::{Card, Level, Reader};
    use std::{
        os::unix::{ffi::OsStringExt, net::UnixListener},
        sync::Mutex,
        thread::sleep,
    };

    fn message(number: u8, fields: &[&[u8]]) -> Vec<u8> {
        let mut message = vec![number];
        fields.iter().for_each(|field| message.string(field));
        message
    }
    fn now(reply: Reply) -> Vec<u8> {
        match reply {
            Reply::Now(answer) | Reply::Late(Duration::ZERO, Some(answer)) => answer,
            _ => panic!("no answer yet"),
        }
    }
    #[test]
    fn no_key_comes_in_that_the_list_has_no_room_for() {
        let mut store = Store::new(None, Print::USUAL, Trust::default());
        let keys = [(); 2].map(|()| Key::make(Kind::Ed25519, 0).unwrap());
        let mut add = |key: &Key, size: usize| {
            let mut add = vec![ADD_IDENTITY];
            add.extend(key.fields(None).unwrap());
            add.string(&vec![b'x'; size]);
            now(store.answer(&mut Path::default(), &add, None))[0]
        };
        // The list has a number for its kind, how many keys there are, and the two sizes of each.
        let most = MOST - 5 - 2 * (8 + keys[0].public().len());
        assert_eq!(add(&keys[0], most - 100), SUCCESS);
        assert_eq!(add(&keys[1], 101), FAILURE);
        assert_eq!(add(&keys[1], 100), SUCCESS);
        // The same key again takes the place that it has.
        assert_eq!(add(&keys[0], most - 99), FAILURE);
        assert_eq!(add(&keys[0], 0), SUCCESS);
        assert_eq!(add(&keys[1], most), SUCCESS);
        assert_eq!(
            now(store.answer(&mut Path::default(), &[REQUEST_IDENTITIES], None)).len(),
            MOST
        );
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn a_number_is_a_security_key_that_the_list_allows() {
        let mut store = Store::new(None, Print::USUAL, Trust::default());
        let own = Some(Place::At("0x100000b01".into()));
        let place = |store: &Store, name: &[u8]| store.place(&Path::default(), name).ok();
        assert_eq!(place(&store, b"0x100000b01"), own);
        for (list, is_in) in [("/dev/*", false), ("0x100000b02", false), ("0x100000b01", true), ("/dev/*,0x*", true)] {
            store.trust.providers = list.into();
            // There are other ways to write the number.
            assert_eq!(place(&store, b"0x0100000B01"), own.clone().filter(|_| is_in), "{list}");
        }
    }
    /// The answer once the card did its part.
    fn worked(store: &mut Store, path: &mut Path, message: &[u8]) -> Vec<u8> {
        match store.answer(path, message, None) {
            Reply::Work(job) => now(store.finish(job.work())),
            other => now(other),
        }
    }
    #[test]
    fn the_keys_of_a_card_come_and_go() {
        let path = std::env::temp_dir().join(format!("ssh-agent-card-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let door = UnixListener::bind(&path).unwrap();
        let mut own = bu_testcard::Piv::new();
        own.add(0x9a, "p256", "Test").unwrap();
        own.add(0x9c, "rsa2048", "Test").unwrap();
        std::thread::spawn(move || {
            let mut card = Card::new();
            (card.openpgp, card.piv) = (None, Some(own));
            let card = Mutex::new(card);
            loop {
                let host = door.accept().unwrap().0;
                let _ = Reader::new(Level::Long, 3072).serve(host, &card);
            }
        });
        let provider = path.canonicalize().unwrap().into_os_string().into_vec();
        let usual = Trust::default();
        let mut store = Store::new(None, Print::USUAL, usual);
        let client = &mut Path::default();
        let good = message(ADD_CARD, &[&provider, b"123456"]);
        // -P does not have this place.
        assert_eq!(worked(&mut store, client, &good), [FAILURE]);
        store.trust.providers = provider.clone();
        // A wrong PIN brings no key.
        let bad = message(ADD_CARD, &[&provider, b"654321"]);
        assert_eq!(worked(&mut store, client, &bad), [FAILURE]);
        assert!(store.entries.is_empty());
        for _ in 0..2 {
            assert_eq!(worked(&mut store, client, &good), [SUCCESS]);
            assert_eq!(store.entries.len(), 2);
        }
        let keys: Vec<_> = store.entries.iter().map(|own| own.shown.clone()).collect();
        for key in &keys {
            let mut sign = message(SIGN_REQUEST, &[key, b"text"]);
            sign.number(2);
            let answer = worked(&mut store, client, &sign);
            assert_eq!(answer[0], SIGN_RESPONSE);
            let made = Fields(&answer[1..]).string().unwrap();
            let name = Fields(made).string().unwrap();
            assert!(is_signed_by(key, name, b"text", made));
        }

        // A key that went while the card worked signs nothing.
        let mut sign = message(SIGN_REQUEST, &[&keys[0], b"text"]);
        sign.number(0);
        let Reply::Work(job) = store.answer(client, &sign, None) else {
            panic!("no work");
        };
        let gone = message(REMOVE_CARD, &[&provider, b""]);
        assert_eq!(now(store.answer(client, &gone, None)), [SUCCESS]);
        assert!(store.entries.is_empty());
        assert_eq!(now(store.finish(job.work())), [FAILURE]);

        // With limits: what can only be a certificate has none here, and what is unknown is refused.
        let mut own = message(ADD_CARD_CONSTRAINED, &[&provider, b"123456"]);
        own.extend([1, 0, 0, 0, 9]);
        assert_eq!(worked(&mut store, client, &own), [SUCCESS]);
        assert!(store.entries.iter().all(|own| own.until.is_some()));
        own.push(9);
        assert_eq!(worked(&mut store, client, &own), [FAILURE]);
        std::fs::remove_file(&path).unwrap();
    }
    #[test]
    fn limits_and_the_lock_hold() {
        let mut store = Store::new(None, Print::USUAL, Trust::default());
        let key = Key::make(Kind::Ed25519, 0).unwrap();
        let sign = [
            &message(SIGN_REQUEST, &[key.public(), b"text"])[..],
            &[0; 4],
        ]
        .concat();
        let add = |store: &mut Store, limits: &[u8]| {
            let mut add = vec![ADD_ID_CONSTRAINED];
            add.extend(key.fields(None).unwrap());
            add.string(b"comment");
            add.extend(limits);
            now(store.answer(&mut Path::default(), &add, None))
        };
        // A key does not come in without a limit that is unknown here.
        assert_eq!(add(&mut store, &[1, 0, 0, 0, 9, 255]), [FAILURE]);
        assert!(store.entries.is_empty());

        assert_eq!(add(&mut store, &[]), [SUCCESS]);
        assert_eq!(
            now(store.answer(&mut Path::default(), &message(LOCK, &[b"word"]), None)),
            [SUCCESS]
        );
        assert_eq!(
            now(store.answer(&mut Path::default(), &[REQUEST_IDENTITIES], None)),
            [IDENTITIES_ANSWER, 0, 0, 0, 0]
        );
        assert_eq!(
            now(store.answer(&mut Path::default(), &sign, None)),
            [FAILURE]
        );
        assert_eq!(
            now(store.answer(&mut Path::default(), &[REMOVE_ALL_IDENTITIES], None)),
            [FAILURE]
        );
        // The right word does not count until the wait after a wrong one is over.
        let Reply::Late(time, Some(_)) =
            store.answer(&mut Path::default(), &message(UNLOCK, &[b"wort"]), None)
        else {
            panic!("no wait");
        };
        let word = message(UNLOCK, &[b"word"]);
        let still = store.answer(&mut Path::default(), &word, None);
        assert!(matches!(still, Reply::Late(own, None) if own == time));
        sleep(Duration::from_millis(110));
        assert_eq!(
            now(store.answer(&mut Path::default(), &word, None)),
            [SUCCESS]
        );
        assert_eq!(
            now(store.answer(&mut Path::default(), &sign, None))[0],
            SIGN_RESPONSE
        );

        // The same key again has the new limit, and is gone after it.
        assert_eq!(add(&mut store, &[1, 0, 0, 0, 1]), [SUCCESS]);
        assert_eq!(store.entries.len(), 1);
        sleep(Duration::from_millis(1100));
        assert_eq!(
            now(store.answer(&mut Path::default(), &sign, None)),
            [FAILURE]
        );
        assert!(store.entries.is_empty());

        // A yes that comes after the time of the key is too late.
        assert_eq!(add(&mut store, &[2, 1, 0, 0, 0, 1]), [SUCCESS]);
        assert!(matches!(
            store.answer(&mut Path::default(), &sign, None),
            Reply::Ask(_)
        ));
        assert_eq!(
            now(store.answer(&mut Path::default(), &sign, Some(false))),
            [FAILURE]
        );
        assert_eq!(
            now(store.answer(&mut Path::default(), &sign, Some(true)))[0],
            SIGN_RESPONSE
        );
        sleep(Duration::from_millis(1100));
        assert_eq!(
            now(store.answer(&mut Path::default(), &sign, Some(true))),
            [FAILURE]
        );
    }
}
