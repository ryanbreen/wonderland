//! proxy_cache_path: the answers of other servers that are kept in files, and what the workers
//! know of them together.
//!
//! The file of an answer is this server's own format, numbers with the low byte first:
//! ```text
//! 8 bytes  "BUCACHE1"
//! 8 bytes  when it stops being fresh, in seconds since 1970
//! 8 bytes  for how many seconds after that it may go out while a new one is on its way
//! 8 bytes  for how many seconds after that it may go out in place of an error
//! 4 bytes  the size of the key, and as many for each of the next two parts
//! the key, the names that Vary has with a digest of what the client sent for them, and the
//! head of the answer as text; the body is the rest of the file, without chunks
//! ```
use crate::{
    conf::Protocol,
    log::{cause, shown, since_epoch},
    proxy::Head,
    serve::as_path,
};
use bu_sys::Common;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt},
    },
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering::SeqCst},
        Arc, Weak,
    },
    time::{Duration, Instant},
};

/// The digest of a key, which names the file.
pub type Id = [u8; 16];

pub fn digest(parts: &[&[u8]]) -> Id {
    let mut out = Id::default();
    if let Some(mut digest) = bu_hash::new("md5", None) {
        parts.iter().for_each(|part| digest.update(part));
        out.copy_from_slice(&digest.finish());
    }
    out
}

/// How much is done at once, and how long the pause behind it is.
#[derive(Clone, Copy)]
pub struct Pace {
    pub files: u64,
    pub sleep: Duration,
    pub threshold: Duration,
}
impl Default for Pace {
    fn default() -> Self {
        Self {
            files: 100,
            sleep: Duration::from_millis(50),
            threshold: Duration::from_millis(200),
        }
    }
}

/// What proxy_cache_path or fastcgi_cache_path says.
#[derive(Clone)]
pub struct Plan {
    /// The kind of server whose answers it keeps.
    pub protocol: Protocol,
    pub name: Vec<u8>,
    pub size: usize,
    pub path: Vec<u8>,
    /// How many digits the names of the folders have, the outer one first.
    pub levels: Vec<usize>,
    /// Whether an answer on its way here is in proxy_temp_path or its like.
    pub uses_temp: bool,
    pub inactive: Duration,
    pub max_size: u64,
    pub min_free: u64,
    pub manager: Pace,
    pub loader: Pace,
}
pub struct Zone {
    pub plan: Plan,
    table: Arc<Table>,
}

/// What is known of a key.
#[derive(Clone, Copy, Default)]
struct Known {
    id: [u64; 2],
    /// When it was asked for last, in milliseconds.
    used: u64,
    uses: u64,
    /// The size of its file, or nothing without one.
    size: u64,
    /// Until when somebody gets a new answer, in milliseconds.
    busy: u64,
}
/// The words of one, of a group of them behind the word that locks it, and of the head of a table.
const WORDS: usize = 6;
const WAYS: usize = 16;
const GROUP: usize = 1 + WAYS * WORDS;
const HEAD: usize = 2;
/// How long a lock of memory holds at most. Whoever has one longer was killed.
const HELD: u64 = 1000;

/// The keys of a zone, in memory that the workers share. Each has a few places where it can be,
/// and the one that was not asked for the longest makes room for a new one.
struct Table {
    /// Until when somebody looks after the files, and whether those of before were found.
    words: Common,
}
/// A lock of a group, until this goes away.
struct Lock<'a>(&'a AtomicU64, u64);
impl Drop for Lock<'_> {
    fn drop(&mut self) {
        let _ = self.0.compare_exchange(self.1, 0, SeqCst, SeqCst);
    }
}
fn milliseconds() -> u64 {
    since_epoch().as_millis() as u64
}
pub fn seconds() -> u64 {
    since_epoch().as_secs()
}

impl Table {
    fn new(size: usize) -> io::Result<Self> {
        let groups = (size / 8 / GROUP).max(1);
        Ok(Self {
            words: Common::new(HEAD + groups * GROUP)?,
        })
    }
    fn groups(&self) -> usize {
        (self.words.len() - HEAD) / GROUP
    }
    fn lock(&self, group: usize) -> (Lock<'_>, &[AtomicU64]) {
        let start = HEAD + group * GROUP;
        let lock = &self.words[start];
        loop {
            let now = milliseconds().max(1);
            let free = match lock.load(SeqCst) {
                since if since != 0 && now.saturating_sub(since) > HELD => since,
                _ => 0,
            };
            if lock.compare_exchange(free, now, SeqCst, SeqCst).is_ok() {
                let words = &self.words[start + 1..start + GROUP];
                return (Lock(lock, now), words);
            }
            std::thread::yield_now();
        }
    }
    fn load(words: &[AtomicU64]) -> Known {
        let word = |place: usize| words[place].load(SeqCst);
        Known {
            id: [word(0), word(1)],
            used: word(2),
            uses: word(3),
            size: word(4),
            busy: word(5),
        }
    }
    fn store(words: &[AtomicU64], known: &Known) {
        let all = [known.id[0], known.id[1], known.used, known.uses];
        let all = all.into_iter().chain([known.size, known.busy]);
        for (word, value) in words.iter().zip(all) {
            word.store(value, SeqCst);
        }
    }
    /// Look at a key, and change what is known of it. The other answer is a key whose file has to
    /// go, since it made room for this one.
    fn with<T>(&self, id: &Id, act: impl FnOnce(&mut Known) -> T) -> (T, Option<Id>) {
        let name = split(id);
        let group = (name[0] % self.groups() as u64) as usize;
        let (_lock, words) = self.lock(group);
        let mut oldest = (u64::MAX, 0);
        let mut place = None;
        for (number, words) in words.chunks_exact(WORDS).enumerate() {
            let known = Self::load(words);
            if known.id == name {
                place = Some(number);
                break;
            }
            if known.used < oldest.0 {
                oldest = (known.used, number);
            }
        }
        let own = |number: usize| &words[number * WORDS..][..WORDS];
        let mut gone = None;
        let (number, mut known) = match place {
            Some(number) => (number, Self::load(own(number))),
            None => {
                let before = Self::load(own(oldest.1));
                gone = (before.size > 0).then(|| join(before.id));
                let known = Known {
                    id: name,
                    ..Known::default()
                };
                (oldest.1, known)
            }
        };
        let result = act(&mut known);
        Self::store(own(number), &known);
        (result, gone)
    }
    /// All that is known.
    fn all(&self) -> Vec<Known> {
        let mut all = Vec::new();
        for group in 0..self.groups() {
            let (_lock, words) = self.lock(group);
            let known = words.chunks_exact(WORDS).map(Self::load);
            all.extend(known.filter(|known| known.id != [0; 2]));
        }
        all
    }
    /// Forget a key if nobody has asked for it since then.
    fn forget(&self, before: &Known) -> bool {
        let group = (before.id[0] % self.groups() as u64) as usize;
        let (_lock, words) = self.lock(group);
        let mut all = words.chunks_exact(WORDS);
        let same = all.find(|words| {
            let known = Self::load(words);
            known.id == before.id && known.used == before.used
        });
        if let Some(words) = same {
            Self::store(words, &Known::default());
        }
        same.is_some()
    }
}
fn split(id: &Id) -> [u64; 2] {
    let word = |at: usize| id[at..at + 8].try_into().map_or(0, u64::from_ne_bytes);
    [word(0), word(8)]
}
fn join(id: [u64; 2]) -> Id {
    let mut out = Id::default();
    out[..8].copy_from_slice(&id[0].to_ne_bytes());
    out[8..].copy_from_slice(&id[1].to_ne_bytes());
    out
}

/// The right to get a new answer for a key, which others see until this goes away.
pub struct Claim {
    zone: Arc<Zone>,
    id: Id,
    until: u64,
}
impl Claim {
    /// Hold it for this long from now on.
    pub fn hold(&mut self, time: Duration) {
        let until = milliseconds() + time.as_millis() as u64;
        if until < self.until + 1000 {
            return;
        }
        let known = |known: &mut Known| {
            let is_own = known.busy == self.until;
            if is_own {
                known.busy = until;
            }
            is_own
        };
        if self.zone.known(&self.id, known) {
            self.until = until;
        }
    }
}
impl Drop for Claim {
    fn drop(&mut self) {
        self.zone.known(&self.id, |known| {
            if known.busy == self.until {
                known.busy = 0;
            }
        });
    }
}

/// An answer that is kept.
pub struct Entry {
    pub id: Id,
    pub until: u64,
    pub grace: u64,
    pub grace_for_errors: u64,
    pub head: Head,
    pub file: File,
    /// Where the body is, and all of it where it is small.
    pub from: u64,
    pub to: u64,
    pub start: Vec<u8>,
}
/// What a look for one finds.
pub enum Found {
    Entry(Box<Entry>),
    /// Another client got an answer that varies by these fields, as it asked for them.
    Other(Vec<u8>),
    Nothing,
}
const MAGIC: &[u8; 8] = b"BUCACHE1";
const FIXED: usize = 44;
/// How much is read of a file at first, and how much where that is too little for what is ahead of
/// the body.
const LOOK: usize = 1 << 13;
const PART: usize = 1 << 16;
/// How large a part is to go to its file by itself.
const LARGE: usize = 1 << 14;

impl Zone {
    pub fn new(plan: &Plan, before: Option<&Self>) -> Result<Self, String> {
        let name = shown(&plan.name);
        let table = match before {
            Some(before) if before.plan.path != plan.path => {
                return Err(format!(
                    "cache \"{name}\" uses the \"{}\" cache path while previously it used the \
                     \"{}\" cache path",
                    shown(&plan.path),
                    shown(&before.plan.path)
                ))
            }
            Some(before) if before.plan.levels != plan.levels => {
                return Err(format!("cache \"{name}\" had previously different levels"))
            }
            Some(before) if before.plan.size == plan.size => Arc::clone(&before.table),
            _ => {
                let table = Table::new(plan.size);
                let failed = |error| format!("mmap() failed ({})", cause(&error));
                Arc::new(table.map_err(failed)?)
            }
        };
        Ok(Self {
            plan: plan.clone(),
            table,
        })
    }
    /// Look at what is known of a key, and change it.
    fn known<T>(&self, id: &Id, act: impl FnOnce(&mut Known) -> T) -> T {
        let (result, gone) = self.table.with(id, act);
        if let Some(gone) = gone {
            let _ = fs::remove_file(as_path(&self.path(&gone)));
        }
        result
    }
    fn path(&self, id: &Id) -> Vec<u8> {
        let name: String = id.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut path = self.plan.path.clone();
        let mut end = name.len();
        for size in &self.plan.levels {
            path.push(b'/');
            path.extend(&name.as_bytes()[end - size..end]);
            end -= size;
        }
        [&path[..], b"/", name.as_bytes()].concat()
    }

    /// Count a request for a key without an answer. The answer is how many there were.
    pub fn count(&self, id: &Id) -> u64 {
        self.known(id, |known| {
            known.used = milliseconds();
            known.uses += 1;
            known.uses
        })
    }
    /// Take the right to get a new answer, if nobody has it.
    pub fn claim(self: &Arc<Self>, id: &Id, time: Duration) -> Option<Claim> {
        let now = milliseconds();
        let until = now + time.as_millis() as u64;
        let is_free = self.known(id, |known| {
            let is_free = known.busy <= now;
            if is_free {
                (known.busy, known.used) = (until, now);
            }
            is_free
        });
        is_free.then(|| Claim {
            zone: Arc::clone(self),
            id: *id,
            until,
        })
    }
    /// Look for the answer to a key. ROOM is for reading, and VARIANT tells what the request has
    /// for the fields of a list.
    pub fn find(
        &self,
        id: &Id,
        key: &[u8],
        room: &mut Vec<u8>,
        variant: impl FnOnce(&[u8]) -> Id,
    ) -> io::Result<Found> {
        let file = match File::open(as_path(&self.path(id))) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Found::Nothing),
            Err(error) => return Err(error),
        };
        room.resize(PART, 0);
        let mut size = LOOK;
        let mut count = file.read_at(&mut room[..size], 0)?;
        if count == size && Entry::front(room) > size {
            size = PART;
            count = file.read_at(room, 0)?;
        }
        let Some((mut entry, vary, from)) = Entry::read(*id, key, &room[..count], file) else {
            return Ok(Found::Nothing);
        };
        if let Some((names, theirs)) = vary {
            if variant(names) != theirs {
                return Ok(Found::Other(names.into()));
            }
        }
        entry.to = match count < size {
            true => {
                entry.start = room[from..count].into();
                count as u64
            }
            false => entry.file.metadata()?.len(),
        };
        self.known(id, |known| {
            (known.used, known.size) = (milliseconds(), entry.to);
            known.uses += 1;
        });
        Ok(Found::Entry(entry))
    }
    /// Say that an answer is as good as a new one.
    pub fn renew(&self, entry: &mut Entry, life: Life) -> io::Result<()> {
        (entry.until, entry.grace) = (life.until, life.grace);
        entry.grace_for_errors = life.grace_for_errors;
        let mut options = OpenOptions::new();
        let file = match options.write(true).open(as_path(&self.path(&entry.id))) {
            // It was given up since.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            other => other?,
        };
        // Another answer can have taken its place, and has a life of its own.
        let [own, other] = [&entry.file, &file].map(|file| {
            let found = file.metadata()?;
            io::Result::Ok((found.dev(), found.ino()))
        });
        match own? == other? {
            true => file.write_all_at(&life.bytes(), 8),
            false => Ok(()),
        }
    }
}
/// How long an answer is good.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Life {
    pub until: u64,
    pub grace: u64,
    pub grace_for_errors: u64,
}
impl Life {
    fn bytes(self) -> Vec<u8> {
        let all = [self.until, self.grace, self.grace_for_errors];
        all.iter().flat_map(|word| word.to_le_bytes()).collect()
    }
}
type Vary<'a> = Option<(&'a [u8], Id)>;
impl Entry {
    /// How much there is ahead of the body.
    fn front(bytes: &[u8]) -> usize {
        let size = |at: usize| bytes[at..at + 4].try_into().map_or(0, u32::from_le_bytes);
        let all = [size(32), size(36), size(40)].map(|size| size as usize);
        all.iter()
            .fold(FIXED, |all, size| all.saturating_add(*size))
    }
    /// Read the beginning of a file, whose head has to be there. Nothing means that it is for
    /// another key, or no file of this kind.
    fn read<'a>(
        id: Id,
        key: &[u8],
        bytes: &'a [u8],
        file: File,
    ) -> Option<(Box<Self>, Vary<'a>, usize)> {
        let (fixed, rest) = bytes.split_at_checked(FIXED)?;
        if !fixed.starts_with(MAGIC) {
            return None;
        }
        let word = |at: usize| fixed[at..at + 8].try_into().map_or(0, u64::from_le_bytes);
        let size = |at: usize| fixed[at..at + 4].try_into().map_or(0, u32::from_le_bytes) as usize;
        let (own, rest) = rest.split_at_checked(size(32))?;
        let (vary, rest) = rest.split_at_checked(size(36))?;
        if own != key {
            return None;
        }
        let (head, _) = Head::read(rest.get(..size(40))?).ok()??;
        let from = FIXED + size(32) + size(36) + size(40);
        let vary = vary
            .split_at_checked(vary.len().wrapping_sub(16))
            .and_then(|(names, theirs)| Some((names, theirs.try_into().ok()?)));
        let entry = Self {
            id,
            until: word(8),
            grace: word(16),
            grace_for_errors: word(24),
            head,
            file,
            from: from as u64,
            to: 0,
            start: Vec::new(),
        };
        Some((Box::new(entry), vary, from))
    }
}

/// An answer on its way into a cache.
pub struct Store {
    zone: Arc<Zone>,
    id: Id,
    file: File,
    /// The name that it has until all of it is here.
    path: Vec<u8>,
    waiting: Vec<u8>,
    /// How many bytes are in the file.
    size: u64,
    is_done: bool,
}
/// What is ahead of the body.
pub struct Front<'a> {
    pub key: &'a [u8],
    pub vary: Vary<'a>,
    pub life: Life,
    pub head: &'a Head,
}
impl Store {
    pub fn new(zone: &Arc<Zone>, id: Id, folder: &[u8], front: &Front<'_>) -> io::Result<Self> {
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let own = zone.path(&id);
        let end = own.iter().rposition(|byte| *byte == b'/').unwrap_or(0);
        let number = NUMBER.fetch_add(1, SeqCst);
        let name = format!(".{}-{number}", std::process::id());
        let path = match zone.plan.uses_temp {
            true => [folder, &own[end..], name.as_bytes()].concat(),
            false => [&own[..], name.as_bytes()].concat(),
        };
        let open = || {
            let mut options = OpenOptions::new();
            options.read(true).write(true).create(true).truncate(true);
            options.mode(0o600).open(as_path(&path))
        };
        let file = match open() {
            Err(error) if error.kind() == io::ErrorKind::NotFound && !zone.plan.uses_temp => {
                zone.make_folders(&own[..end])?;
                open()?
            }
            other => other?,
        };
        let mut head = format!("HTTP/1.1 {:03} ", front.head.status).into_bytes();
        head.extend(&front.head.reason);
        head.extend(b"\r\n");
        for (name, value) in &front.head.fields {
            head.extend([&name[..], b": ", value, b"\r\n"].concat());
        }
        head.extend(b"\r\n");
        let vary = front.vary.map(|(names, id)| [names, &id].concat());
        let vary = vary.unwrap_or_default();
        let mut waiting = [&MAGIC[..], &front.life.bytes()].concat();
        for part in [front.key, &vary, &head] {
            waiting.extend((part.len() as u32).to_le_bytes());
        }
        for part in [front.key, &vary, &head] {
            waiting.extend(part);
        }
        Ok(Self {
            zone: Arc::clone(zone),
            id,
            file,
            path,
            waiting,
            size: 0,
            is_done: false,
        })
    }
    pub fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() < LARGE {
            self.waiting.extend(bytes);
            return match self.waiting.len() < PART {
                true => Ok(()),
                false => self.flush(),
            };
        }
        let both = [&self.waiting[..], bytes].map(io::IoSlice::new);
        let count = self.file.write_vectored(&both)?;
        self.size += count as u64;
        // What the first call left, if anything.
        let ahead = count.min(self.waiting.len());
        self.waiting.drain(..ahead);
        self.flush()?;
        let rest = &bytes[count - ahead..];
        self.file.write_all(rest)?;
        self.size += rest.len() as u64;
        Ok(())
    }
    /// Have all that is here so far in the file. If this fails, nobody knows how much of it is.
    pub fn flush(&mut self) -> io::Result<()> {
        self.file.write_all(&self.waiting)?;
        self.size += self.waiting.len() as u64;
        self.waiting.clear();
        Ok(())
    }
    /// The file, and how much is in it.
    pub fn whole(&self) -> (&File, u64) {
        (&self.file, self.size)
    }
    /// All of the answer is here, and others can have it.
    pub fn finish(mut self) -> io::Result<()> {
        self.flush()?;
        let own = self.zone.path(&self.id);
        let end = own.iter().rposition(|byte| *byte == b'/').unwrap_or(0);
        let mut moved = fs::rename(as_path(&self.path), as_path(&own));
        if matches!(&moved, Err(error) if error.kind() == io::ErrorKind::NotFound) {
            self.zone.make_folders(&own[..end])?;
            moved = fs::rename(as_path(&self.path), as_path(&own));
        }
        if matches!(&moved, Err(error) if error.kind() == io::ErrorKind::CrossesDevices) {
            // The other half of the way is within one file system, so that nobody sees a part.
            let base = self
                .path
                .iter()
                .rposition(|byte| *byte == b'/')
                .unwrap_or(0);
            let name = [&own[..end], &self.path[base..]].concat();
            let copied = fs::copy(as_path(&self.path), as_path(&name));
            moved = copied.and_then(|_| fs::rename(as_path(&name), as_path(&own)));
            if moved.is_err() {
                let _ = fs::remove_file(as_path(&name));
            }
            let _ = fs::remove_file(as_path(&self.path));
        }
        moved?;
        self.is_done = true;
        let size = self.size;
        self.zone.known(&self.id, |known| {
            (known.used, known.size) = (milliseconds(), size);
        });
        Ok(())
    }
}
impl Drop for Store {
    fn drop(&mut self) {
        if !self.is_done {
            let _ = fs::remove_file(as_path(&self.path));
        }
    }
}

// What happens beside the requests.

/// How often the files of a cache are looked after.
const ROUND: Duration = Duration::from_secs(10);
/// How old an answer on its way is that nobody brings any more.
const LOST: Duration = Duration::from_secs(3600);

/// Look after the files of caches for as long as they are there. Of all workers one does so at a
/// time.
pub fn look_after(zones: &[Arc<Zone>]) -> io::Result<()> {
    let zones: Vec<Weak<Zone>> = zones.iter().map(Arc::downgrade).collect();
    let act = move || {
        while let Some(zones) = zones.iter().map(Weak::upgrade).collect::<Option<Vec<_>>>() {
            zones.iter().for_each(|zone| zone.manage());
            drop(zones);
            std::thread::sleep(ROUND);
        }
    };
    let builder = std::thread::Builder::new().name("cache".into());
    builder.spawn(act).map(drop)
}
/// Does so much at once, and then lets others use the disk.
struct Turns {
    pace: Pace,
    count: u64,
    began: Instant,
}
impl Turns {
    fn new(pace: Pace) -> Self {
        Self {
            pace,
            count: 0,
            began: Instant::now(),
        }
    }
    fn next(&mut self) {
        self.count += 1;
        if self.count >= self.pace.files.max(1) || self.began.elapsed() >= self.pace.threshold {
            std::thread::sleep(self.pace.sleep);
            *self = Self::new(self.pace);
        }
    }
}
impl Zone {
    fn manage(&self) {
        let [until, is_loaded] = [0, 1].map(|place| &self.table.words[place]);
        let (now, known) = (milliseconds(), until.load(SeqCst));
        // Another worker that did this last does it again, unless it is gone.
        let limit = now + ROUND.as_millis() as u64 * 9 / 10;
        if known > now && known < now + 2 * HELD * 10
            || until
                .compare_exchange(known, limit, SeqCst, SeqCst)
                .is_err()
        {
            return;
        }
        let stays = || until.store(milliseconds() + ROUND.as_millis() as u64 * 9 / 10, SeqCst);
        if is_loaded.load(SeqCst) == 0 {
            let mut turns = Turns::new(self.plan.loader);
            self.load(as_path(&self.plan.path), 0, &mut turns, &stays);
            is_loaded.store(1, SeqCst);
        }
        self.clean(&stays);
        stays();
    }
    /// Find the files that were there before this server.
    fn load(&self, folder: &Path, depth: usize, turns: &mut Turns, stays: &dyn Fn()) {
        let Ok(list) = fs::read_dir(folder) else {
            return;
        };
        for item in list.flatten() {
            let (path, name) = (item.path(), item.file_name());
            let name = name.as_bytes();
            if let Some(size) = self.plan.levels.get(depth) {
                if name.len() == *size {
                    self.load(&path, depth + 1, turns, stays);
                }
                continue;
            }
            stays();
            turns.next();
            let Some(id) = name.get(..32).and_then(id_of) else {
                continue;
            };
            let Ok(found) = item.metadata() else {
                continue;
            };
            if name.len() > 32 {
                let age = found.modified().ok().and_then(|time| time.elapsed().ok());
                if name[32] == b'.' && age.is_some_and(|age| age > LOST) {
                    let _ = fs::remove_file(&path);
                }
            } else if self.path(&id) == path.as_os_str().as_bytes() {
                self.known(&id, |known| {
                    if known.size == 0 {
                        (known.used, known.size) = (milliseconds(), found.len());
                        known.uses = known.uses.max(1);
                    }
                });
            }
        }
    }
    /// Give up what nobody asked for in a long time, and what is too much.
    fn clean(&self, stays: &dyn Fn()) {
        let block = |size: u64| size.next_multiple_of(4096);
        let mut all = self.table.all();
        all.sort_unstable_by_key(|known| known.used);
        let mut total: u64 = all.iter().map(|known| block(known.size)).sum();
        let mut free = u64::MAX;
        if self.plan.min_free > 0 {
            if let Ok(found) = bu_sys::statfs(as_path(&self.plan.path)) {
                let unit = u64::try_from(found.f_frsize).unwrap_or(0);
                free = found.f_bavail.saturating_mul(unit);
            }
        }
        let last = milliseconds().saturating_sub(self.plan.inactive.as_millis() as u64);
        let mut turns = Turns::new(self.plan.manager);
        for known in &all {
            let is_too_much = total > self.plan.max_size || free < self.plan.min_free;
            if known.used >= last && !is_too_much {
                break;
            }
            if known.size == 0 && known.used >= last || !self.table.forget(known) {
                continue;
            }
            if known.size > 0 {
                let _ = fs::remove_file(as_path(&self.path(&join(known.id))));
                total -= block(known.size);
                free = free.saturating_add(block(known.size));
                stays();
                turns.next();
            }
        }
    }
    fn make_folders(&self, folder: &[u8]) -> io::Result<()> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(as_path(folder))
    }
}
fn id_of(name: &[u8]) -> Option<Id> {
    let mut id = Id::default();
    for (byte, digits) in id.iter_mut().zip(name.chunks_exact(2)) {
        let digit = |digit: u8| match digit {
            b'0'..=b'9' => Some(digit - b'0'),
            b'a'..=b'f' => Some(digit - b'a' + 10),
            _ => None,
        };
        *byte = digit(digits[0])? << 4 | digit(digits[1])?;
    }
    Some(id)
}

#[cfg(test)]
fn plan(name: &str) -> Plan {
    let path = std::env::temp_dir().join(format!("teapot-cache-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir(&path).unwrap();
    Plan {
        protocol: Protocol::Http,
        name: b"z".to_vec(),
        size: 8192,
        path: path.into_os_string().into_encoded_bytes(),
        levels: vec![1, 2],
        uses_temp: false,
        inactive: Duration::from_secs(600),
        max_size: u64::MAX,
        min_free: 0,
        manager: Pace::default(),
        loader: Pace::default(),
    }
}
#[cfg(test)]
fn keep(zone: &Arc<Zone>, key: &[u8], vary: Vary<'_>, body: &[u8]) -> Id {
    let text = b"HTTP/1.1 200 OK\r\nX-A: b\r\n\r\n";
    let (head, _) = Head::read(text).unwrap().unwrap();
    let life = Life {
        until: 7,
        grace: 8,
        grace_for_errors: 9,
    };
    let front = Front {
        key,
        vary,
        life,
        head: &head,
    };
    let id = digest(&[key]);
    let mut store = Store::new(zone, id, b"", &front).unwrap();
    store.put(body).unwrap();
    store.finish().unwrap();
    id
}
#[test]
fn an_answer_in_its_file() {
    let plan = plan("file");
    let zone = Arc::new(Zone::new(&plan, None).unwrap());
    let (large, mut room) = (vec![b'x'; 3 * PART], Vec::new());
    for body in [&b"body"[..], &large] {
        let id = keep(&zone, b"key", Some((b"a,b", [1; 16])), body);
        let mut find = |key: &[u8], own| zone.find(&id, key, &mut room, |_| own).unwrap();
        let Found::Entry(mut entry) = find(b"key", [1; 16]) else {
            panic!("nothing is there");
        };
        assert_eq!(
            (entry.until, entry.grace, entry.grace_for_errors),
            (7, 8, 9)
        );
        assert_eq!(
            (entry.head.field("x-a"), entry.to - entry.from),
            (Some(&b"b"[..]), body.len() as u64)
        );
        assert_eq!(entry.start, if body.len() < LOOK { body } else { b"" });
        let mut all = vec![0; body.len()];
        entry.file.read_exact_at(&mut all, entry.from).unwrap();
        assert!(all == body);
        assert!(matches!(find(b"key", [2; 16]), Found::Other(names) if names == b"a,b"));
        assert!(matches!(find(b"other", [1; 16]), Found::Nothing));
        let life = Life {
            until: 70,
            ..Life::default()
        };
        zone.renew(&mut entry, life).unwrap();
        assert!(
            matches!(find(b"key", [1; 16]), Found::Entry(own) if own.until == 70 && own.grace == 0)
        );
    }
    // One that is not whole leaves nothing, and a file of another kind is no answer.
    let id = digest(&[b"key"]);
    let path = zone.path(&id);
    assert_eq!(
        fs::read_dir(as_path(&path).parent().unwrap())
            .unwrap()
            .count(),
        1
    );
    for size in [0, 9, FIXED, FIXED + 5] {
        let text = fs::read(as_path(&path)).unwrap();
        fs::write(as_path(&path), &text[..size]).unwrap();
        assert!(matches!(
            zone.find(&id, b"key", &mut room, |_| [1; 16]).unwrap(),
            Found::Nothing
        ));
        fs::write(as_path(&path), &text).unwrap();
    }
    fs::remove_dir_all(as_path(&plan.path)).unwrap();
}
#[test]
fn a_new_time_is_for_its_own_answer() {
    let plan = plan("renew");
    let zone = Arc::new(Zone::new(&plan, None).unwrap());
    let until = |id| match zone.find(id, b"key", &mut Vec::new(), |_| [0; 16]) {
        Ok(Found::Entry(entry)) => (entry.until, Some(entry)),
        _ => (0, None),
    };
    let id = keep(&zone, b"key", None, b"old");
    let (before, entry) = until(&id);
    let mut entry = entry.unwrap();
    let life = Life {
        until: before + 5,
        ..Life::default()
    };
    zone.renew(&mut entry, life).unwrap();
    assert_eq!(until(&id).0, before + 5);
    // Another one takes its place, or it goes.
    keep(&zone, b"key", None, b"new");
    zone.renew(&mut entry, life).unwrap();
    assert_eq!(until(&id).0, before);
    fs::remove_file(as_path(&zone.path(&id))).unwrap();
    zone.renew(&mut entry, life).unwrap();
    fs::remove_dir_all(as_path(&plan.path)).unwrap();
}
#[test]
fn what_a_cache_gives_up() {
    let mut plan = plan("clean");
    let zone = Arc::new(Zone::new(&plan, None).unwrap());
    let ids = [0, 1, 2, 3].map(|number| {
        std::thread::sleep(Duration::from_millis(3));
        keep(&zone, &[number], None, b"body")
    });
    let left = |zone: &Zone| ids.map(|id| as_path(&zone.path(&id)).exists());
    // Another server finds them, and a file on its way that nobody brings.
    let lost = as_path(&[&zone.path(&ids[0])[..], b".1-1"].concat()).to_owned();
    fs::write(&lost, b"").unwrap();
    let old = std::time::SystemTime::now() - 2 * LOST;
    File::open(&lost).unwrap().set_modified(old).unwrap();
    plan.max_size = 3 * 4096;
    let other = Arc::new(Zone::new(&plan, None).unwrap());
    other.manage();
    assert!(!lost.exists());
    assert_eq!(left(&other).iter().filter(|is_there| **is_there).count(), 3);
    // The oldest ones go first, and one that was asked for is not old.
    for number in [1, 2, 3, 0] {
        std::thread::sleep(Duration::from_millis(3));
        keep(&zone, &[number], None, b"body");
    }
    std::thread::sleep(Duration::from_millis(3));
    let found = zone.find(&ids[1], &[1], &mut Vec::new(), |_| [0; 16]);
    assert!(matches!(found, Ok(Found::Entry(_))));
    plan.max_size = 2 * 4096;
    let same = Zone::new(&plan, Some(&zone)).unwrap();
    same.clean(&|| ());
    assert_eq!(left(&same), [true, true, false, false]);
    plan.inactive = Duration::ZERO;
    std::thread::sleep(Duration::from_millis(3));
    Zone::new(&plan, Some(&zone)).unwrap().clean(&|| ());
    assert_eq!(left(&same), [false; 4]);
    plan.path.push(b'x');
    assert!(Zone::new(&plan, Some(&zone)).is_err());
    plan.path.pop();
    fs::remove_dir_all(as_path(&plan.path)).unwrap();
}
#[test]
fn one_claim_at_a_time() {
    let plan = plan("claim");
    let zone = Arc::new(Zone::new(&plan, None).unwrap());
    let (id, long) = (digest(&[b"key"]), Duration::from_secs(60));
    assert_eq!((zone.count(&id), zone.count(&id)), (1, 2));
    let mut first = zone.claim(&id, long).unwrap();
    assert!(zone.claim(&id, long).is_none() && zone.claim(&[9; 16], long).is_some());
    first.hold(2 * long);
    assert!(zone.claim(&id, long).is_none());
    drop(first);
    // One that lasts too long loses its right, and does not take that of the next one.
    let late = zone.claim(&id, Duration::ZERO).unwrap();
    let next = zone.claim(&id, long).unwrap();
    drop(late);
    assert!(zone.claim(&id, long).is_none());
    drop(next);
    assert!(zone.claim(&id, long).is_some());
    // More keys than there are places.
    let keys = (0..2000u32).map(|number| digest(&[&number.to_le_bytes()]));
    for id in keys {
        zone.count(&id);
    }
    assert_eq!(zone.table.all().len(), zone.table.groups() * WAYS);
    fs::remove_dir_all(as_path(&plan.path)).unwrap();
}
