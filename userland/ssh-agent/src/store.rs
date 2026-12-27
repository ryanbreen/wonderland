//! The keys, and what the agent answers (RFC 9987).
use bu_ssh::{
    agent::{message::*, Limits, SHA_256, SHA_512},
    ask,
    key::Print,
    log,
    wire::{Fields, Put},
    Error, Key, Kind, Result,
};
use std::{thread::sleep, time::Duration};

/// The time since the machine started. It goes on while the machine sleeps, so that no key lives
/// longer than its owner wants.
pub fn now() -> Duration {
    let now = bu_sys::klog::boot_time().ok();
    now.map_or(Duration::MAX, |now| {
        Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
    })
}

struct Entry {
    key: Key,
    /// What the agent shows of it: the public key, or a certificate for it.
    shown: Vec<u8>,
    comment: Vec<u8>,
    until: Option<Duration>,
    confirm: bool,
}
/// A password as this keeps it: 32 random bytes, and the hash of them and the password.
type Lock = ([u8; 32], Vec<u8>);

pub struct Store {
    entries: Vec<Entry>,
    lock: Option<Lock>,
    /// How often in a row a wrong password came.
    wrong: u32,
    /// How long a key stays that comes without a limit.
    pub life: Option<u32>,
    pub print: Print,
}
impl Store {
    pub fn new(life: Option<u32>, print: Print) -> Self {
        Self {
            entries: Vec::new(),
            lock: None,
            wrong: 0,
            life,
            print,
        }
    }
    pub fn clear(&mut self) {
        self.entries.clear();
    }
    /// Forget the keys whose time is over, and say when the next one's is.
    pub fn expire(&mut self) -> Option<Duration> {
        let now = now();
        let entries = &mut self.entries;
        entries.retain(|entry| entry.until.is_none_or(|until| until > now));
        let next = entries.iter().filter_map(|entry| entry.until).min();
        next.map(|next| next.saturating_sub(now))
    }
    /// The answer to a message.
    pub fn answer(&mut self, message: &[u8]) -> Vec<u8> {
        self.expire();
        let Some((&number, rest)) = message.split_first() else {
            return vec![FAILURE];
        };
        log::debug(&format!("request {number}"));
        let done = match (number, &self.lock) {
            (UNLOCK, _) => self.unlock(rest),
            // Nobody learns from the list that there are keys.
            (REQUEST_IDENTITIES, Some(_)) => return [&[IDENTITIES_ANSWER][..], &[0; 4]].concat(),
            (_, Some(_)) => Err(Error::Refused("anything while it is locked")),
            (REQUEST_IDENTITIES, None) => return self.list(),
            (SIGN_REQUEST, None) => match self.sign(rest) {
                Ok(signature) => {
                    let mut answer = vec![SIGN_RESPONSE];
                    answer.string(&signature);
                    return answer;
                }
                Err(why) => Err(why),
            },
            (ADD_IDENTITY | ADD_ID_CONSTRAINED, None) => self.add(rest, number),
            (REMOVE_IDENTITY, None) => self.remove(rest),
            (REMOVE_ALL_IDENTITIES, None) => {
                self.clear();
                Ok(())
            }
            (LOCK, None) => self.lock(rest),
            _ => Err(Error::Refused("a request that it does not know")),
        };
        match done {
            Ok(()) => vec![SUCCESS],
            Err(why) => {
                let why = match why {
                    Error::Refused(what) => format!("refused {what}"),
                    Error::Wrong(what) => format!("got {what}"),
                    why => why.to_string(),
                };
                log::debug(&format!("request {number} failed: {why}"));
                vec![FAILURE]
            }
        }
    }
    fn list(&self) -> Vec<u8> {
        let mut answer = vec![IDENTITIES_ANSWER];
        answer.number(self.entries.len() as u32);
        for entry in &self.entries {
            answer.string(&entry.shown);
            answer.string(&entry.comment);
        }
        answer
    }
    fn add(&mut self, fields: &[u8], number: u8) -> Result<()> {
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
        let until = life.map(|life| now().saturating_add(Duration::from_secs(life.into())));
        let entry = Entry {
            until,
            confirm: limits.confirm,
            key,
            shown,
            comment,
        };
        let same = |old: &&mut Entry| old.shown == entry.shown;
        match self.entries.iter_mut().find(same) {
            Some(old) => *old = entry,
            None => self.entries.push(entry),
        }
        Ok(())
    }
    fn remove(&mut self, fields: &[u8]) -> Result<()> {
        let key = Fields(fields).string()?;
        let at = self.entries.iter().position(|entry| entry.shown == key);
        self.entries.remove(at.ok_or(UNKNOWN)?);
        Ok(())
    }
    fn sign(&self, fields: &[u8]) -> Result<Vec<u8>> {
        let mut fields = Fields(fields);
        let key = fields.string()?;
        let message = fields.string()?;
        let flags = fields.number()?;
        let entry = self.entries.iter().find(|entry| entry.shown == key);
        let entry = entry.ok_or(UNKNOWN)?;
        let algorithm = match entry.key.kind() {
            Kind::Rsa if flags & SHA_256 != 0 => "rsa-sha2-256",
            Kind::Rsa if flags & SHA_512 != 0 => "rsa-sha2-512",
            // The usual hash for this is one that others can forge a signature for.
            Kind::Rsa => return Err(Error::Refused("a signature with SHA-1")),
            kind => kind.algorithms(),
        };
        if entry.confirm {
            // A comment could else look like more of the question.
            let comment = String::from_utf8_lossy(&entry.comment).replace(['\n', '\t'], " ");
            let prompt = format!(
                "Allow use of key {}?\nKey fingerprint {}.",
                log::shown(&comment),
                self.print.text(entry.key.public())
            );
            if !ask::confirm(&prompt) {
                log::error("the user refused the use of a key");
                return Err(Error::Refused("what the user did not allow"));
            }
        }
        entry.key.sign(algorithm, message)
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
        Ok(())
    }
    /// Whoever tries passwords has to wait longer after each one, up to ten seconds.
    fn unlock(&mut self, fields: &[u8]) -> Result<()> {
        let Some((salt, own)) = &self.lock else {
            return Err(Error::Refused("to open what is not locked"));
        };
        if hash(salt, Fields(fields).string()?) == *own {
            self.lock = None;
            return Ok(());
        }
        self.wrong = (self.wrong + 1).min(100);
        sleep(Duration::from_millis(100) * self.wrong);
        Err(Error::Refused("a wrong password"))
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
