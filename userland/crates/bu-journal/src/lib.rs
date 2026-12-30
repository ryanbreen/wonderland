//! The logs of Breenix as one journal: the messages that syslogd numbers in /var/log/journal, and the output of each
//! service and the kernel's messages, which blogd keeps in NAME.log with the time and the boot. Each log has an order of
//! its own, which is never changed. Among the logs the time since the start of the system counts, which nobody can set.
#![forbid(unsafe_code)]
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    rc::Rc,
};

mod line;
pub mod record;
mod show;
mod write;
use record::Record;
pub use record::{parts, FOLDER};
pub use show::{plain, visible, Format, Look, FORMATS, REFUSED};
pub use write::{Writer, ALL, FILE};

pub const LOGS: &str = "/var/log";
pub const KERNEL: &str = "kernel";
pub const INIT: &str = "init";
/// A service's log that blogd keeps begins with this.
const HEADER: &[u8] = b"BREENIX-LOG 1 ";
/// The transport of what a service or init wrote to its standard output or error.
const OUTPUT: &str = "stdout";
/// The journal among the names of the logs. No service has this one.
pub const STORE: &str = "";

/// One message. What a log does not say is None.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// Its number in the journal.
    pub number: Option<u64>,
    /// Microseconds from 1970, and from the start of the system.
    pub at: Option<i64>,
    pub since: Option<i64>,
    /// The identifier of the start of the system.
    pub boot: Option<Rc<str>>,
    pub host: Rc<[u8]>,
    /// The name and the process that the message gives itself.
    pub tag: Rc<[u8]>,
    pub tag_pid: Option<u32>,
    /// The process and the user that sent it, as the kernel says.
    pub pid: Option<u32>,
    pub uid: Option<u32>,
    pub level: Option<u8>,
    pub facility: Option<u8>,
    pub transport: &'static str,
    /// The service whose output it is, or whose process sent it.
    pub service: Option<Rc<str>>,
    pub text: Vec<u8>,
}

/// A start of the system.
#[derive(Clone, Debug, PartialEq)]
pub struct Boot {
    pub id: Rc<str>,
    /// Its first entry in the journal.
    first: Option<u64>,
    /// When it was by the clock, for logs that have no time since the start.
    start: Option<i64>,
}

/// Where a message goes among those of other logs: the start of the system, and the time since then.
type Key = (usize, i64);

/// How far a log has been read.
#[derive(Clone, Default)]
struct End {
    inode: u64,
    offset: u64,
    /// The first and the last number, in the journal.
    first: u64,
    last: u64,
    state: State,
}

/// What earlier lines of a log say about the next one.
#[derive(Clone, Default)]
struct State {
    boot: Option<Rc<str>>,
    at: Option<i64>,
    since: Option<i64>,
    key: Key,
}

pub struct Journal {
    folder: PathBuf,
    /// The folder of the journal, if there is one.
    store: Option<PathBuf>,
    host: Rc<[u8]>,
    /// The oldest one first.
    pub boots: Vec<Boot>,
    /// Logs that this user may not read.
    pub denied: Vec<PathBuf>,
    /// Rotated logs that are packed in another way.
    pub packed: Vec<PathBuf>,
    /// What is wrong with logs that were read.
    pub wrong: Vec<String>,
    ends: BTreeMap<String, End>,
    /// The size of all of the logs, with what a disk has for them.
    pub size: u64,
    logs: usize,
}

/// A log, and those that were rotated from it: the oldest first, and the current one last if there is one.
struct Family {
    name: String,
    files: Vec<PathBuf>,
    live: bool,
}

/// Which messages to read.
pub struct Ask<'a> {
    /// The services whose logs can have them, and `KERNEL`, `INIT`, and `STORE`.
    pub logs: &'a dyn Fn(&str) -> bool,
    pub takes: &'a dyn Fn(&Entry) -> bool,
    pub boot: Option<Rc<str>>,
    /// The newest message comes first.
    pub back: bool,
    pub most: usize,
}

/// The log that a file belongs to, and its age: 0 for the current one, and more for older ones.
fn place(name: &str) -> Option<(&str, u64)> {
    let base = name.strip_suffix(".gz").unwrap_or(name);
    let known = |name: &str| name.ends_with(".log");
    if known(base) {
        return (base == name).then_some((base, 0));
    }
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let (family, number) = base.rsplit_once(['.', '-'])?;
    if !known(family) || !digits(number) {
        return None;
    }
    let number: u64 = number.parse().ok()?;
    // logrotate's dateext gives a later log the larger number.
    let dated = base.as_bytes()[family.len()] == b'-';
    Some((family, if dated { u64::MAX - number } else { number }))
}

/// The service whose log this is.
fn service(log: &str) -> &str {
    log.strip_suffix(".log").unwrap_or(log)
}

fn is_packed(path: &Path) -> bool {
    path.extension().is_some_and(|end| end == "gz")
}

/// Give each line from an offset on to `take`, with whether its end is there, until that says no. The result is the
/// offset after the last whole line. No more than a part of the file is in memory, whether it is packed or not.
fn each_line(path: &Path, from: u64, take: &mut dyn FnMut(&[u8], bool) -> bool) -> io::Result<u64> {
    const PART: usize = 1 << 16;
    let mut file = File::open(path)?;
    if from > 0 {
        file.seek(SeekFrom::Start(from))?;
    }
    let packed = is_packed(path);
    let mut unpacker = bu_flate::GzipUnpacker::new();
    let (mut part, mut held, mut end) = (vec![0; PART], Vec::new(), from);
    // Hands out the whole lines, and keeps the rest.
    let mut lines = |held: &mut Vec<u8>| {
        let mut used = 0;
        let mut on = true;
        for line in held.split_inclusive(|&b| b == b'\n') {
            let Some(line) = line.strip_suffix(b"\n").filter(|_| on) else {
                break;
            };
            on = take(line, true);
            if on {
                used += line.len() + 1;
            }
        }
        held.drain(..used);
        end += used as u64;
        on
    };
    loop {
        let count = match file.read(&mut part) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            count => count?,
        };
        if count == 0 {
            break;
        }
        if !packed {
            held.extend_from_slice(&part[..count]);
            if !lines(&mut held) {
                return Ok(end);
            }
            continue;
        }
        let mut more = unpacker.unpack(&part[..count], &mut held, PART)?;
        loop {
            if !lines(&mut held) {
                return Ok(end);
            }
            if !more {
                break;
            }
            more = unpacker.unpack(&[], &mut held, PART)?;
        }
    }
    if packed && !unpacker.is_whole() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if !held.is_empty() {
        take(&held, false);
    }
    Ok(end)
}

/// Whether a log is damaged. The others can still be read.
fn damaged(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidInput
    )
}

impl Journal {
    /// The logs of a folder, and the journal in it or in its folder `journal`.
    pub fn open(folder: &Path) -> io::Result<Self> {
        // Only here do the logs belong to this system.
        let own = folder == Path::new(LOGS);
        let name = own.then(bu_sys::system_fields).and_then(Result::ok);
        let mut journal = Self {
            folder: folder.into(),
            store: None,
            host: name.map_or(Rc::from(&b""[..]), |name| name[1].as_bytes().into()),
            boots: Vec::new(),
            denied: Vec::new(),
            packed: Vec::new(),
            wrong: Vec::new(),
            ends: BTreeMap::new(),
            size: 0,
            logs: 0,
        };
        let families = journal.families()?;
        let files = journal.stored()?;
        journal.find_boots(&files, &families, own)?;
        Ok(journal)
    }

    /// Whether there are logs, and this user may read none of them.
    pub fn refused(&self) -> bool {
        !self.denied.is_empty() && self.is_empty()
    }

    /// Whether there are no logs that this user may read.
    pub fn is_empty(&self) -> bool {
        self.logs == 0
    }

    /// Whether syslogd has begun a journal here. One that this user may not read counts.
    pub fn is_begun(&self) -> bool {
        self.store.is_some()
    }

    /// The files of the journal.
    fn stored(&mut self) -> io::Result<Vec<(u64, PathBuf)>> {
        let mut store = self.folder.clone();
        let mut files = record::files(&store)?;
        if files.is_empty() {
            store.push("journal");
            files = match record::files(&store) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(files),
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    self.denied.push(store.clone());
                    Vec::new()
                }
                files => files?,
            };
        }
        self.store = Some(store);
        for (_, path) in &files {
            self.size += fs::metadata(path).map_or(0, |meta| meta.blocks() * 512);
            self.logs += 1;
        }
        Ok(files)
    }

    fn families(&mut self) -> io::Result<Vec<Family>> {
        let mut found: BTreeMap<String, Vec<(u64, PathBuf)>> = BTreeMap::new();
        self.denied.clear();
        self.packed.clear();
        (self.size, self.logs) = (0, 0);
        for entry in fs::read_dir(&self.folder)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let path = entry.path();
            let Some((family, age)) = place(&name) else {
                let end = path.extension().and_then(|end| end.to_str()).unwrap_or("");
                let stem = path.file_stem().and_then(|stem| stem.to_str());
                if ["xz", "bz2", "zst"].contains(&end) && stem.and_then(place).is_some() {
                    self.packed.push(path);
                }
                continue;
            };
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            if let Err(e) = File::open(&path) {
                if e.kind() == io::ErrorKind::PermissionDenied {
                    self.denied.push(path);
                }
                continue;
            }
            // Another program's NAME.log is not one of these.
            if !head(&path)
                .first()
                .is_some_and(|line| line.starts_with(HEADER))
            {
                continue;
            }
            self.size += meta.blocks() * 512;
            self.logs += 1;
            found.entry(family.into()).or_default().push((age, path));
        }
        self.denied.sort();
        let rank = |family: &Family| match service(&family.name) {
            KERNEL => 0,
            INIT => 1,
            _ => 2,
        };
        let families = found.into_iter().map(|(name, mut files)| {
            files.sort_by(|a, b| b.cmp(a));
            Family {
                name,
                live: files.last().is_some_and(|(age, _)| *age == 0),
                files: files.into_iter().map(|(_, path)| path).collect(),
            }
        });
        let mut families: Vec<_> = families.collect();
        families.sort_by_key(rank);
        Ok(families)
    }

    /// The starts of the system, in the order of the journal. One that only services' logs know goes before the next
    /// one in the same log that is known.
    fn find_boots(
        &mut self,
        files: &[(u64, PathBuf)],
        families: &[Family],
        own: bool,
    ) -> io::Result<()> {
        if let Some((_, newest)) = files.last() {
            let mut boots: Vec<Boot> = Vec::new();
            let mut host = None;
            let mut top = true;
            let read = each_line(newest, 0, &mut |line, _| {
                let starts = if std::mem::take(&mut top) {
                    record::starts(line)
                } else {
                    None
                };
                for (id, first) in starts.unwrap_or_default() {
                    boots.push(Boot {
                        id: id.into(),
                        first: Some(first),
                        start: None,
                    });
                }
                let Some(record) = Record::decode(line) else {
                    return true;
                };
                host = host.take().or_else(|| {
                    Some(record.host)
                        .filter(|host| !host.is_empty())
                        .map(Rc::from)
                });
                let start = record.at.zip(record.since).map(|(at, since)| at - since);
                match (record.boot, boots.last_mut()) {
                    (Some(id), Some(last)) if *last.id == *id => last.start = last.start.or(start),
                    (Some(id), _) => boots.push(Boot {
                        id: id.into(),
                        first: Some(record.number),
                        start,
                    }),
                    _ => {}
                }
                true
            });
            self.damage(newest, read)?;
            // The first entry that is still there.
            let oldest = files
                .iter()
                .map(|(first, _)| *first)
                .find(|&first| first > 0)
                .unwrap_or(0);
            let gone = boots
                .iter()
                .skip(1)
                .take_while(|next| next.first.is_some_and(|first| first <= oldest));
            self.boots = boots.split_off(gone.count());
            if self.host.is_empty() {
                self.host = host.unwrap_or_default();
            }
        }
        for (index, family) in families.iter().enumerate() {
            // The kernel's log is the first one, and has every start for as long as it reaches back. One that is
            // still unknown after that was before all of those.
            let mut at = if index == 0 { self.boots.len() } else { 0 };
            for path in family.files.iter().rev() {
                let head = head(path);
                let Some(id) = head.first().and_then(|line| line::boot(line)) else {
                    continue;
                };
                let (time, since) = head.get(1).and_then(|line| line::mark(line)).unzip();
                let start = time.map(|time| time - since.flatten().unwrap_or(0));
                match self.boots.iter().position(|boot| *boot.id == *id) {
                    Some(known) => {
                        at = known;
                        let boot = &mut self.boots[known];
                        boot.start = match boot.first {
                            Some(_) => boot.start.or(start),
                            None => boot.start.min(start).or(boot.start).or(start),
                        };
                    }
                    None => self.boots.insert(
                        at,
                        Boot {
                            id: id.into(),
                            first: None,
                            start,
                        },
                    ),
                }
            }
        }
        // This start is the last one, also before its first message.
        let now = own.then(|| record::boot(Path::new("/"))).flatten();
        if let Some(id) = now.filter(|id| self.boots.iter().all(|boot| *boot.id != **id)) {
            self.boots.push(Boot {
                id: id.into(),
                first: None,
                start: None,
            });
        }
        Ok(())
    }

    /// Read all that is asked for, a file of each log at a time.
    pub fn read<'a>(&'a mut self, ask: Ask<'a>) -> io::Result<Walk<'a>> {
        let mut families = self.families()?;
        families.retain(|family| (ask.logs)(service(&family.name)));
        let files = self.stored()?;
        // The numbers of the entries that one start has.
        let boot = ask
            .boot
            .as_ref()
            .and_then(|id| self.boots.iter().position(|boot| boot.id == *id));
        let first = |boot: usize| self.boots.get(boot).and_then(|boot| boot.first);
        let from = boot.and_then(first).unwrap_or(0);
        let to = boot
            .and_then(|boot| (boot + 1..self.boots.len()).find_map(first))
            .unwrap_or(u64::MAX);
        let next = |index: usize| files.get(index + 1).map_or(u64::MAX, |(first, _)| *first);
        let paths = files.iter().enumerate();
        let wanted = (ask.logs)(STORE);
        let paths =
            paths.filter(|(index, (first, _))| wanted && next(*index) > from && *first < to);
        let store = Family {
            name: STORE.into(),
            files: paths.map(|(_, (_, path))| path.clone()).collect(),
            live: true,
        };
        self.ends.clear();
        // Where to go on for what comes later, if the newest entries are not among those that are read.
        if let Some((_, path)) = files
            .last()
            .filter(|(_, path)| wanted && !store.files.contains(path))
        {
            let end = self.file(STORE, path, End::default(), &mut |_, _| true)?;
            self.ends.insert(STORE.into(), end);
        }
        let first = families
            .iter()
            .take_while(|family| [KERNEL, INIT].contains(&service(&family.name)));
        families.insert(first.count(), store);
        let logs = families.into_iter().map(|family| {
            let newest = if family.name == STORE {
                files.last().map(|(_, path)| path)
            } else {
                family.files.last()
            };
            Log {
                newest: newest.filter(|_| family.live).cloned(),
                left: family.files.into(),
                name: family.name,
                held: VecDeque::new(),
            }
        });
        Ok(Walk {
            left: ask.most,
            logs: logs.collect(),
            ask,
            journal: self,
        })
    }

    /// Whether the system still writes to these logs.
    fn is_live(&self) -> bool {
        self.folder == Path::new(LOGS)
    }

    /// The rest of a file from where it was read to.
    fn file(
        &mut self,
        name: &str,
        path: &Path,
        from: End,
        take: &mut dyn FnMut(Key, Entry) -> bool,
    ) -> io::Result<End> {
        let mut end = from;
        let store = name == STORE;
        let live = self.is_live();
        let mut state = std::mem::take(&mut end.state);
        let mut last = end.last;
        let mut line = |line: &[u8], whole: bool| {
            // Its writer is not done with it, unless nobody writes here anymore.
            if !whole && live {
                return false;
            }
            let entry = if store {
                self.stored_entry(line, &mut state)
            } else {
                self.output(name, line, &mut state)
            };
            let Some(entry) = entry else { return true };
            last = last.max(entry.number.unwrap_or(0));
            take(state.key, entry)
        };
        let read = match each_line(path, end.offset, &mut line) {
            // It was packed in between, which is another name for the same entries.
            Err(e) if store && e.kind() == io::ErrorKind::NotFound => {
                let mut packed = path.as_os_str().to_owned();
                packed.push(".gz");
                each_line(Path::new(&packed), 0, &mut line)
            }
            read => read,
        };
        if let Some(offset) = self.damage(path, read)? {
            end.offset = offset;
        }
        if let Ok(meta) = fs::metadata(path) {
            end.inode = meta.ino();
            if is_packed(path) {
                end.offset = meta.len();
            }
        }
        end.first = path
            .file_name()
            .and_then(|name| record::first(name.to_str()?))
            .unwrap_or(0);
        (end.last, end.state) = (last, state);
        Ok(end)
    }

    /// Note what is wrong with a file. One that is gone has nothing.
    fn damage<T>(&mut self, path: &Path, read: io::Result<T>) -> io::Result<Option<T>> {
        let says = |e: &io::Error| format!("{}: {}", path.display(), bu_sys::errno::reason(e));
        match read {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) if damaged(&e) => {
                let text = says(&e);
                if !self.wrong.contains(&text) {
                    self.wrong.push(text);
                }
                Ok(None)
            }
            Err(e) => Err(io::Error::new(e.kind(), says(&e))),
            Ok(value) => Ok(Some(value)),
        }
    }

    /// Where a message goes. The order within a log stays, whatever its times say.
    fn place(&self, state: &mut State, since: Option<i64>, at: Option<i64>) {
        let boot = state
            .boot
            .as_ref()
            .map(|id| self.boots.iter().position(|boot| boot.id == *id));
        // Those of no start came before the journal, and an unknown start is a later one.
        let rank = boot.map_or(0, |boot| boot.unwrap_or(self.boots.len()) + 1);
        let start = boot.flatten().and_then(|index| self.boots[index].start);
        let since = since.or(at.zip(start).map(|(at, start)| at - start));
        state.key = state.key.max((rank, since.unwrap_or(0)));
    }

    /// A line of the journal.
    fn stored_entry(&self, line: &[u8], state: &mut State) -> Option<Entry> {
        let record = Record::decode(line)?;
        if record.boot != state.boot.as_deref() {
            state.boot = record.boot.map(Into::into);
        }
        self.place(state, record.since, None);
        Some(Entry {
            number: Some(record.number).filter(|&number| number > 0),
            at: record.at,
            since: record.since,
            boot: state.boot.clone(),
            host: if *record.host == *self.host {
                self.host.clone()
            } else {
                record.host.into()
            },
            tag: record.tag.into(),
            tag_pid: record.tag_pid,
            pid: record.pid,
            uid: record.uid,
            level: record.priority.map(|p| p & 7),
            facility: record.priority.map(|p| p >> 3),
            transport: "syslog",
            service: record.service.map(Into::into),
            text: record.text.into(),
        })
    }

    /// A line of a log that blogd keeps, if it is a message.
    fn output(&self, name: &str, line: &[u8], state: &mut State) -> Option<Entry> {
        if line.starts_with(HEADER) {
            state.boot = Some(line::boot(line)?.into());
            (state.at, state.since) = (None, None);
            return None;
        }
        if let Some((at, since)) = line::mark(line) {
            (state.at, state.since) = (Some(at), since);
            return None;
        }
        let name = service(name);
        let mut since = state.since;
        let (level, facility, transport, text) = match name {
            KERNEL => {
                let (level, text) = line::kernel(line);
                (level, 0, "kernel", text)
            }
            INIT => {
                let (own, text) = line::init(line);
                since = own.or(since);
                (6, 3, OUTPUT, text)
            }
            _ => (6, 3, OUTPUT, line::service(line)),
        };
        self.place(state, since, state.at);
        let own = name != KERNEL && name != INIT;
        Some(Entry {
            at: state.at,
            since,
            boot: state.boot.clone(),
            host: self.host.clone(),
            tag: name.as_bytes().into(),
            level: Some(level),
            facility: Some(facility),
            transport,
            service: own.then(|| name.into()),
            text: text.to_vec(),
            ..Entry::default()
        })
    }

    /// What came to the logs since they were read, also in those that were rotated or packed in between.
    pub fn more(&mut self, logs: &dyn Fn(&str) -> bool) -> io::Result<Vec<Entry>> {
        let mut found = Vec::new();
        for entry in fs::read_dir(&self.folder)? {
            let name = entry?.file_name();
            let Some((name, 0)) = name.to_str().and_then(place) else {
                continue;
            };
            if logs(service(name)) {
                self.more_output(name, &mut found)?;
            }
        }
        if logs(STORE) {
            self.more_stored(&mut found)?;
        }
        // The keys of each log only go up, so its order stays.
        found.sort_by_key(|(key, _)| *key);
        Ok(found.into_iter().map(|(_, entry)| entry).collect())
    }

    fn more_output(&mut self, name: &str, found: &mut Vec<(Key, Entry)>) -> io::Result<()> {
        let mut take = |key, entry| {
            found.push((key, entry));
            true
        };
        let path = self.folder.join(name);
        let Ok(now) = fs::metadata(&path) else {
            return Ok(());
        };
        let mut from = self.ends.get(name).cloned().unwrap_or_default();
        if from.inode == now.ino() && from.offset == now.len() {
            return Ok(());
        }
        if from.inode != 0 && from.inode != now.ino() {
            // The rest of the old one, and those that came and went.
            let mut older = self.families()?;
            older.retain(|other| other.name == name);
            let files = older.pop().map_or(Vec::new(), |other| other.files);
            let inode = |path: &PathBuf| fs::metadata(path).map_or(0, |meta| meta.ino());
            let at = files.iter().position(|path| inode(path) == from.inode);
            for file in files.iter().skip(at.unwrap_or(files.len())) {
                if *file != path {
                    self.file(name, file, std::mem::take(&mut from), &mut take)?;
                }
            }
            from = End::default();
        } else if now.len() < from.offset {
            from = End::default();
        }
        if from.offset == 0
            && !head(&path)
                .first()
                .is_some_and(|line| line.starts_with(HEADER))
        {
            return Ok(());
        }
        let end = self.file(name, &path, from, &mut take)?;
        self.ends.insert(name.into(), end);
        Ok(())
    }

    /// The entries of the journal after the last number, wherever they are now.
    fn more_stored(&mut self, found: &mut Vec<(Key, Entry)>) -> io::Result<()> {
        let store = self
            .store
            .clone()
            .unwrap_or_else(|| self.folder.join("journal"));
        let files = match record::files(&store) {
            Err(e)
                if [io::ErrorKind::NotFound, io::ErrorKind::PermissionDenied]
                    .contains(&e.kind()) =>
            {
                return Ok(())
            }
            files => files?,
        };
        let mut end = self.ends.get(STORE).cloned().unwrap_or_default();
        let begin = files
            .iter()
            .rposition(|(first, _)| *first <= end.last + 1)
            .unwrap_or(0);
        for (index, (first, path)) in files.iter().enumerate().skip(begin) {
            let Ok(now) = fs::metadata(path) else {
                continue;
            };
            let known = end.first == *first && end.inode == now.ino();
            if known && now.len() == end.offset {
                continue;
            }
            let same = known && now.len() > end.offset && !is_packed(path);
            let last = end.last;
            let from = if same {
                end.clone()
            } else {
                End {
                    state: end.state.clone(),
                    ..End::default()
                }
            };
            let seen = self.file(STORE, path, from, &mut |key, entry| {
                if entry.number > Some(last) {
                    found.push((key, entry));
                }
                true
            })?;
            if !same && index + 1 == files.len() && (1..last).contains(&seen.last) {
                // Somebody removed the journal, and its numbers begin anew.
                self.ends.insert(
                    STORE.into(),
                    End {
                        state: end.state,
                        ..End::default()
                    },
                );
                return self.more_stored(found);
            }
            end = End {
                last: seen.last.max(last),
                ..seen
            };
        }
        self.ends.insert(STORE.into(), end);
        Ok(())
    }
}

/// A log while it is read, and what is left of it.
struct Log {
    name: String,
    left: VecDeque<PathBuf>,
    /// The file that more will come to.
    newest: Option<PathBuf>,
    held: VecDeque<(Key, Entry)>,
}

/// The messages that were asked for, one after the other.
pub struct Walk<'a> {
    journal: &'a mut Journal,
    ask: Ask<'a>,
    logs: Vec<Log>,
    left: usize,
}

impl Walk<'_> {
    /// Read files until there is a message or no file.
    fn fill(&mut self, index: usize) -> io::Result<()> {
        let log = &mut self.logs[index];
        while log.held.is_empty() {
            let next = if self.ask.back {
                log.left.pop_back()
            } else {
                log.left.pop_front()
            };
            let Some(path) = next else { break };
            let newest = log.newest.as_ref() == Some(&path);
            let (ask, held) = (&self.ask, &mut log.held);
            let end = self
                .journal
                .file(&log.name, &path, End::default(), &mut |key, entry| {
                    let other = ask.boot.is_some() && entry.boot != ask.boot;
                    if other || !(ask.takes)(&entry) {
                        return true;
                    }
                    if ask.back {
                        held.push_back((key, entry));
                        if held.len() > ask.most {
                            held.pop_front();
                        }
                    } else if held.len() < ask.most {
                        held.push_back((key, entry));
                    } else {
                        // Its end is where more will come.
                        return newest;
                    }
                    true
                })?;
            if newest {
                self.journal.ends.insert(log.name.clone(), end);
            }
        }
        Ok(())
    }

    fn step(&mut self) -> io::Result<Option<Entry>> {
        for index in 0..self.logs.len() {
            self.fill(index)?;
        }
        if self.left == 0 {
            return Ok(None);
        }
        let mut best: Option<(Key, usize)> = None;
        for (index, log) in self.logs.iter().enumerate() {
            let head = if self.ask.back {
                log.held.back()
            } else {
                log.held.front()
            };
            let Some((key, _)) = head else { continue };
            // Of two with the same time, the one of the later log is the newer one.
            let better = |(other, _): (Key, usize)| {
                if self.ask.back {
                    *key >= other
                } else {
                    *key < other
                }
            };
            if best.is_none_or(better) {
                best = Some((*key, index));
            }
        }
        let Some((_, index)) = best else {
            return Ok(None);
        };
        self.left -= 1;
        let held = &mut self.logs[index].held;
        let next = if self.ask.back {
            held.pop_back()
        } else {
            held.pop_front()
        };
        Ok(next.map(|(_, entry)| entry))
    }
}

impl Iterator for Walk<'_> {
    type Item = io::Result<Entry>;
    fn next(&mut self) -> Option<Self::Item> {
        self.step().transpose()
    }
}

/// The first two lines of a log. What is wrong with it is told when it is read.
fn head(path: &Path) -> Vec<Vec<u8>> {
    let mut found = Vec::new();
    let _ = each_line(path, 0, &mut |line, whole| {
        if whole {
            found.push(line.to_vec());
        }
        whole && found.len() < 2
    });
    found
}

#[cfg(test)]
mod tests;
