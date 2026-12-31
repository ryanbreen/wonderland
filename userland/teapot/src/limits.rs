//! limit_req and limit_conn: what a client does at all workers together, and what it may do.
use crate::{conf::*, log::shown, serve::Exchange, upstream::Group, value::Value};
use bu_sys::Common;
use std::{
    cell::OnceCell,
    hash::{BuildHasher, RandomState},
    io,
    ops::Range,
    rc::Rc,
    sync::atomic::Ordering::SeqCst,
    time::{Duration, Instant},
};

/// What the workers share a zone for.
#[derive(Clone, Copy, PartialEq)]
pub enum Use {
    Sessions,
    /// What responders said of the certificates of clients.
    Statuses,
    Requests,
    Connections,
    /// The keys of a cache for the answers of one kind of server.
    Cache(Protocol),
    /// What is known of the servers of a group, which has memory of its own for it.
    Servers,
}

/// A zone of limit_req_zone or of limit_conn_zone.
pub struct Zone {
    pub name: Vec<u8>,
    pub size: usize,
    pub kind: Use,
    /// The key as it is written, and as it is used.
    pub text: Vec<u8>,
    pub key: Value,
    /// The nanoseconds from one request to the next.
    pub period: u64,
    pub table: Rc<Table>,
}

/// limit_req: how many requests may come ahead of their time, and how many of those go on at
/// once.
#[derive(Clone)]
pub struct Requests {
    pub zone: usize,
    pub burst: u64,
    pub delay: u64,
}

/// What came of the limits, for the variables.
#[derive(Clone, Copy, PartialEq)]
pub enum Verdict {
    Passed,
    Delayed,
    Rejected,
}
impl Verdict {
    pub fn name(self, is_dry: bool) -> &'static [u8] {
        match (self, is_dry) {
            (Self::Passed, _) => b"PASSED",
            (Self::Delayed, false) => b"DELAYED",
            (Self::Delayed, true) => b"DELAYED_DRY_RUN",
            (Self::Rejected, false) => b"REJECTED",
            (Self::Rejected, true) => b"REJECTED_DRY_RUN",
        }
    }
}

/// The counts of a zone, in memory that the workers share. Each key has a few places where it
/// can be, as a hash of it says that no client can work out. No worker waits for another: every
/// change is one atomic step, which is tried again if somebody was faster.
///
/// For requests a place is two words: the hash, and the time at which the client is no longer
/// ahead of its rate. A time that is over says nothing, so nobody has to clear it. For
/// connections it is one word, the hash above a count of 16 bits, and zero where it is free.
pub struct Table {
    words: Common,
    hashes: [RandomState; 2],
    start: Instant,
    /// What this worker counts at each place.
    own: OnceCell<Common>,
}
/// The words that belong together, which are two or four lines of a cache.
const REQUEST_GROUP: usize = 32;
const CONNECTION_GROUP: usize = 16;
/// The time at the start of a table, so far from zero that one period less is a time too.
const START: u64 = 1 << 62;

/// Why a connection does not get in.
#[derive(Debug, PartialEq)]
pub enum Refusal {
    Limit,
    Full,
}

impl Table {
    pub fn new(size: usize) -> io::Result<Self> {
        let count = (size / 8 / REQUEST_GROUP).max(1) * REQUEST_GROUP;
        Ok(Self {
            words: Common::new(count)?,
            hashes: [RandomState::new(), RandomState::new()],
            start: Instant::now(),
            own: OnceCell::new(),
        })
    }
    fn now(&self) -> u64 {
        START + self.start.elapsed().as_nanos() as u64
    }
    /// A hash of the key, and the words where it can be.
    fn places(&self, key: &[u8], group: usize) -> (u64, Range<usize>) {
        let [tag, place] = [0, 1].map(|number| self.hashes[number].hash_one(key));
        let first = (place % (self.words.len() / group) as u64) as usize * group;
        (tag, first..first + group)
    }

    /// Count a request, one of which may come in each period, and BURST more ahead of that. The
    /// answer is the place, or nothing for one too many, and how far the client is ahead.
    fn request(&self, key: &[u8], period: u64, burst: u64) -> (Option<usize>, u64) {
        self.request_at(self.now(), key, period, burst)
    }
    fn request_at(&self, now: u64, key: &[u8], period: u64, burst: u64) -> (Option<usize>, u64) {
        let (tag, places) = self.places(key, REQUEST_GROUP);
        let place = loop {
            let mut oldest = (u64::MAX, places.start, 0);
            let mut found = None;
            for place in places.clone().step_by(2) {
                let known = self.words[place].load(SeqCst);
                if known == tag {
                    found = Some(place);
                    break;
                }
                let time = self.words[place + 1].load(SeqCst);
                if time < oldest.0 {
                    oldest = (time, place, known);
                }
            }
            if let Some(place) = found {
                break place;
            }
            // Take the place of the client that has been quiet longest.
            let (time, place, known) = oldest;
            let own = &self.words[place..];
            if own[0].compare_exchange(known, tag, SeqCst, SeqCst).is_ok() {
                // This fails if another worker has counted a request of this client already.
                let _ = own[1].compare_exchange(time, now - period, SeqCst, SeqCst);
                break place;
            }
        };
        let time = &self.words[place + 1];
        let mut known = time.load(SeqCst);
        loop {
            let next = known.saturating_add(period).max(now);
            let ahead = next - now;
            if u128::from(ahead) > u128::from(burst) * u128::from(period) {
                return (None, ahead);
            }
            match time.compare_exchange_weak(known, next, SeqCst, SeqCst) {
                Ok(_) => return (Some(place), ahead),
                Err(other) => known = other,
            }
        }
    }
    /// Forget a request that another limit refused.
    fn take_back(&self, place: usize, period: u64) {
        self.words[place + 1].fetch_sub(period, SeqCst);
    }

    /// Count a connection, of which there may be MOST at once. The answer is its place.
    fn enter(&self, key: &[u8], most: u16) -> Result<usize, Refusal> {
        let (tag, places) = self.places(key, CONNECTION_GROUP);
        let tag = tag >> 16;
        // One word alone would be free with this hash.
        let tag = tag.max(1);
        loop {
            let (mut count, mut own, mut free) = (0, None, None);
            for place in places.clone() {
                let word = self.words[place].load(SeqCst);
                if word == 0 {
                    free = free.or(Some((place, tag << 16)));
                } else if word >> 16 == tag {
                    count += word & 0xffff;
                    own = Some((place, word));
                }
            }
            if count >= u64::from(most) {
                return Err(Refusal::Limit);
            }
            let (place, word) = own.or(free).ok_or(Refusal::Full)?;
            let known = if word & 0xffff == 0 { 0 } else { word };
            // A worker can be killed between any two steps. Then one too many is taken back, which
            // lasts only as long as the others stay.
            self.note(place, true);
            let place_word = &self.words[place];
            if place_word
                .compare_exchange(known, word + 1, SeqCst, SeqCst)
                .is_ok()
            {
                return Ok(place);
            }
            self.note(place, false);
        }
    }
    fn leave(&self, place: usize) {
        self.take_out(place, 1);
        self.note(place, false);
    }
    /// Count so many connections less at a place, which is free without any.
    fn take_out(&self, place: usize, count: u64) {
        let less = |word: u64| match word & 0xffff > count {
            true => Some(word - count),
            false => Some(0),
        };
        let _ = self.words[place].fetch_update(SeqCst, SeqCst, less);
    }
    /// Say that this worker counts one more at a place, or one less.
    fn note(&self, place: usize, is_more: bool) {
        if let Some(own) = self.own.get() {
            let (word, one) = (&own[place / 4], 1 << (place % 4 * 16));
            match is_more {
                true => word.fetch_add(one, SeqCst),
                false => word.fetch_sub(one, SeqCst),
            };
        }
    }
}

/// What one worker counts for limit_conn and for groups, in memory that the master has too. A
/// worker that is killed takes nothing back itself, and its clients would never get in again.
/// Each word is for four places of a table, whose counts have 16 bits, or for one server.
pub struct Journal {
    tables: Vec<(Rc<Table>, Common)>,
    groups: Vec<(Rc<Group>, Common)>,
}
impl Journal {
    pub fn new(config: &Config) -> io::Result<Self> {
        let zones = config.memory.limits.iter().flatten();
        let zones = zones.filter(|zone| zone.kind == Use::Connections);
        let own = zones.map(|zone| {
            let own = Common::new(zone.table.words.len().div_ceil(4))?;
            Ok((Rc::clone(&zone.table), own))
        });
        let tables = own.collect::<io::Result<_>>()?;
        let mut groups: Vec<(Rc<Group>, Common)> = Vec::new();
        for group in config.all().flat_map(|own| &own.groups) {
            // Each proxy_pass has its own number for the same group.
            if groups.iter().any(|(known, _)| Rc::ptr_eq(known, group)) {
                continue;
            }
            if let Some(own) = group.journal()? {
                groups.push((Rc::clone(group), own));
            }
        }
        Ok(Self { tables, groups })
    }
    /// Begin to write it, in the worker.
    pub fn begin(self) {
        for (table, own) in self.tables {
            let _ = table.own.set(own);
        }
        for (group, own) in self.groups {
            group.begin(own);
        }
    }
    /// Take back what the worker did not, once it is gone.
    pub fn take_back(&self) {
        for (group, own) in &self.groups {
            group.take_back(own);
        }
        for (table, own) in &self.tables {
            for (number, word) in own.iter().enumerate() {
                let word = word.load(SeqCst);
                for part in (0..4).filter(|_| word != 0) {
                    match word >> (part * 16) & 0xffff {
                        0 => (),
                        count => table.take_out(number * 4 + part, count),
                    }
                }
            }
        }
    }
}

/// A connection that counts until this goes away.
pub struct Hold {
    table: Rc<Table>,
    place: usize,
}
impl Drop for Hold {
    fn drop(&mut self) {
        self.table.leave(self.place);
    }
}

/// How many requests somebody is ahead, with three digits.
fn excess(ahead: u64, period: u64) -> String {
    let thousandths = (u128::from(ahead) * 1000).div_ceil(period.into());
    format!("{}.{:03}", thousandths / 1000, thousandths % 1000)
}

impl Exchange {
    /// The key of a zone for this request. An empty one is not counted.
    fn key_of(&mut self, zone: &Zone, most: usize) -> Option<Vec<u8>> {
        let key = self.expand(&zone.key);
        if key.len() > most {
            let text = format!(
                "the value of the \"{}\" key is more than {most} bytes: \"{}\"",
                shown(&zone.text),
                shown(&key[..key.len().min(2000)])
            );
            self.log(Level::Error, &text);
            return None;
        }
        Some(key).filter(|key| !key.is_empty())
    }

    /// limit_req, once for each request of a client. The answer is how long it has to wait, or
    /// the code for one that is too early.
    pub fn limit_requests(&mut self) -> Result<Duration, u16> {
        let settings = self.settings();
        if self.request_limit.is_some() || settings.limit_req.is_empty() {
            return Ok(Duration::ZERO);
        }
        let config = Rc::clone(&self.config);
        let is_dry = settings.limit_req_dry_run;
        let dry = if is_dry { " dry run," } else { "" };
        let mut counted = Vec::new();
        // The longest wait, and what the log says of it.
        let mut wait = (Duration::ZERO, String::new());
        for limit in settings.limit_req.iter() {
            let Some(zone) = &config.memory.limits[limit.zone] else {
                continue;
            };
            let Some(key) = self.key_of(zone, 65535) else {
                continue;
            };
            let name = shown(&zone.name);
            let (place, ahead) = zone.table.request(&key, zone.period, limit.burst);
            let excess = excess(ahead, zone.period);
            let Some(place) = place else {
                for (table, place, period) in counted {
                    Table::take_back(table, place, period);
                }
                self.request_limit = Some((Verdict::Rejected, is_dry));
                let text = format!("limiting requests,{dry} excess: {excess} by zone \"{name}\"");
                self.log(settings.limit_req_log_level, &text);
                return match is_dry {
                    true => Ok(Duration::ZERO),
                    false => Err(settings.limit_req_status),
                };
            };
            counted.push((&*zone.table, place, zone.period));
            let free = zone.period.saturating_mul(limit.delay);
            let time = Duration::from_nanos(ahead.saturating_sub(free));
            if time > wait.0 {
                let text = format!("delaying request,{dry} excess: {excess}, by zone \"{name}\"");
                wait = (time, text);
            }
        }
        if counted.is_empty() {
            return Ok(Duration::ZERO);
        }
        let (time, text) = wait;
        // The original waits in whole milliseconds, and shorter waits are none.
        if time < Duration::from_millis(1) {
            self.request_limit = Some((Verdict::Passed, false));
            return Ok(Duration::ZERO);
        }
        self.request_limit = Some((Verdict::Delayed, is_dry));
        let level = match settings.limit_req_log_level {
            Level::Error => Level::Warn,
            Level::Warn => Level::Notice,
            _ => Level::Info,
        };
        self.log(level, &text);
        Ok(if is_dry { Duration::ZERO } else { time })
    }

    /// Ask for the connection again, for a server that has it now in the place of another one.
    /// What it counted where this one counts too gives way, so that nothing counts twice.
    pub fn limit_again(&mut self) -> Result<(), u16> {
        let (settings, config) = (self.settings(), Rc::clone(&self.config));
        let own = settings.limit_conn.iter();
        let own: Vec<_> = own
            .filter_map(|(number, _)| config.memory.limits[*number].as_ref())
            .collect();
        self.holds
            .retain(|hold| !own.iter().any(|zone| Rc::ptr_eq(&zone.table, &hold.table)));
        self.connection_limit = None;
        self.limit_connections()
    }
    /// limit_conn: count the connection as long as this request lasts, or give the code for one
    /// too many.
    pub fn limit_connections(&mut self) -> Result<(), u16> {
        let settings = self.settings();
        if self.connection_limit.is_some() {
            return Ok(());
        }
        let config = Rc::clone(&self.config);
        let is_dry = settings.limit_conn_dry_run;
        let doing = match self.talk {
            Some(_) => crate::session::BEGINS,
            None => "",
        };
        for &(number, most) in settings.limit_conn.iter() {
            let Some(zone) = &config.memory.limits[number] else {
                continue;
            };
            let Some(key) = self.key_of(zone, 255) else {
                continue;
            };
            let name = shown(&zone.name);
            let refusal = match zone.table.enter(&key, most) {
                Ok(place) => {
                    self.connection_limit = Some((Verdict::Passed, false));
                    let table = Rc::clone(&zone.table);
                    self.holds.push(Rc::new(Hold { table, place }));
                    continue;
                }
                Err(refusal) => refusal,
            };
            self.holds.clear();
            self.connection_limit = Some((Verdict::Rejected, is_dry));
            if refusal == Refusal::Full {
                let text = format!("no memory in limit_conn_zone \"{name}\"");
                self.log(Level::Crit, &(text + doing));
            } else {
                let dry = if is_dry { ", dry run," } else { "" };
                let text = format!("limiting connections{dry} by zone \"{name}\"");
                self.log(settings.limit_conn_log_level, &(text + doing));
            }
            return match is_dry {
                true => Ok(()),
                false => Err(settings.limit_conn_status),
            };
        }
        Ok(())
    }
}

#[test]
fn requests_ahead_of_their_time() {
    let table = Table::new(32 << 10).unwrap();
    let mut now = START;
    let ask = |now, key: &str, burst| {
        let (place, ahead) = table.request_at(now, key.as_bytes(), 1000, burst);
        (place.is_some(), ahead)
    };
    assert_eq!(ask(now, "a", 1), (true, 0));
    assert_eq!(ask(now, "a", 1), (true, 1000));
    // What is refused does not count, and another client is on its own.
    assert_eq!(ask(now, "a", 1), (false, 2000));
    assert_eq!(ask(now, "b", 0), (true, 0));
    now += 400;
    assert_eq!(ask(now, "a", 1), (false, 1600));
    now += 600;
    assert_eq!(ask(now, "a", 1), (true, 1000));
    // Time that nobody used is gone.
    now += 1_000_000;
    assert_eq!(ask(now, "a", 1), (true, 0));
    let (place, _) = table.request_at(now, b"a", 1000, 1);
    table.take_back(place.unwrap(), 1000);
    assert_eq!(ask(now, "a", 1), (true, 1000));
    // More clients than there are places for: the ones of late stay.
    for number in 0..10_000 {
        assert_eq!(ask(now + number, &number.to_string(), 0), (true, 0));
    }
    assert!(!ask(now + 10_000, "9999", 0).0);
}
#[test]
fn connections_that_come_and_go() {
    let table = Table::new(1).unwrap();
    let enter = |key: &str, most| table.enter(key.as_bytes(), most);
    let first = enter("a", 2).unwrap();
    assert_eq!(enter("a", 2), Ok(first));
    assert_eq!(enter("a", 2), Err(Refusal::Limit));
    table.leave(first);
    assert_eq!(enter("a", 2), Ok(first));
    for place in [first, first] {
        table.leave(place);
    }
    assert!(table.words.iter().all(|word| word.load(SeqCst) == 0));
    // No connection gets in uncounted where all places are taken.
    let results: Vec<_> = (0..200).map(|key| enter(&key.to_string(), 1)).collect();
    let count = results.iter().filter(|result| result.is_ok()).count();
    assert_eq!(count, table.words.len());
    assert!(results.iter().all(|one| *one != Err(Refusal::Limit)));
}
