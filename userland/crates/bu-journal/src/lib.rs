//! The logs of Breenix as one journal: the messages that syslogd numbers in /var/log/journal, and the output of each
//! service and the kernel's messages, which blogd keeps in NAME.log with the time and the boot. Each log has an order of
//! its own, which is never changed. Among the logs the time since the start of the system counts, which nobody can set.
#![forbid(unsafe_code)]
use bu_sys::below::Folder;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt::Display,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    rc::Rc,
};

mod cursor;
mod keep;
mod line;
pub mod record;
mod show;
mod write;
pub use cursor::Cursor;
pub use keep::Old;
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
    /// Which one it is of those of its log below the same mark of the time, and what that says of the time since the
    /// start. Each file of a log begins with a new mark.
    nth: u32,
    mark: Option<i64>,
}

/// A start of the system.
#[derive(Clone, Debug, PartialEq)]
pub struct Boot {
    pub id: Rc<str>,
    /// The journal has it.
    stored: bool,
    /// When it was by the clock, for logs that have no time since the start.
    start: Option<i64>,
}

/// Where a message goes among those of other logs: the start of the system, and the time since then.
type Key = (usize, i64);

/// What earlier lines of a log say about the next one.
#[derive(Clone, Default)]
struct State {
    boot: Option<Rc<str>>,
    at: Option<i64>,
    since: Option<i64>,
    /// How many messages came since that time.
    nth: u32,
    key: Key,
}

/// A file of a log, which stays open while it is read. The next look at it begins after the last whole line.
struct Source {
    file: File,
    unpacker: Option<bu_flate::GzipUnpacker>,
    state: State,
}

/// A place in the journal: in the file that begins with `first`, before the entry `next`.
struct Tail {
    first: u64,
    next: u64,
    source: Option<Source>,
    /// Why there is no source, until that is told.
    why: Option<io::Error>,
}

pub struct Journal {
    folder: Folder,
    /// The folder of the journal, if there is one.
    store: Option<PathBuf>,
    host: Rc<[u8]>,
    /// The oldest one first.
    pub boots: Vec<Boot>,
    /// The start that each file of the journal is of.
    starts: BTreeMap<u64, Rc<str>>,
    /// Logs that this user may not read.
    pub denied: Vec<PathBuf>,
    /// Rotated logs that are packed in another way.
    pub packed: Vec<PathBuf>,
    /// What is wrong with logs that were read.
    pub wrong: Vec<String>,
    /// Where more will come: in the journal, and in each other log.
    tail: Option<Tail>,
    places: BTreeMap<String, Source>,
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
    /// Only what comes after this place, and with `true` the message there too. Where it is gone, what is as late.
    pub from: Option<(&'a Cursor, bool)>,
}

impl Ask<'_> {
    fn wants(&self, entry: &Entry) -> bool {
        (self.boot.is_none() || entry.boot == self.boot) && (self.takes)(entry)
    }
}

/// Gets messages, and says whether there is to be another one.
type Take<'a> = &'a mut dyn FnMut(Key, Entry) -> bool;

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

impl Source {
    fn new(file: File, path: &Path) -> Self {
        let packed = path.extension().is_some_and(|end| end == "gz");
        Self {
            file,
            unpacker: packed.then(bu_flate::GzipUnpacker::new),
            state: State::default(),
        }
    }

    /// The first two lines. What is wrong with the file is told when it is read.
    fn head(mut self) -> Vec<Vec<u8>> {
        let mut found = Vec::new();
        let _ = self.lines(&mut |line, _| {
            found.push(line.to_vec());
            found.len() < 2
        });
        found
    }

    fn inode(&self) -> u64 {
        self.file.metadata().map_or(0, |meta| meta.ino())
    }

    /// Give each whole line to `take` until that says no. The result says whether a line without its end is left. No
    /// more than a part of the file is in memory, whether it is packed or not.
    fn lines(&mut self, take: &mut dyn FnMut(&[u8], &mut State) -> bool) -> io::Result<bool> {
        const PART: usize = 1 << 16;
        /// No log has a line like that.
        const LONGEST: usize = 1 << 20;
        let (mut part, mut held, mut on) = (vec![0; PART], Vec::new(), true);
        while on {
            let count = match self.file.read(&mut part) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                count => count?,
            };
            if count == 0 {
                break;
            }
            let (mut input, mut more) = (&part[..count], true);
            while on && more {
                more = match &mut self.unpacker {
                    Some(unpacker) => unpacker.unpack(input, &mut held, PART)?,
                    None => {
                        held.extend_from_slice(input);
                        false
                    }
                };
                input = &[];
                let mut used = 0;
                for line in held.split_inclusive(|&b| b == b'\n') {
                    let Some(line) = line.strip_suffix(b"\n").filter(|_| on) else {
                        break;
                    };
                    used += line.len() + 1;
                    on = take(line, &mut self.state);
                }
                held.drain(..used);
                if held.len() > LONGEST {
                    return Err(io::ErrorKind::InvalidData.into());
                }
            }
        }
        match &self.unpacker {
            Some(unpacker) if on && !unpacker.is_whole() => {
                return Err(io::ErrorKind::UnexpectedEof.into())
            }
            None if !held.is_empty() => {
                self.file.seek(SeekFrom::Current(-(held.len() as i64)))?;
            }
            _ => {}
        }
        Ok(!held.is_empty())
    }
}

impl Journal {
    /// The logs of a folder, and the journal in it or in its folder `journal`.
    pub fn open(folder: &Path) -> io::Result<Self> {
        match folder == Path::new(LOGS) {
            true => Self::of(Path::new("/")),
            false => Self::start(Folder::new(folder, Path::new(""))?),
        }
    }

    /// The logs of the system below a root.
    pub fn of(root: &Path) -> io::Result<Self> {
        Self::start(Folder::new(root, Path::new(LOGS))?)
    }

    /// Where the logs are.
    pub fn folder(&self) -> &Folder {
        &self.folder
    }

    fn source(&self, path: &Path) -> io::Result<Source> {
        Ok(Source::new(self.folder.file(path)?, path))
    }
    fn head(&self, path: &Path) -> Vec<Vec<u8>> {
        self.source(path).map_or(Vec::new(), Source::head)
    }
    fn inode(&self, path: &Path) -> Option<u64> {
        let data = self.folder.file(path).and_then(|file| file.metadata());
        data.ok().map(|data| data.ino())
    }
    fn numbers(&self, store: &Path) -> io::Result<Vec<u64>> {
        self.folder
            .names(store)
            .map(|names| record::numbers(&names))
    }

    fn start(folder: Folder) -> io::Result<Self> {
        // Only here do the logs belong to this system.
        let own = folder.path == Path::new(LOGS);
        let name = own.then(bu_sys::system_fields).and_then(Result::ok);
        let mut journal = Self {
            folder,
            store: None,
            host: name.map_or(Rc::from(&b""[..]), |name| name[1].as_bytes().into()),
            boots: Vec::new(),
            starts: BTreeMap::new(),
            denied: Vec::new(),
            packed: Vec::new(),
            wrong: Vec::new(),
            tail: None,
            places: BTreeMap::new(),
            size: 0,
            logs: 0,
        };
        let families = journal.families()?;
        let files = journal.stored()?;
        journal.find_boots(&files, &families, own);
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

    /// The files of the journal, by their first numbers.
    fn stored(&mut self) -> io::Result<Vec<u64>> {
        let mut store = self.folder.path.clone();
        let mut files = self.numbers(&store)?;
        if files.is_empty() {
            store.push("journal");
            files = match self.numbers(&store) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(files),
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    self.denied.push(store.clone());
                    Vec::new()
                }
                files => files?,
            };
        }
        for &first in &files {
            let data = self.folder.status(&record::path(&store, first));
            self.size += data.map_or(0, |data| u64::try_from(data.st_blocks).unwrap_or(0) * 512);
            self.logs += 1;
        }
        self.store = Some(store);
        Ok(files)
    }

    /// The path of a file of the journal.
    fn path(&self, first: u64) -> PathBuf {
        record::path(self.store.as_deref().unwrap_or(&self.folder.path), first)
    }

    fn families(&mut self) -> io::Result<Vec<Family>> {
        let mut found: BTreeMap<String, Vec<(u64, PathBuf)>> = BTreeMap::new();
        self.denied.clear();
        self.packed.clear();
        (self.size, self.logs) = (0, 0);
        for name in self.folder.names(&self.folder.path)? {
            let path = self.folder.path.join(&name);
            let name = name.to_string_lossy();
            let Some((family, age)) = place(&name) else {
                let end = path.extension().and_then(|end| end.to_str()).unwrap_or("");
                let stem = path.file_stem().and_then(|stem| stem.to_str());
                if ["xz", "bz2", "zst"].contains(&end) && stem.and_then(place).is_some() {
                    self.packed.push(path);
                }
                continue;
            };
            let file = match self.folder.file(&path) {
                Ok(file) => file,
                Err(e) => {
                    if e.kind() == io::ErrorKind::PermissionDenied {
                        self.denied.push(path);
                    }
                    continue;
                }
            };
            let size = file.metadata().map_or(0, |meta| meta.blocks() * 512);
            // Another program's NAME.log is not one of these.
            if !is_log(&Source::new(file, &path).head()) {
                continue;
            }
            self.size += size;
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
    fn find_boots(&mut self, files: &[u64], families: &[Family], own: bool) {
        for &first in files {
            let mut found = None;
            // What is wrong with the file is told when it is read.
            if let Ok(mut source) = self.source(&self.path(first)) {
                let _ = source.lines(&mut |line, _| {
                    found = Record::decode(line).map(|record| {
                        let start = record.at.zip(record.since).map(|(at, since)| at - since);
                        (record.boot.map(Rc::from), start, record.host.to_vec())
                    });
                    found.is_none()
                });
            }
            let Some((Some(id), start, host)) = found else {
                continue;
            };
            if !own && !host.is_empty() {
                self.host = host.into();
            }
            if self.boots.last().is_none_or(|boot| boot.id != id) {
                self.boots.push(Boot {
                    id: Rc::clone(&id),
                    stored: true,
                    start,
                });
            }
            self.starts.insert(first, id);
        }
        for (index, family) in families.iter().enumerate() {
            // The kernel's log is the first one, and has every start for as long as it reaches back. One that is
            // still unknown after that was before all of those.
            let mut at = if index == 0 { self.boots.len() } else { 0 };
            for path in family.files.iter().rev() {
                let head = self.head(path);
                let Some(id) = head.first().and_then(|line| line::boot(line)) else {
                    continue;
                };
                let (time, since) = head.get(1).and_then(|line| line::mark(line)).unzip();
                let start = time.map(|time| time - since.flatten().unwrap_or(0));
                match self.boots.iter().position(|boot| *boot.id == *id) {
                    Some(known) => {
                        at = known;
                        let boot = &mut self.boots[known];
                        boot.start = if boot.stored {
                            boot.start.or(start)
                        } else {
                            boot.start.min(start).or(boot.start).or(start)
                        };
                    }
                    None => self.boots.insert(
                        at,
                        Boot {
                            id: id.into(),
                            stored: false,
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
                stored: false,
                start: None,
            });
        }
    }

    /// Read all that is asked for, a file of each log at a time.
    pub fn read<'a>(&'a mut self, ask: Ask<'a>) -> io::Result<Walk<'a>> {
        let mut families = self.families()?;
        families.retain(|family| (ask.logs)(service(&family.name)));
        let mut files = self.stored()?;
        if !(ask.logs)(STORE) {
            files.clear();
        }
        // A file of another start has nothing, but what comes later is after the newest one.
        let other = |first| {
            let start = self.starts.get(first);
            ask.boot.is_some() && start.is_some() && start != ask.boot.as_ref()
        };
        let parts = files.iter().enumerate().map(|(index, first)| {
            let after = files.get(index + 1).copied();
            (after.is_none() || !other(first)).then_some(Part::Stored(*first, after))
        });
        let store = Log {
            name: STORE.into(),
            left: parts.flatten().enumerate().collect(),
            held: VecDeque::new(),
        };
        let first = families
            .iter()
            .take_while(|family| [KERNEL, INIT].contains(&service(&family.name)));
        let first = first.count();
        let logs = families.into_iter().map(|family| {
            let count = family.files.len();
            let parts = family.files.into_iter().enumerate();
            Log {
                left: parts
                    .map(|(index, path)| {
                        (index, Part::Output(path, family.live && index + 1 == count))
                    })
                    .collect(),
                name: family.name,
                held: VecDeque::new(),
            }
        });
        let mut logs: Vec<_> = logs.collect();
        logs.insert(first, store);
        self.tail = None;
        let from = ask
            .from
            .map(|(cursor, inclusive)| (self.find(cursor, &logs), inclusive));
        self.places.clear();
        let mut walk = Walk {
            left: ask.most,
            from,
            logs,
            ask,
            journal: self,
        };
        // The end of the newest files is where more will come, also if nothing of them is asked for.
        if walk.ask.back {
            (0..walk.logs.len()).for_each(|index| walk.fill(index));
        }
        Ok(walk)
    }

    /// Where the message of a cursor is among those of the logs.
    fn find(&mut self, cursor: &Cursor, logs: &[Log]) -> Spot {
        let name = |log: &Log| match cursor.number() {
            Some(_) => log.name == STORE,
            None => {
                cursor.log.as_deref() == Some(service(&log.name).as_bytes()) && log.name != STORE
            }
        };
        let mut found = None;
        for (index, log) in logs.iter().enumerate().filter(|(_, log)| name(log)) {
            for (file, part) in &log.left {
                let mut count = 0;
                let mut take = |key, entry: Entry| {
                    if cursor.is(&entry) {
                        found = Some((key, index, *file, count));
                    }
                    count += 1;
                    found.is_none()
                };
                match part {
                    // The file that begins with a later number does not have it.
                    Part::Stored(_, Some(after)) if cursor.number() >= Some(*after) => {}
                    Part::Stored(first, after) => {
                        let mut at = self.begin(*first);
                        self.read_stored(&mut at, *after, &mut take);
                    }
                    Part::Output(path, _) => {
                        if let Ok(mut source) = self.source(path) {
                            self.read_output(&log.name, path, &mut source, &mut take);
                        }
                    }
                }
                if let Some(found) = found {
                    return found;
                }
            }
        }
        // A start that the logs do not know any more was before all others, unless the clock says something else.
        let start = |boot: &Boot| Some(cursor.at? - boot.start?);
        let id = cursor.boot.as_deref();
        let known = self.boots.iter().position(|boot| Some(&*boot.id) == id);
        let key = match known {
            Some(boot) => {
                let since = cursor.since.or_else(|| start(&self.boots[boot]));
                (boot + 1, since.unwrap_or(0))
            }
            None => {
                let late = |boot: &Boot| start(boot).is_some_and(|since| since >= 0);
                let boot = self.boots.iter().rposition(late);
                boot.map_or((0, 0), |boot| {
                    (boot + 1, start(&self.boots[boot]).unwrap_or(0))
                })
            }
        };
        (key, 0, 0, 0)
    }

    /// Say what is wrong with a file, once.
    fn note(&mut self, path: &Path, what: impl Display) {
        let text = format!("{}: {what}", path.display());
        if !self.wrong.contains(&text) {
            self.wrong.push(text);
        }
    }

    /// The beginning of a file of the journal.
    fn begin(&self, first: u64) -> Tail {
        let (source, why) = match self.source(&self.path(first)) {
            Ok(source) => (Some(source), None),
            // It was one of the oldest, and went away. The numbers tell what is missing.
            Err(e) if e.kind() == io::ErrorKind::NotFound => (None, None),
            Err(e) => (None, Some(e)),
        };
        Tail {
            first,
            next: first,
            source,
            why,
        }
    }

    /// Read what a file of the journal has from here on. `after` is the first number of the next file, and with one
    /// there, nothing comes to this file anymore.
    fn read_stored(&mut self, at: &mut Tail, after: Option<u64>, take: Take<'_>) {
        // Entries that are not there, and lines that are none.
        let (mut lost, mut bad, mut on) = (0, 0, true);
        if let Some(source) = &mut at.source {
            let next = &mut at.next;
            let read = source.lines(&mut |line, state| {
                let Some(entry) = self.entry(line, state) else {
                    bad += 1;
                    return true;
                };
                let number = entry.number.unwrap_or(0);
                lost += number.saturating_sub(*next).max(bad);
                (*next, bad) = (number.saturating_add(1), 0);
                on = take(state.key, entry);
                on
            });
            if !on {
                return;
            }
            match read {
                Ok(cut) => bad += u64::from(cut && after.is_some()),
                Err(e) => (at.source, at.why) = (None, Some(e)),
            }
            lost += bad;
            at.next = at.next.saturating_add(bad);
        }
        if let Some(after) = after {
            // A file without an entry has the number of its name for itself.
            lost += after.saturating_sub(at.next.max(at.first.saturating_add(1)));
        }
        let why = at.why.take().map(|e| bu_sys::errno::reason(&e).to_string());
        let lost = (lost > 0).then(|| {
            let words = if lost == 1 { "y is" } else { "ies are" };
            format!("{lost} entr{words} missing or damaged")
        });
        let what: Vec<_> = why.into_iter().chain(lost).collect();
        if !what.is_empty() {
            self.note(&self.path(at.first), what.join("; "));
        }
    }

    /// Read what a file that blogd keeps has from here on.
    fn read_output(&mut self, name: &str, path: &Path, source: &mut Source, take: Take<'_>) {
        let read = source.lines(&mut |line, state| {
            let entry = self.output(name, line, state);
            entry.is_none_or(|entry| take(state.key, entry))
        });
        if let Err(e) = read {
            self.note(path, bu_sys::errno::reason(&e));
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
    fn entry(&self, line: &[u8], state: &mut State) -> Option<Entry> {
        let record = Record::decode(line)?;
        if record.boot != state.boot.as_deref() {
            state.boot = record.boot.map(Into::into);
        }
        self.place(state, record.since, None);
        Some(Entry {
            number: Some(record.number),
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
            nth: 0,
            mark: None,
        })
    }

    /// A line of a log that blogd keeps, if it is a message.
    fn output(&self, name: &str, line: &[u8], state: &mut State) -> Option<Entry> {
        if line.starts_with(HEADER) {
            state.boot = Some(line::boot(line)?.into());
            (state.at, state.since, state.nth) = (None, None, 0);
            return None;
        }
        if let Some((at, since)) = line::mark(line) {
            (state.at, state.since, state.nth) = (Some(at), since, 0);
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
        state.nth = state.nth.wrapping_add(1);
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
            nth: state.nth,
            mark: state.since,
            ..Entry::default()
        })
    }

    /// What came to the logs since they were read, also to those that were rotated in between.
    pub fn more(&mut self, ask: &Ask<'_>) -> io::Result<Vec<Entry>> {
        let mut found = Vec::new();
        let mut take = |key, entry| {
            if ask.wants(&entry) {
                found.push((key, entry));
            }
            true
        };
        // One that was rotated can have no new file yet.
        let mut names: BTreeSet<String> = self.places.keys().cloned().collect();
        for name in self.folder.names(&self.folder.path)? {
            if let Some((name, 0)) = name.to_str().and_then(place) {
                names.insert(name.into());
            }
        }
        for name in names.iter().filter(|name| (ask.logs)(service(name))) {
            self.more_output(name, &mut take);
        }
        if (ask.logs)(STORE) {
            self.more_stored(&mut take);
        }
        // The keys of each log only go up, so its order stays.
        found.sort_by_key(|(key, _)| *key);
        Ok(found.into_iter().map(|(_, entry)| entry).collect())
    }

    fn more_output(&mut self, name: &str, take: Take<'_>) {
        let path = self.folder.path.join(name);
        let now = self.inode(&path);
        let old = self.places.remove(name).map(|mut old| {
            // Somebody emptied it.
            let size = old.file.metadata().map_or(0, |meta| meta.len());
            if old.file.stream_position().is_ok_and(|at| at > size) {
                let _ = old.file.rewind();
            }
            // With a new file there, this is all that the old one will ever have, whatever its name is by now.
            self.read_output(name, &path, &mut old, take);
            old
        });
        let new = now.filter(|now| old.as_ref().is_none_or(|old| old.inode() != *now));
        let new = new.filter(|_| is_log(&self.head(&path)));
        let Some(mut new) = new.and_then(|_| self.source(&path).ok()) else {
            self.places
                .extend(old.map(|source| (name.to_owned(), source)));
            return;
        };
        if let Some(old) = old {
            // Those that came and went.
            let mut all = self.families().unwrap_or_default();
            all.retain(|family| family.name == name);
            let files = all.pop().map_or(Vec::new(), |family| family.files);
            let at = |source: &Source| {
                let is = |path: &PathBuf| self.inode(path) == Some(source.inode());
                files.iter().position(is)
            };
            let from = at(&old).map_or(files.len(), |index| index + 1);
            let to = at(&new).unwrap_or(files.len());
            for path in files.get(from..to).unwrap_or_default() {
                match self.source(path) {
                    Ok(mut source) => self.read_output(name, path, &mut source, take),
                    Err(e) => self.note(path, bu_sys::errno::reason(&e)),
                }
            }
        }
        self.read_output(name, &path, &mut new, take);
        self.places.insert(name.into(), new);
    }

    fn more_stored(&mut self, take: Take<'_>) {
        let store = self.folder.path.join("journal");
        let store = self.store.get_or_insert(store).clone();
        // Without the folder there is the rest of the file that is open.
        let files = self.numbers(&store).unwrap_or_default();
        let mut at = self.tail.take();
        loop {
            let after = at.as_ref().map_or(0, |at| at.first + 1);
            let mut after = files.iter().copied().find(|&first| first >= after);
            if let Some(at) = &mut at {
                self.read_stored(at, after, take);
                // Somebody removed the journal, and its numbers begin anew.
                if files.last().is_some_and(|&last| last < at.first) {
                    after = files.first().copied();
                }
            }
            let Some(after) = after else { break };
            at = Some(self.begin(after));
        }
        self.tail = at;
    }
}

/// A file of a log that is still to be read.
enum Part {
    /// Of the journal, by its first number, with that of the next one.
    Stored(u64, Option<u64>),
    /// Of another log, and whether more will come to it.
    Output(PathBuf, bool),
}

/// A log while it is read, and what is left of it.
struct Log {
    name: String,
    left: VecDeque<(usize, Part)>,
    held: VecDeque<(Key, Entry)>,
}

/// Where a message is among all: its key, the log, the file of that, and the place in the file.
type Spot = (Key, usize, usize, usize);

/// The messages that were asked for, one after the other.
pub struct Walk<'a> {
    journal: &'a mut Journal,
    ask: Ask<'a>,
    logs: Vec<Log>,
    left: usize,
    from: Option<(Spot, bool)>,
}

impl Walk<'_> {
    /// Read files of a log until there is a message or no file, and only one if no message is wanted.
    fn fill(&mut self, index: usize) {
        let log = &mut self.logs[index];
        while log.held.is_empty() {
            let part = if self.ask.back {
                log.left.pop_back()
            } else {
                log.left.pop_front()
            };
            let Some((file, part)) = part else { return };
            let (ask, held, most) = (&self.ask, &mut log.held, self.left);
            let from = &self.from;
            let mut count = 0;
            let mut take = |key, entry| {
                let spot = (key, index, file, count);
                count += 1;
                let late = |(from, inclusive): &(Spot, bool)| {
                    spot > *from || (*inclusive && spot == *from)
                };
                if from.as_ref().is_none_or(late) && ask.wants(&entry) {
                    held.push_back((key, entry));
                }
                if ask.back && held.len() > most {
                    held.pop_front();
                }
                ask.back || held.len() < most
            };
            match part {
                Part::Stored(first, after) => {
                    let mut at = self.journal.begin(first);
                    self.journal.read_stored(&mut at, after, &mut take);
                    if after.is_none() {
                        self.journal.tail = Some(at);
                    }
                }
                Part::Output(path, live) => match self.journal.source(&path) {
                    Ok(mut source) => {
                        let journal = &mut self.journal;
                        journal.read_output(&log.name, &path, &mut source, &mut take);
                        if live {
                            journal.places.insert(log.name.clone(), source);
                        }
                    }
                    Err(e) => self.journal.note(&path, bu_sys::errno::reason(&e)),
                },
            }
            if most == 0 {
                return;
            }
        }
    }
}

impl Iterator for Walk<'_> {
    type Item = Entry;
    fn next(&mut self) -> Option<Entry> {
        if self.left == 0 {
            return None;
        }
        (0..self.logs.len()).for_each(|index| self.fill(index));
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
        let held = &mut self.logs[best?.1].held;
        self.left -= 1;
        let next = if self.ask.back {
            held.pop_back()
        } else {
            held.pop_front()
        };
        next.map(|(_, entry)| entry)
    }
}

/// Whether the first lines are those of a log that blogd or init keeps.
fn is_log(head: &[Vec<u8>]) -> bool {
    head.first().is_some_and(|line| line.starts_with(HEADER))
}

#[cfg(test)]
mod tests;
