//! The passphrases that the agent remembers, each for its time, in memory that no swap file and no
//! core file gets.
use bu_secret::Secret;
use bu_sys::vault::Vault;
use std::{ops::Deref, time::Duration};

/// A passphrase, and when somebody typed it. That goes with it to wherever it is lent, so that no
/// copy lives on for longer than the first one may.
pub struct Typed {
    pub word: Secret,
    pub at: Duration,
}
impl Typed {
    pub fn now(word: Secret) -> Self {
        let at = crate::now();
        Self { word, at }
    }
}
impl Deref for Typed {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.word
    }
}
/// What a name in the cache stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The passphrase of a key, by its keygrip.
    Key,
    /// The same for a key that ssh uses.
    Ssh,
    /// What a program asked for, by a name of its own.
    User,
    /// The passphrase that was just typed, by a random name for the next commands alone.
    Nonce,
    /// Another secret that a program keeps here.
    Value,
}
/// Who sees an entry: a program on this machine, or one that came through a socket for others.
pub type Far = bool;

struct Entry {
    kind: Kind,
    far: Far,
    name: String,
    typed: Duration,
    used: Duration,
    /// How long it stays after it was used, and how long at all.
    life: Option<u32>,
    most: Option<u32>,
    slot: usize,
    size: usize,
}
impl Entry {
    /// When its time is over.
    fn end(&self) -> Option<Duration> {
        let until = |from: Duration, own: Option<u32>| {
            own.map(|own| from.saturating_add(Duration::from_secs(own.into())))
        };
        let both = [until(self.used, self.life), until(self.typed, self.most)];
        both.into_iter().flatten().min()
    }
    fn is(&self, kind: Kind, far: Far, name: &str) -> bool {
        self.kind == kind && self.far == far && self.name == name
    }
}
/// The room of each entry. A line of the protocol has no more.
const SLOT: usize = 1 << 10;
/// How many there are at most. The one that nobody used for the longest time makes room.
const MOST: usize = 512;

#[derive(Default)]
pub struct Cache {
    entries: Vec<Entry>,
    vaults: Vec<Vault>,
}
impl Cache {
    fn room(&mut self, slot: usize) -> &mut [u8] {
        let each = self.vaults[0].len() / SLOT;
        let from = slot % each * SLOT;
        &mut self.vaults[slot / each][from..from + SLOT]
    }
    fn drop_at(&mut self, at: usize) {
        let own = self.entries.swap_remove(at);
        bu_sys::wipe(self.room(own.slot));
    }
    /// Remember a secret. One with the same name is gone, also where this one is too long.
    pub fn put(
        &mut self,
        (kind, far, name): (Kind, Far, &str),
        secret: &[u8],
        [life, most]: [Option<u32>; 2],
        [typed, now]: [Duration; 2],
    ) {
        self.forget(kind, far, name);
        if secret.len() > SLOT || life == Some(0) || most == Some(0) {
            return;
        }
        if self.entries.len() >= MOST {
            let used = |at: &usize| self.entries[*at].used;
            if let Some(at) = (0..MOST).min_by_key(used) {
                self.drop_at(at);
            }
        }
        // As many are taken as there are entries, so one of the first is free.
        let is_free = |own: &usize| self.entries.iter().all(|one| one.slot != *own);
        let slot = (0..MOST).find(is_free).unwrap_or(0);
        while self
            .vaults
            .first()
            .is_none_or(|own| slot >= self.vaults.len() * (own.len() / SLOT))
        {
            self.vaults.push(Vault::new(1));
        }
        self.room(slot)[..secret.len()].copy_from_slice(secret);
        self.entries.push(Entry {
            kind,
            far,
            name: name.into(),
            typed,
            used: now,
            life,
            most,
            slot,
            size: secret.len(),
        });
    }
    /// A secret, whose time begins again with this.
    pub fn get(&mut self, kind: Kind, far: Far, name: &str, now: Duration) -> Option<Typed> {
        self.expire(now);
        let at = self
            .entries
            .iter()
            .position(|own| own.is(kind, far, name))?;
        self.entries[at].used = now;
        Some(self.copy(at))
    }
    fn copy(&mut self, at: usize) -> Typed {
        let own = &self.entries[at];
        let (slot, size, at) = (own.slot, own.size, own.typed);
        let word = Secret(self.room(slot)[..size].to_vec());
        Typed { word, at }
    }
    /// The secret of this kind that was used last. This is no use of it.
    pub fn latest(&mut self, kind: Kind, far: Far, now: Duration) -> Option<Typed> {
        self.expire(now);
        let all = self.entries.iter().enumerate();
        let all = all.filter(|own| own.1.kind == kind && own.1.far == far);
        let at = all.max_by_key(|own| own.1.used)?.0;
        Some(self.copy(at))
    }
    pub fn has(&mut self, kind: Kind, far: Far, name: &str, now: Duration) -> bool {
        self.expire(now);
        self.entries.iter().any(|own| own.is(kind, far, name))
    }
    pub fn forget(&mut self, kind: Kind, far: Far, name: &str) {
        if let Some(at) = self.entries.iter().position(|own| own.is(kind, far, name)) {
            self.drop_at(at);
        }
    }
    pub fn clear(&mut self) {
        self.entries.clear();
        self.vaults.clear();
    }
    /// Forget what has no time left, and say when the next one's is over.
    pub fn expire(&mut self, now: Duration) -> Option<Duration> {
        while let Some(at) = {
            let is_over = |own: &Entry| own.end().is_some_and(|end| end <= now);
            self.entries.iter().position(is_over)
        } {
            self.drop_at(at);
        }
        let end = self.entries.iter().filter_map(Entry::end).min();
        end.map(|own| own - now)
    }
    /// How many entries there are, and whether all of them are kept in memory.
    pub fn state(&self) -> (usize, bool) {
        (self.entries.len(), self.vaults.iter().all(Vault::is_locked))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn at(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }
    const fn both(seconds: u64) -> [Duration; 2] {
        [at(seconds); 2]
    }
    #[test]
    fn a_secret_has_its_time() {
        let mut own = Cache::default();
        own.put(
            (Kind::Key, false, "a"),
            b"one",
            [Some(10), Some(25)],
            both(0),
        );
        assert!(own.get(Kind::Key, true, "a", at(1)).is_none());
        assert!(own.get(Kind::Ssh, false, "a", at(1)).is_none());
        // Each use counts from the start again, up to the end of all.
        for time in [9, 18, 24] {
            let is = own.get(Kind::Key, false, "a", at(time)).unwrap();
            assert_eq!(&is[..], b"one");
        }
        assert_eq!(own.expire(at(24)), Some(at(1)));
        own.put((Kind::Key, false, "b"), b"two", [Some(9), None], both(20));
        let is = own.latest(Kind::Key, false, at(24)).unwrap();
        assert_eq!(&is[..], b"one");
        // What it is lent to ends with it, however late that was.
        let times = [Some(10), Some(25)];
        own.put((Kind::Key, false, "c"), &is, times, [is.at, at(24)]);
        own.forget(Kind::Key, false, "b");
        assert!(own.get(Kind::Key, false, "a", at(25)).is_none());
        assert!(own.get(Kind::Key, false, "c", at(25)).is_none());
        own.put((Kind::Key, false, "a"), b"one", [Some(0), None], both(0));
        assert_eq!(own.state().0, 0);
        own.put((Kind::Key, false, "a"), b"one", [None, None], both(0));
        assert_eq!(own.expire(at(1 << 30)), None);
    }
    /// A slot has nothing of what was in it, and none is in two hands.
    #[test]
    fn slots_are_used_again() {
        let mut own = Cache::default();
        for at_ in 0..MOST + 9 {
            let text = format!("secret {at_}");
            let life = [Some(9), None];
            own.put(
                (Kind::User, false, &at_.to_string()),
                text.as_bytes(),
                life,
                both(at_ as u64 / 99),
            );
        }
        assert_eq!(own.state().0, MOST);
        let now = at(6);
        for at_ in 9..MOST + 9 {
            let is = own.get(Kind::User, false, &at_.to_string(), now).unwrap();
            assert_eq!(&is[..], format!("secret {at_}").as_bytes());
        }
        own.put((Kind::User, false, "9"), b"x", [None; 2], [now; 2]);
        assert_eq!(&own.get(Kind::User, false, "9", now).unwrap()[..], b"x");
        own.expire(at(100));
        assert_eq!(own.state().0, 1);
        own.forget(Kind::User, false, "9");
        assert!(own.vaults.iter().all(|own| own.iter().all(|b| *b == 0)));
    }
}
