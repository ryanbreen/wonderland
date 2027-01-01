//! proxy_cache: which requests get an answer that is kept, and which answers are.
use crate::{
    cache::{digest, seconds, Claim, Draft, Entry, Front, Id, Life, Store, Zone},
    conf::*,
    log::failure,
    proxy::{ignored, Head},
    reads::Job,
    request::Length,
    serve::Exchange,
    units,
    value::Value,
    vars::is_wanted,
};
use std::{
    fs::File,
    io,
    ops::RangeInclusive,
    sync::Arc,
    time::{Duration, Instant},
};

/// What came of the cache, for $upstream_cache_status.
#[derive(Clone, Copy, PartialEq)]
pub enum Kept {
    Miss,
    Bypass,
    Expired,
    Stale,
    Updating,
    Revalidated,
    Hit,
}
impl Kept {
    pub fn name(self) -> &'static [u8] {
        match self {
            Self::Miss => b"MISS",
            Self::Bypass => b"BYPASS",
            Self::Expired => b"EXPIRED",
            Self::Stale => b"STALE",
            Self::Updating => b"UPDATING",
            Self::Revalidated => b"REVALIDATED",
            Self::Hit => b"HIT",
        }
    }
}

/// The bit of "updating" in proxy_cache_use_stale, beside those of proxy_next_upstream.
pub const UPDATING: u16 = 0x800;
/// How often a request that waits for the answer to another one looks for it.
const LOOK: Duration = Duration::from_millis(50);

/// One request with a cache.
pub struct Caching {
    zone: Arc<Zone>,
    key: Vec<u8>,
    /// The name of the file, and whether there is one for the same key and other fields.
    id: Id,
    has_other: bool,
    /// The answer whose time is over.
    pub old: Option<Box<Entry>>,
    claim: Option<Claim>,
    may_store: bool,
    /// When this one no longer waits for the answer to another one.
    limit: Option<Instant>,
    store: Option<Store>,
    /// The look of a thread for it.
    looking: Option<Job<io::Result<Option<Draft>>>>,
}
/// What to do with a request.
pub enum Step {
    /// A thread looks for the answer.
    Later,
    Ask,
    Wait(Instant),
    Give(Kept, Box<Entry>),
    /// The answer whose time is over goes out, and this gets a new one.
    Update(Claim, Box<Entry>),
}

/// Whether the first range of a Range field begins so far behind that a cache is of no use.
fn is_far(field: &[u8], offset: u64) -> bool {
    let Some(rest) = field.strip_prefix(b"bytes=") else {
        return false;
    };
    let first = rest.split(|byte| *byte == b'-').next().unwrap_or_default();
    units::number(first.trim_ascii()).is_none_or(|first| first >= offset)
}
/// What follows a word of Cache-Control as a number.
fn number(list: &[u8], word: &[u8]) -> Option<Option<u64>> {
    let at = list.windows(word.len()).position(|part| part == word)?;
    let rest = &list[at + word.len()..];
    let size = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
    Some(units::number(&rest[..size]))
}
/// How long an answer is good. Nothing means that it is not kept.
fn life(head: &Head, status: u16, settings: &Onward, now: u64) -> Option<Life> {
    let heeds = |bit: u16| settings.ignore_headers & bit == 0;
    let field = |name, bit| head.field(name).filter(|_| heeds(bit));
    let mut control = Vec::new();
    for (name, value) in &head.fields {
        if heeds(ignored::CACHE_CONTROL) && name.eq_ignore_ascii_case(b"cache-control") {
            control.extend(value.to_ascii_lowercase());
            control.push(b',');
        }
    }
    let seconds = |word: &[u8]| number(&control, word).flatten().unwrap_or(0);
    let grace = seconds(b"stale-while-revalidate=");
    let good = |until| {
        Some(Life {
            until,
            grace,
            // Without a word about errors, the other one counts for them too.
            grace_for_errors: match number(&control, b"stale-if-error=") {
                Some(time) => time.unwrap_or(0),
                None => grace,
            },
        })
    };
    if let Some(value) = field("x-accel-expires", ignored::ACCEL_EXPIRES) {
        let time = match value.strip_prefix(b"@") {
            Some(at) => units::number(at),
            None => units::number(value).map(|time| match time {
                0 => 0,
                time => now.saturating_add(time),
            }),
        };
        match time {
            Some(0) => return None,
            Some(until) => return good(until),
            None => (),
        }
    }
    let has = |word: &[u8]| control.windows(word.len()).any(|part| part == word);
    if [&b"no-cache"[..], b"no-store", b"private"]
        .iter()
        .any(|word| has(word))
    {
        return None;
    }
    let age = number(&control, b"s-maxage=").or_else(|| number(&control, b"max-age="));
    if let Some(age) = age {
        let age = age.filter(|age| *age > 0)?;
        return good(now.saturating_add(age));
    }
    if let Some(date) = field("expires", ignored::EXPIRES) {
        let date = bu_http::date::parse(date)?;
        return u64::try_from(date)
            .ok()
            .filter(|date| *date > now)
            .and_then(good);
    }
    let valid = settings.cache_valid.iter();
    let (_, time) = valid.clone().find(|(codes, _)| codes.contains(&status))?;
    let time = time.as_secs();
    (time > 0).then(|| good(now.saturating_add(time)))?
}
/// The codes of proxy_cache_valid without any, and those of "any".
pub const USUAL: [u16; 3] = [200, 301, 302];
pub const ALL: RangeInclusive<u16> = 0..=999;

impl Exchange {
    /// A digest of what the request has for the fields that a list names.
    fn variant(&self, names: &[u8]) -> Id {
        let mut text = Vec::new();
        for name in names.split(|byte| *byte == b',') {
            text.extend(name);
            text.push(b':');
            let fields = self.request.fields();
            let own = fields.filter(|(known, _)| known.eq_ignore_ascii_case(name));
            for (number, part) in own
                .flat_map(|(_, value)| value.split(|byte| *byte == b','))
                .enumerate()
            {
                text.extend(if number == 0 { &b"="[..] } else { b"," });
                text.extend(part.trim_ascii());
            }
            text.push(b'\n');
        }
        digest(&[&text])
    }
    fn is_any(&mut self, values: &[Value]) -> bool {
        values.iter().any(|value| is_wanted(&self.expand(value)))
    }
    /// The cache of the location, if the request is one for it. The error is a code.
    pub fn caching(
        &mut self,
        settings: &Onward,
        protocol: Protocol,
        address: impl Fn() -> Option<Vec<u8>>,
    ) -> Result<Option<Caching>, u16> {
        let Some(name) = settings.cache.as_ref().filter(|_| settings.has_cache()) else {
            return Ok(None);
        };
        let name = self.expand(name);
        let is_for = |method: &[u8]| settings.cache_methods.iter().any(|own| own == method);
        if matches!(&name[..], b"" | b"off") || !is_for(&self.method) {
            return Ok(None);
        }
        let zones = &self.config.memory.caches;
        let Some(zone) = zones
            .iter()
            .find(|zone| zone.plan.name == name && zone.plan.protocol == protocol)
        else {
            let text = format!("cache \"{}\" not found", crate::log::shown(&name));
            self.log(Level::Error, &text);
            return Err(500);
        };
        let zone = Arc::clone(zone);
        let key = match &settings.cache_key {
            Some(key) => Some(self.expand(key)),
            None => address(),
        };
        // One key for all requests would give everybody the answer of the first one.
        let Some(key) = key else {
            return Ok(None);
        };
        let range = self.request.field("range");
        if range.is_some_and(|field| {
            let most = settings.cache_max_range_offset;
            most.is_some_and(|most| is_far(field, most))
        }) {
            self.kept = Some(Kept::Miss);
            return Ok(None);
        }
        Ok(Some(Caching {
            zone,
            id: digest(&[&key]),
            key,
            has_other: false,
            old: None,
            claim: None,
            // Nobody can tell the empty body for HEAD from one for GET.
            may_store: protocol == Protocol::Http || self.method != b"HEAD",
            limit: None,
            store: None,
            looking: None,
        }))
    }
}

impl Caching {
    /// Look for the answer, and say what to do. AIO names the threads that look for it, if it is not
    /// the worker itself, and OWNER gets their news.
    pub fn look(
        &mut self,
        x: &mut Exchange,
        settings: &Onward,
        room: &mut Vec<u8>,
        (aio, owner): (Option<&Value>, u64),
    ) -> Step {
        let Some(found) = self.find(x, room, aio, owner) else {
            return Step::Later;
        };
        let update = x.update.take();
        let entry = match found {
            Ok(entry) => entry,
            Err(error) => {
                x.log(
                    Level::Crit,
                    &failure("open()", b"the file of a cache", &error),
                );
                None
            }
        };
        if x.is_any(&settings.cache_bypass) {
            x.kept = Some(Kept::Bypass);
            return Step::Ask;
        }
        let now = seconds();
        let Some(entry) = entry else {
            return self.miss(x, settings);
        };
        if update.is_none() && entry.until >= now {
            return Step::Give(Kept::Hit, entry);
        }
        let times = [
            settings.connect_timeout,
            settings.send_timeout,
            settings.read_timeout,
        ];
        let is_update = update.is_some();
        self.claim = update.or_else(|| self.zone.claim(&self.id, times.iter().sum()));
        let may_wait = settings.cache_use_stale & UPDATING != 0
            || now - entry.until.min(now) <= entry.grace && entry.grace > 0;
        if may_wait && !is_update {
            if self.claim.is_none() {
                return Step::Give(Kept::Updating, entry);
            }
            // An update cannot wait for a body that is still on its way.
            let has_all = x.is_uploaded || x.request.body == Length::Nothing;
            // Nobody waits for an update, so it needs none for the page of its error.
            if settings.cache_background_update && has_all && !x.is_update {
                if let Some(claim) = self.claim.take() {
                    return Step::Update(claim, entry);
                }
            }
        }
        x.kept = Some(Kept::Expired);
        x.known = [None, None];
        if settings.cache_revalidate {
            let modified = entry.head.field("last-modified");
            let modified = modified
                .and_then(bu_http::date::parse)
                .map(bu_http::date::format);
            let etag = entry.head.field("etag").filter(|etag| !etag.is_empty());
            x.known = [modified.map(String::into_bytes), etag.map(<[u8]>::to_vec)];
        }
        self.old = Some(entry);
        Step::Ask
    }
    /// The answer, if there is one for a request like this. The first nothing means that a thread looks
    /// for it.
    fn find(
        &mut self,
        x: &mut Exchange,
        room: &mut Vec<u8>,
        aio: Option<&Value>,
        owner: u64,
    ) -> Option<io::Result<Option<Box<Entry>>>> {
        let mut found = match self.looking.take() {
            Some(job) => match job.take(owner) {
                Some(found) => found,
                None => {
                    self.looking = Some(job);
                    return None;
                }
            },
            None => {
                self.id = digest(&[&self.key]);
                self.has_other = false;
                self.read(x, room, aio, owner)?
            }
        };
        loop {
            let (entry, vary) = match found {
                Ok(Some(Draft { entry, vary })) => (entry, vary),
                Ok(None) => return Some(Ok(None)),
                Err(error) => return Some(Err(error)),
            };
            let other = vary.filter(|(names, theirs)| x.variant(names) != *theirs);
            let Some((names, _)) = other else {
                self.zone.give(&entry);
                // An answer to HEAD has no body, and nobody else can have it.
                let size = entry.to - entry.from;
                let has_none = x.is_head() || matches!(entry.head.status, 204 | 304);
                let is_whole = has_none || entry.head.length.is_none_or(|own| own == size);
                return Some(Ok(Some(entry).filter(|_| is_whole)));
            };
            // Another client got an answer that varies by these fields, as it asked for them.
            if std::mem::replace(&mut self.has_other, true) {
                return Some(Ok(None));
            }
            self.id = digest(&[&self.key, &x.variant(&names)]);
            found = self.read(x, room, aio, owner)?;
        }
    }
    /// Read the file for the present name, here or in a thread.
    fn read(
        &mut self,
        x: &mut Exchange,
        room: &mut Vec<u8>,
        aio: Option<&Value>,
        owner: u64,
    ) -> Option<io::Result<Option<Draft>>> {
        let Some(mut reader) = aio.and_then(|pool| x.reader(pool)) else {
            return Some(self.zone.read(&self.id, &self.key, room));
        };
        // The client of an update can be gone.
        reader.token = owner;
        let (zone, id, key) = (Arc::clone(&self.zone), self.id, self.key.clone());
        self.looking = Some(reader.start(move || zone.read(&id, &key, &mut Vec::new())));
        None
    }
    /// Nobody has an answer.
    fn miss(&mut self, x: &mut Exchange, settings: &Onward) -> Step {
        x.kept = Some(Kept::Miss);
        if self.limit.is_none() && self.zone.count(&self.id) < settings.cache_min_uses as u64 {
            self.may_store = false;
            return Step::Ask;
        }
        if !settings.cache_lock {
            return Step::Ask;
        }
        self.claim = self.zone.claim(&self.id, settings.cache_lock_age);
        if self.claim.is_some() {
            return Step::Ask;
        }
        let now = Instant::now();
        let limit = *(self.limit).get_or_insert(now + settings.cache_lock_timeout);
        if limit <= now {
            x.log(Level::Info, "cache lock timeout");
            self.may_store = false;
            return Step::Ask;
        }
        Step::Wait(limit.min(now + LOOK))
    }

    /// The fields that ask the server whether the answer whose time is over is still good.
    pub fn questions<'a>(&self, x: &'a Exchange) -> Vec<(&'static [u8], &'a [u8])> {
        let names = [&b"If-Modified-Since"[..], b"If-None-Match"];
        let known = names.into_iter().zip(&x.known);
        let known = known.filter(|_| self.old.is_some());
        known
            .filter_map(|(name, value)| Some((name, value.as_deref()?)))
            .collect()
    }
    /// The answer whose time is over, if the server says that it is still good.
    pub fn renewed(&mut self, x: &Exchange, settings: &Onward, head: &Head) -> Option<Box<Entry>> {
        if head.status != 304 || self.questions(x).is_empty() {
            return None;
        }
        let mut old = self.old.take()?;
        let (now, status) = (seconds(), old.head.status);
        let speaks = ["cache-control", "expires", "x-accel-expires"];
        let speaker = match speaks.iter().any(|name| head.field(name).is_some()) {
            true => head,
            false => &old.head,
        };
        if let Some(life) = life(speaker, status, settings, now) {
            if let Err(error) = self.zone.renew(&mut old, life) {
                x.log(
                    Level::Crit,
                    &failure("open()", b"the file of a cache", &error),
                );
            }
        }
        self.claim = None;
        Some(old)
    }
    /// The answer whose time is over, if it may go out in place of a failure of this kind.
    pub fn stale(&mut self, settings: &Onward, kind: u16, is_code: bool) -> Option<Box<Entry>> {
        let old = self.old.as_ref()?;
        let age = seconds().saturating_sub(old.until);
        let is_good =
            settings.cache_use_stale & kind != 0 || !is_code && age <= old.grace_for_errors;
        self.old.take().filter(|_| is_good && kind != 0)
    }

    /// Begin to keep an answer, if it is one to keep.
    pub fn begin(&mut self, x: &mut Exchange, settings: &Onward, head: &Head) {
        let heeds = |bit: u16| settings.ignore_headers & bit == 0;
        let life = life(head, head.status, settings, seconds());
        let Some(life) = life.filter(|_| self.may_store) else {
            return self.claim = None;
        };
        let mut names: Vec<Vec<u8>> = Vec::new();
        for (name, value) in &head.fields {
            if heeds(ignored::VARY) && name.eq_ignore_ascii_case(b"vary") {
                let list = value.split(|byte| *byte == b',').map(<[u8]>::trim_ascii);
                names.extend(list.map(<[u8]>::to_ascii_lowercase));
            }
        }
        names.retain(|name| !name.is_empty());
        let has_cookie = heeds(ignored::SET_COOKIE) && head.field("set-cookie").is_some();
        if has_cookie || names.iter().any(|name| name == b"*") || x.is_any(&settings.no_cache) {
            return self.claim = None;
        }
        let names = names.join(&b","[..]);
        let vary = (!names.is_empty()).then(|| (&names[..], x.variant(&names)));
        let id = match vary {
            Some((_, theirs)) if self.has_other => digest(&[&self.key, &theirs]),
            _ => digest(&[&self.key]),
        };
        let front = Front {
            key: &self.key,
            vary,
            life,
            head,
        };
        let folder = &settings.temp_path.0;
        match Store::new(&self.zone, id, folder, &front) {
            Ok(store) => self.store = Some(store),
            Err(error) => {
                let folder = if self.zone.plan.uses_temp {
                    folder
                } else {
                    &self.zone.plan.path
                };
                x.log(Level::Crit, &failure("open()", folder, &error));
            }
        }
    }
    pub fn is_storing(&self) -> bool {
        self.store.is_some()
    }
    /// Whether the answer can be one to keep.
    pub fn may_store(&self) -> bool {
        self.may_store
    }
    /// The file with all of the answer so far, and how much that is. One that has no room for it
    /// is given up, since nobody knows what it has.
    pub fn whole(&mut self, x: &Exchange) -> Option<(&File, u64)> {
        if let Some(Err(error)) = self.store.as_mut().map(Store::flush) {
            self.lose(x, "write()", &error);
        }
        self.store.as_ref().map(Store::whole)
    }
    /// Keep a part of the body.
    pub fn put(&mut self, x: &Exchange, bytes: &[u8]) {
        if let Some(store) = &mut self.store {
            if let Err(error) = store.put(bytes) {
                self.lose(x, "write()", &error);
            } else if let Some(claim) = self.claim.as_mut().filter(|_| self.old.is_some()) {
                // One of proxy_cache_lock has a time of its own.
                claim.hold(Duration::from_secs(60));
            }
        }
    }
    fn lose(&mut self, x: &Exchange, call: &str, error: &io::Error) {
        x.log(Level::Crit, &failure(call, &self.zone.plan.path, error));
        (self.store, self.claim) = (None, None);
    }
    /// The answer is over, and stays if all of it is here.
    pub fn end(&mut self, x: &Exchange, is_whole: bool) {
        if let Some(store) = self.store.take().filter(|_| is_whole) {
            if let Err(error) = store.finish() {
                self.lose(x, "rename()", &error);
            }
        }
        self.claim = None;
    }
}

/// Whether a field of the client is about an answer that it knows, or about a part of one. The
/// other server does not see it, since its answer is for all clients.
pub fn is_ours(lower: &[u8]) -> bool {
    matches!(
        lower,
        b"if-match" | b"if-none-match" | b"if-modified-since" | b"if-unmodified-since"
    ) || is_of_part(lower)
}
/// Whether a field asks for a part of an answer.
pub fn is_of_part(lower: &[u8]) -> bool {
    matches!(lower, b"range" | b"if-range")
}

#[test]
fn how_long_an_answer_is_good() {
    let said = |valid: &[(RangeInclusive<u16>, u64)], ignored| {
        let valid = valid
            .iter()
            .map(|(codes, time)| (codes.clone(), Duration::from_secs(*time)));
        SaidOnward {
            cache_valid: Some(std::rc::Rc::new(valid.collect())),
            ignore_headers: Some(ignored),
            ..SaidOnward::default()
        }
        .settle()
    };
    let until = |fields: &str, settings: &Onward| {
        let text = format!("HTTP/1.1 200 OK\r\n{fields}\r\n\r\n");
        let (head, _) = Head::read(text.as_bytes()).unwrap().unwrap();
        life(&head, 200, settings, 1000).map(|life| (life.until, life.grace, life.grace_for_errors))
    };
    let own = said(&[(200..=200, 5), (ALL, 6)], 0);
    let good = |until| Some((until, 0, 0));
    for (fields, expected) in [
        ("A: b", good(1005)),
        ("Cache-Control: public", good(1005)),
        ("Cache-Control: MAX-AGE=9", good(1009)),
        ("Cache-Control: max-age=9, s-maxage=8", good(1008)),
        ("Cache-Control: max-age=9\r\nCache-Control: private", None),
        ("Cache-Control: max-age=0", None),
        ("Cache-Control: max-age=\"9\"", None),
        ("Expires: Thu, 01 Jan 1970 01:00:00 GMT", good(3600)),
        ("Expires: 0", None),
        ("Expires: 0\r\nCache-Control: max-age=9", good(1009)),
        ("X-Accel-Expires: 0\r\nCache-Control: max-age=9", None),
        ("X-Accel-Expires: 7\r\nCache-Control: no-store", good(1007)),
        ("X-Accel-Expires: @2000", good(2000)),
        ("X-Accel-Expires: x", good(1005)),
        (
            "Cache-Control: max-age=9, stale-while-revalidate=3, stale-if-error=4",
            Some((1009, 3, 4)),
        ),
        (
            "Cache-Control: max-age=9, stale-while-revalidate=3",
            Some((1009, 3, 3)),
        ),
        (
            "Cache-Control: max-age=9, stale-while-revalidate=3, stale-if-error=0",
            Some((1009, 3, 0)),
        ),
    ] {
        assert_eq!(until(fields, &own), expected, "{fields}");
    }
    let deaf = said(&[(ALL, 6)], ignored::CACHE_CONTROL | ignored::EXPIRES);
    assert_eq!(
        until("Cache-Control: no-store\r\nExpires: 0", &deaf),
        good(1006)
    );
    assert_eq!(until("X-Accel-Expires: 0", &deaf), None);
    assert_eq!(until("A: b", &said(&[], 0)), None);
    assert_eq!(until("A: b", &said(&[(200..=200, 0), (ALL, 6)], 0)), None);
}
#[test]
fn ranges_that_begin_far_behind() {
    let is = |field: &str| is_far(field.as_bytes(), 5);
    assert!(is("bytes=5-6") && is("bytes=-2") && !is("bytes=1-2,8-9") && !is("lines=8-9"));
}
