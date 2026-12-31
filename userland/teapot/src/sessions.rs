//! What all workers know of TLS sessions, so that a client can go on with one at any of them.
use crate::{
    cache,
    conf::World,
    dav,
    limits::{self, Table, Use},
    log::{cause, shown, since_epoch},
    quic::Seed,
    tally::Tally,
    value::Value,
};
use bu_cipher::{hash, hmac, random};
use bu_sys::Common;
use bu_tls::server::{Keys, Once, Sessions, TicketKey, AGAIN};
use std::{
    cell::RefCell,
    io,
    rc::Rc,
    sync::{
        atomic::{AtomicU64, Ordering::SeqCst},
        Arc,
    },
    time::{Duration, Instant},
};

/// The sessions that the workers keep for clients that have no tickets. Each has a few places
/// where it can be, and the oldest one there makes room for a new one, unless one with the same name
/// is there, which nobody would look behind. Nobody waits for anybody:
/// a place that two workers write at the same time does not fit its checksum, and is empty.
pub struct Kept {
    words: Common,
}
/// The words of a place: the checksum, the name, the time, and the state behind its length. What
/// does not fit there, as the certificate of a client does not, goes on in another place, whose
/// name comes from that of the first. A client can work that name out, and the bytes there are its
/// own, so the length says that a session only goes on in a place, and does not begin there.
const PLACE: usize = 1 + 4 + 1 + STATE;
const STATE: usize = 14;
const PART: usize = 8 * (STATE - 1);
const GOES_ON: u64 = 1 << 63;
/// The places that a name can have.
const WAYS: usize = 8;
impl Kept {
    /// One for as many sessions as fit into SIZE bytes.
    pub fn new(size: usize) -> io::Result<Self> {
        let count = (size / (8 * PLACE * WAYS)).max(1);
        Ok(Self {
            words: Common::new(count * PLACE * WAYS)?,
        })
    }
    fn places(&self, name: &[u8; 32]) -> impl Iterator<Item = &[AtomicU64]> {
        let count = (self.words.len() / (PLACE * WAYS)) as u64;
        let number = word(name) % count;
        let first = number as usize * PLACE * WAYS;
        self.words[first..first + PLACE * WAYS].chunks_exact(PLACE)
    }
}
fn word(bytes: &[u8]) -> u64 {
    bytes[..8].try_into().map_or(0, u64::from_ne_bytes)
}
fn checksum(words: &[u64]) -> u64 {
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_ne_bytes()).collect();
    word(&hash(256, &bytes))
}
/// Where a session goes on.
fn next(name: &[u8; 32]) -> [u8; 32] {
    let next = hash(256, &[&b"part"[..], name].concat());
    next.try_into().unwrap_or(*name)
}
impl Kept {
    /// Keep the first part of a state, with the size of all that is left of it, and with GOES_ON
    /// behind another part.
    fn put_part(&self, name: &[u8; 32], state: &[u8], mark: u64) {
        let mut words: Vec<u64> = name.chunks_exact(8).map(word).collect();
        let is_same = |place: &&[AtomicU64]| {
            let own = place[1..5].iter().map(|word| word.load(SeqCst));
            own.eq(words.iter().copied()) && place[6].load(SeqCst) & GOES_ON == mark
        };
        let same = self.places(name).find(is_same);
        words.push(since_epoch().as_secs());
        words.push(state.len() as u64 | mark);
        let mut state = state[..state.len().min(PART)].to_vec();
        state.resize(PART, 0);
        words.extend(state.chunks_exact(8).map(word));
        let oldest = self.places(name).min_by_key(|place| place[5].load(SeqCst));
        if let Some(place) = same.or(oldest) {
            place[0].store(0, SeqCst);
            for (own, word) in place[1..].iter().zip(&words) {
                own.store(*word, SeqCst);
            }
            place[0].store(checksum(&words), SeqCst);
        }
    }
    /// A part with this mark, and the size of all that was left when it came.
    fn part(&self, name: &[u8; 32], mark: u64) -> Option<(Vec<u8>, usize)> {
        self.places(name).find_map(|place| {
            let sum = place[0].load(SeqCst);
            let words: Vec<u64> = place[1..].iter().map(|word| word.load(SeqCst)).collect();
            let is_it = name
                .chunks_exact(8)
                .map(word)
                .eq(words[..4].iter().copied());
            if !is_it || checksum(&words) != sum || words[5] & GOES_ON != mark {
                return None;
            }
            let state: Vec<u8> = words[6..]
                .iter()
                .flat_map(|own| own.to_ne_bytes())
                .collect();
            let left = (words[5] & !GOES_ON) as usize;
            Some((state.get(..left.min(PART))?.to_vec(), left))
        })
    }
}
impl Sessions for Kept {
    fn put(&self, name: &[u8; 32], state: &[u8]) {
        let mut name = *name;
        for at in (0..state.len()).step_by(PART) {
            self.put_part(&name, &state[at..], if at == 0 { 0 } else { GOES_ON });
            name = next(&name);
        }
    }
    fn get(&self, name: &[u8]) -> Option<Vec<u8>> {
        let mut name: [u8; 32] = name.try_into().ok()?;
        let (mut state, size) = self.part(&name, 0)?;
        while state.len() < size {
            name = next(&name);
            let (part, left) = self.part(&name, GOES_ON)?;
            if left != size - state.len() {
                return None;
            }
            state.extend(part);
        }
        Some(state)
    }
}

/// The first messages with early data that came in the last seconds, by a part of their names, so
/// that the data of each counts once, whichever worker it comes to. Each word is a place: 32 bits
/// of the name, and the second in which it came. Where no place is free, early data waits for the
/// handshake, as it does with a name that only seems to be there.
pub struct Fresh {
    words: Common,
    start: Instant,
}
impl Fresh {
    /// For more of them than the handshakes that a few processors can do.
    const COUNT: usize = 1 << 17;
    fn new() -> io::Result<Self> {
        Ok(Self {
            words: Common::new(Self::COUNT)?,
            start: Instant::now(),
        })
    }
    fn is_new(&self, name: &[u8; 32], now: u32) -> bool {
        let first = word(name) as usize % (self.words.len() / WAYS) * WAYS;
        let places = &self.words[first..first + WAYS];
        let part = word(&name[8..]) >> 32 << 32;
        // One more, as the seconds are not whole.
        let life = AGAIN.as_secs() as u32 + 1;
        let is_there = |own: u64| own != 0 && now.saturating_sub(own as u32) <= life;
        let count = || {
            let own = places.iter().map(|place| place.load(SeqCst));
            own.filter(|own| own >> 32 << 32 == part && is_there(*own))
                .count()
        };
        let take = |place: &AtomicU64| {
            let old = place.load(SeqCst);
            let new = part | u64::from(now);
            !is_there(old) && place.compare_exchange(old, new, SeqCst, SeqCst).is_ok()
        };
        // Another worker can have taken a place for the same one meanwhile, and then the later one
        // of the two sees both.
        count() == 0 && places.iter().any(take) && count() == 1
    }
}
/// What a server asks about early data.
pub struct First {
    pub fresh: Rc<Fresh>,
    /// Whether the keys of the tickets were there before this server, so that it cannot know what
    /// came right before its start.
    pub is_late: bool,
}
impl Once for First {
    fn is_new(&self, name: &[u8; 32]) -> bool {
        let is_ready = !self.is_late || self.fresh.start.elapsed() > AGAIN;
        is_ready && self.fresh.is_new(name, since_epoch().as_secs() as u32)
    }
}

/// The keys of the tickets where no file has them. Each worker makes the next one out of the
/// present one at the same time, so that they agree without a word, and the last one stays for
/// the tickets that are out. Nobody can go back to those before that.
pub struct Changing(RefCell<Chain>);
#[derive(Clone)]
struct Chain {
    seed: [u8; 32],
    keys: Vec<TicketKey>,
    /// When the next one comes, and how long each stays, in seconds.
    next: u64,
    life: u64,
}
impl Drop for Chain {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.seed);
    }
}
impl Chain {
    fn key(&self) -> Option<TicketKey> {
        let part = |what: &[u8]| hmac(256, &self.seed, what);
        TicketKey::new(&[&part(b"name")[..16], &part(b"key")].concat())
    }
    /// Go on to the key of the present time.
    fn go_on(&mut self) {
        let now = since_epoch().as_secs();
        while self.next <= now {
            let next = hash(256, &[&b"next"[..], &self.seed].concat());
            self.seed.copy_from_slice(&next);
            let key = self.key();
            self.keys.splice(..0, key);
            self.keys.truncate(2);
            self.next += self.life;
        }
    }
}
impl Changing {
    fn new(life: Duration) -> io::Result<Self> {
        let life = life.as_secs().max(1);
        let mut chain = Chain {
            seed: random()?,
            keys: Vec::new(),
            next: since_epoch().as_secs() + life,
            life,
        };
        chain.keys.extend(chain.key());
        Ok(Self(RefCell::new(chain)))
    }
    /// The same ones for a configuration whose sessions last for another time. Those that come
    /// later are others, so that nobody who saw the memory of this one can tell them.
    fn with_life(&self, life: Duration) -> io::Result<Self> {
        let mut chain = self.0.borrow().clone();
        let seed = hmac(256, &chain.seed, &random::<32>()?);
        chain.seed.copy_from_slice(&seed);
        chain.life = life.as_secs().max(1);
        chain.next = chain.next.min(since_epoch().as_secs() + chain.life);
        Ok(Self(RefCell::new(chain)))
    }
    /// Forget the keys whose time is over. The answer is how long the present one lasts.
    pub fn go_on(&self) -> Duration {
        let mut chain = self.0.borrow_mut();
        chain.go_on();
        Duration::from_secs(chain.next.saturating_sub(since_epoch().as_secs()))
    }
}
impl Keys for Changing {
    fn keys(&self) -> Vec<TicketKey> {
        self.go_on();
        self.0.borrow().keys.clone()
    }
}
/// Those of ssl_session_ticket_key.
pub struct Given(pub Vec<TicketKey>);
impl Keys for Given {
    fn keys(&self) -> Vec<TicketKey> {
        self.0.clone()
    }
}

/// What the workers share under a configuration. A reload takes it from the one before, so that
/// what its clients have stays good, and what they did still counts.
pub struct Memory {
    /// The turn of those that change files, whose file is there once a location lets clients do so.
    pub names: dav::Names,
    /// The counts of stub_status.
    pub tally: Rc<Tally>,
    /// The zones by name, with the sizes that the configuration gives them.
    pub zones: Vec<(Vec<u8>, usize, Rc<Kept>)>,
    /// Nothing for a server without TLS.
    pub keys: Option<Rc<Changing>>,
    /// Nothing where no server takes early data, nor did under the configuration before.
    pub fresh: Option<Rc<Fresh>>,
    /// Those of limit_req_zone and limit_conn_zone, by the numbers that the settings have.
    pub limits: Vec<Option<limits::Zone>>,
    pub caches: Vec<Arc<cache::Zone>>,
    /// What the connection IDs of QUIC come from, and its tokens where no file says so.
    pub quic: Rc<Seed>,
}
/// Memory that a directive names. One can speak of it ahead of the one that makes it.
pub struct Declared {
    /// The block that names it. Another one would count other things there.
    pub world: World,
    pub name: Vec<u8>,
    pub kind: Use,
    pub size: Option<usize>,
    /// The key as it is written and as it is used, and the time between two requests.
    pub key: Option<(Vec<u8>, Value, u64)>,
}
impl Memory {
    /// Get the zones, and for a server with TLS keys that each last for LIFE, and what early data
    /// needs if one takes any.
    pub fn new<'a>(
        zones: &[Declared],
        caches: impl Iterator<Item = &'a cache::Plan>,
        (life, has_early): (Option<Duration>, bool),
        before: Option<&Self>,
    ) -> Result<Self, String> {
        let failed = |error| format!("mmap() failed ({})", cause(&error));
        let tally = match before {
            Some(before) => Rc::clone(&before.tally),
            None => Rc::new(Tally::new().map_err(failed)?),
        };
        let mut memory = Self {
            names: before.map_or_else(Default::default, |before| before.names.clone()),
            tally,
            zones: Vec::new(),
            keys: None,
            fresh: match before.and_then(|before| before.fresh.clone()) {
                None if has_early => Some(Rc::new(Fresh::new().map_err(failed)?)),
                known => known,
            },
            limits: Vec::new(),
            caches: Vec::new(),
            quic: match before {
                Some(before) => Rc::clone(&before.quic),
                None => Rc::new(Seed::new().map_err(|error| cause(&error))?),
            },
        };
        for plan in caches {
            let known = before.iter().flat_map(|before| &before.caches);
            let same = known
                .map(|zone| &**zone)
                .find(|zone| zone.plan.name == plan.name);
            memory.caches.push(Arc::new(cache::Zone::new(plan, same)?));
        }
        for zone in zones {
            let name = shown(&zone.name);
            // One without a size ends the reading later, behind what is said of the syntax.
            let size = zone.size.unwrap_or(1);
            let Some((text, key, period)) = &zone.key else {
                memory.limits.push(None);
                if matches!(zone.kind, Use::Servers | Use::Cache(_)) {
                    continue;
                }
                let zones = before.iter().flat_map(|before| &before.zones);
                let mut same = zones.filter(|known| known.0 == zone.name && known.1 == size);
                let kept = match same.next() {
                    Some((.., kept)) => Rc::clone(kept),
                    None if life.is_none() => continue,
                    None => Rc::new(Kept::new(size).map_err(failed)?),
                };
                memory.zones.push((zone.name.clone(), size, kept));
                continue;
            };
            let zones = before
                .iter()
                .flat_map(|before| before.limits.iter().flatten());
            let mut same = zones.filter(|known| {
                known.name == zone.name && known.size == size && known.kind == zone.kind
            });
            let table = match same.next() {
                Some(known) if known.text != *text => {
                    let what = match zone.kind {
                        Use::Requests => "limit_req",
                        _ => "limit_conn_zone",
                    };
                    return Err(format!(
                        "{what} \"{name}\" uses the \"{}\" key while previously it used the \
                         \"{}\" key",
                        shown(text),
                        shown(&known.text)
                    ));
                }
                Some(known) => Rc::clone(&known.table),
                None => Rc::new(Table::new(size).map_err(failed)?),
            };
            memory.limits.push(Some(limits::Zone {
                name: zone.name.clone(),
                size,
                kind: zone.kind,
                text: text.clone(),
                key: key.clone(),
                period: *period,
                table,
            }));
        }
        if let Some(life) = life {
            let keys = match before.and_then(|before| before.keys.as_ref()) {
                Some(keys) => keys.with_life(life),
                None => Changing::new(life),
            };
            memory.keys = Some(Rc::new(keys.map_err(failed)?));
        }
        Ok(memory)
    }
}

#[test]
fn sessions_in_their_places() {
    let kept = Kept::new(1).unwrap();
    // As many as fit, and one more, which takes the place of one of them.
    let names = [0, 1, 2, 3, 4, 5, 6, 7, 8].map(|number| [number; 32]);
    let count = || {
        names
            .iter()
            .filter(|name| kept.get(&name[..]).is_some())
            .count()
    };
    for (number, name) in names.iter().enumerate() {
        kept.put(name, &[number as u8; 94]);
        assert_eq!(kept.get(name), Some(vec![number as u8; 94]));
        assert_eq!(count(), (number + 1).min(WAYS));
    }
    // What is said of a name again counts from then on, and takes no other place.
    kept.put(&names[8], b"new");
    assert_eq!(kept.get(&names[8]), Some(b"new".to_vec()));
    assert_eq!(count(), WAYS);
    assert_eq!(kept.get(b"short"), None);
    // One with a certificate takes several places, and is gone with any of them.
    let kept = Kept::new(1 << 16).unwrap();
    let long: Vec<u8> = (0..2000).map(|at| at as u8).collect();
    kept.put(&names[1], &long);
    assert_eq!(kept.get(&names[1]), Some(long));
    // A client that asks for one of the others gets nothing, whatever its certificate has there.
    let mut name = names[1];
    for _ in 1..2000usize.div_ceil(PART) {
        name = next(&name);
        assert!(kept.part(&name, GOES_ON).is_some());
        assert_eq!(kept.get(&name), None);
    }
    let count = || {
        let places = kept.words.chunks_exact(PLACE);
        places.filter(|place| place[5].load(SeqCst) != 0).count()
    };
    assert_eq!(count(), 2000usize.div_ceil(PART));
    let last = kept
        .words
        .chunks_exact(PLACE)
        .rposition(|place| place[5].load(SeqCst) != 0);
    kept.words[last.unwrap() * PLACE].store(0, SeqCst);
    assert_eq!(kept.get(&names[1]), None);
    let kept = Kept::new(1).unwrap();
    for (number, name) in names.iter().enumerate() {
        kept.put(name, &[number as u8; 94]);
    }
    let count = || {
        names
            .iter()
            .filter(|name| kept.get(&name[..]).is_some())
            .count()
    };
    // One that was only written in part.
    kept.words[PLACE - 1].fetch_xor(1, SeqCst);
    assert_eq!(count(), WAYS - 1);
}
#[test]
fn first_messages_count_once() {
    let fresh = Fresh::new().unwrap();
    let life = AGAIN.as_secs() as u32 + 1;
    let name = |bucket: u8, number: u8| {
        let mut name = [0; 32];
        (name[0], name[15]) = (bucket, number);
        name
    };
    assert!(fresh.is_new(&name(1, 1), 1000));
    assert!(!fresh.is_new(&name(1, 1), 1000));
    assert!(!fresh.is_new(&name(1, 1), 1000 + life));
    // The clock can go back.
    assert!(!fresh.is_new(&name(1, 1), 900));
    assert!(fresh.is_new(&name(2, 1), 1000));
    // With all places taken nobody can tell, until the time of the others is over.
    let taken = (2..20).filter(|number| fresh.is_new(&name(1, *number), 1001));
    assert_eq!(taken.count(), WAYS - 1);
    assert!(fresh.is_new(&name(1, 1), 1001 + life));
    // Of two that come at the same time, no more than one counts.
    let threads = 4;
    let gate = std::sync::Barrier::new(threads);
    std::thread::scope(|scope| {
        let run = |_| {
            scope.spawn(|| {
                let tried = (0..200).map(|number| {
                    gate.wait();
                    fresh.is_new(&name(3 + number % 100, number + 1), 1000)
                });
                tried.collect::<Vec<_>>()
            })
        };
        let runs: Vec<_> = (0..threads).map(run).collect();
        let found: Vec<_> = runs.into_iter().map(|run| run.join().unwrap()).collect();
        for number in 0..200 {
            assert!(found.iter().filter(|own| own[number]).count() <= 1);
        }
    });
}
#[test]
fn keys_that_change() {
    let first = Changing::new(Duration::from_secs(100)).unwrap();
    let ticket = |own: &Changing| own.keys().len();
    assert_eq!(ticket(&first), 1);
    // Two workers come to the same key, and the one before the last is gone.
    let second = Changing(first.0.clone());
    let names = |own: &Changing| -> Vec<[u8; 16]> {
        let keys = own.keys();
        keys.iter().map(TicketKey::name).collect()
    };
    let start = names(&first)[0];
    for own in [&first, &second] {
        own.0.borrow_mut().next -= 100;
    }
    let next = names(&first);
    assert_eq!(next, names(&second));
    assert!(next.len() == 2 && next[1] == start);
    // After a reload the present keys stay, and later ones are new.
    let third = first.with_life(Duration::from_secs(100)).unwrap();
    assert_eq!(names(&third), next);
    for own in [&second, &third] {
        own.0.borrow_mut().next -= 100;
    }
    assert_ne!(names(&second)[0], names(&third)[0]);
    assert_eq!(names(&second)[1], names(&third)[1]);
    first.0.borrow_mut().next -= 200;
    assert!(!names(&first).contains(&start));
}
