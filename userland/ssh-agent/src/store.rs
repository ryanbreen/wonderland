//! The keys, and what the agent answers (RFC 9987).
use bu_ssh::{
    agent::{message::*, Limits, SHA_256, SHA_512},
    bound::{self, Path, Route},
    hard::{self, Person, Place, Problem, TOUCH, VERIFY},
    key::{title, Print},
    log, patterns,
    wire::{Fields, Put},
    Error, Key, Kind, Result,
};
use std::time::Duration;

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

/// The work of a security key, which waits for the user while the agent goes on.
pub struct Job {
    /// What the agent shows of the key.
    pub shown: Vec<u8>,
    key: Key,
    place: Place,
    message: Vec<u8>,
    person: Person,
}
impl Job {
    /// Make the signature.
    pub fn work(mut self) -> std::result::Result<Vec<u8>, Problem> {
        hard::sign(&self.key, &self.place, &self.message, &mut self.person)
    }
}
/// What the user lets others do with the agent, beside the limits of each key.
pub struct Trust {
    /// The security keys that a request may name by a path.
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
    /// A security key has to sign this first.
    Hard(Box<Job>),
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
    /// The answer once a security key is done with its part. The key can be gone meanwhile.
    pub fn signed(&mut self, shown: &[u8], done: std::result::Result<Vec<u8>, Problem>) -> Reply {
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
        let until = life.map(|life| now().saturating_add(Duration::from_secs(life.into())));
        let entry = Entry {
            until,
            confirm: limits.confirm,
            routes: limits.routes,
            place,
            key,
            shown,
            comment,
        };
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
        let own = own.canonicalize()?;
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
        if let Some((key, own)) = entry.key.twin().zip(entry.key.hard()) {
            let (kind, print) = (title(key.public()), self.print.text(key.public()));
            let more = if own.flags & TOUCH != 0 {
                " and confirm user presence"
            } else {
                ""
            };
            let touch = format!("Confirm user presence for key {kind} {print}");
            // After the PIN, the user knows what to touch already.
            let touch = Some(touch).filter(|_| own.flags & VERIFY == 0);
            let prompt = format!("Enter PIN{more} for {kind} key {print}: ");
            return Ok(Reply::Hard(Box::new(Job {
                shown: entry.shown.clone(),
                key,
                place: entry.place.clone(),
                message: message.to_vec(),
                person: Person::new(prompt, touch).apart(),
            })));
        }
        let mut answer = vec![SIGN_RESPONSE];
        answer.string(&entry.key.sign(algorithm, message)?);
        Ok(Reply::Now(answer))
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
    use std::thread::sleep;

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
