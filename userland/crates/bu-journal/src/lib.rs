//! The logs of Breenix as one journal: the output of each service and the kernel's messages, which
//! blogd keeps in NAME.log with the time and the boot, and what syslogd wrote. Rotated logs belong
//! to the log that they come from, and those that gzip packed are read as well.
#![forbid(unsafe_code)]
use bu_time::Zone;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, BufReader, Read, Seek, SeekFrom},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    rc::Rc,
};

mod line;
mod show;
pub use show::{plain, visible, Format, Look, FORMATS, REFUSED};

pub const LOGS: &str = "/var/log";
/// The families of the system log. The first has the whole time and the level of each message.
const SYSTEM: [&str; 3] = ["messages", "syslog", "auth.log"];
pub const KERNEL: &str = "kernel";
pub const INIT: &str = "init";
/// A service's log that blogd keeps begins with this.
const HEADER: &[u8] = b"BREENIX-LOG 1 ";
/// What a packed log may take in memory.
const LARGEST: u64 = 256 << 20;

/// One message. What a log does not say is None.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Microseconds from 1970.
    pub at: Option<i64>,
    /// Which of the boots.
    pub boot: Option<usize>,
    pub host: Rc<[u8]>,
    pub tag: Rc<[u8]>,
    pub pid: Option<u32>,
    pub level: Option<u8>,
    pub facility: Option<u8>,
    pub transport: &'static str,
    /// The service whose output it is, or whose program or name it carries.
    pub service: Option<Rc<str>>,
    pub text: Vec<u8>,
    /// Where it goes among the others: its time, or that of the one before it.
    order: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Boot {
    /// The kernel's identifier, which the headers of its logs have.
    pub id: Option<Rc<str>>,
    pub start: i64,
}

/// How far a log has been read.
#[derive(Clone, Default)]
struct End {
    inode: u64,
    offset: u64,
    state: State,
}

/// What earlier lines of a log say about the next one.
#[derive(Clone, Default)]
struct State {
    boot: Option<usize>,
    at: Option<i64>,
    order: i64,
}

pub struct Journal {
    folder: PathBuf,
    zone: Zone,
    host: Rc<[u8]>,
    /// Programs that go by another name than their service: the program, and the service.
    programs: Vec<(String, Rc<str>)>,
    pub boots: Vec<Boot>,
    /// Logs that this user may not read.
    pub denied: Vec<PathBuf>,
    /// Rotated logs that are packed in another way.
    pub packed: Vec<PathBuf>,
    ends: BTreeMap<String, End>,
    /// The size of all of the logs, with what a disk has for them.
    pub size: u64,
    logs: usize,
}

/// A log, and those that were rotated from it: the oldest first, and the current one last if there
/// is one.
struct Family {
    name: String,
    files: Vec<PathBuf>,
    live: bool,
}

/// The log that a file belongs to, and its age: 0 for the current one, and more for older ones.
fn place(name: &str) -> Option<(&str, u64)> {
    let base = name.strip_suffix(".gz").unwrap_or(name);
    let known = |name: &str| SYSTEM.contains(&name) || name.ends_with(".log");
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

impl Family {
    /// The name of the service, if the file has a service's name.
    fn service(&self) -> &str {
        self.name.strip_suffix(".log").unwrap_or(&self.name)
    }
    fn system(&self) -> bool {
        SYSTEM.contains(&&*self.name)
    }
}

fn bytes(path: &Path) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    let mut file = File::open(path)?;
    if path.extension().is_some_and(|end| end == "gz") {
        let mut work = bu_flate::Work::limited(LARGEST);
        bu_flate::decode(
            &mut BufReader::new(file),
            &mut data,
            bu_flate::Format::Gzip,
            &mut work,
        )?;
    } else {
        file.read_to_end(&mut data)?;
    }
    Ok(data)
}

/// The lines, each with whether its end is there.
fn lines(data: &[u8]) -> impl Iterator<Item = (&[u8], bool)> {
    data.split_inclusive(|&b| b == b'\n')
        .map(|line| match line.strip_suffix(b"\n") {
            Some(line) => (line, true),
            None => (line, false),
        })
}

impl Journal {
    /// The logs of a folder. `programs` are the names that messages of services carry.
    pub fn open(folder: &Path, zone: Zone, programs: &[(String, String)]) -> io::Result<Self> {
        // Only here do the logs belong to this system.
        let own = folder == Path::new(LOGS);
        let name = own.then(bu_sys::system_fields).and_then(Result::ok);
        let mut journal = Self {
            folder: folder.into(),
            zone,
            host: name.map_or(Rc::from(&b""[..]), |name| name[1].as_bytes().into()),
            programs: programs
                .iter()
                .map(|(p, s)| (p.clone(), Rc::from(&**s)))
                .collect(),
            boots: Vec::new(),
            denied: Vec::new(),
            packed: Vec::new(),
            ends: BTreeMap::new(),
            size: 0,
            logs: 0,
        };
        let families = journal.families()?;
        journal.find_boots(&families)?;
        if journal.host.is_empty() {
            journal.find_host(&families);
        }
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
                let packed = ["xz", "bz2", "zst"].contains(&end);
                if packed
                    && path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .and_then(place)
                        .is_some()
                {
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
            if !SYSTEM.contains(&family)
                && head(&path)?.is_none_or(|head| !head.starts_with(HEADER))
            {
                continue;
            }
            self.size += meta.blocks() * 512;
            self.logs += 1;
            found.entry(family.into()).or_default().push((age, path));
        }
        self.denied.sort();
        let rank = |family: &Family| match family.service() {
            KERNEL => 0,
            INIT => 1,
            _ if family.system() => 2,
            _ => 3,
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

    /// The starts of the system, from the headers of the logs and from the records of logins.
    fn find_boots(&mut self, families: &[Family]) -> io::Result<()> {
        let mut oldest = i64::MAX;
        let mut starts: BTreeMap<String, i64> = BTreeMap::new();
        for family in families {
            for (index, path) in family.files.iter().enumerate() {
                let Some(head) = head(path)? else {
                    continue;
                };
                let mut head = lines(&head);
                let first = head.next().map_or(&b""[..], |(line, _)| line);
                if family.system() {
                    // Boots of before the first message are not in these logs.
                    if index == 0 {
                        let line = line::system(first, &self.zone, modified(path));
                        oldest = oldest.min(line.at.unwrap_or(i64::MAX));
                    }
                    continue;
                }
                let Some(id) = line::boot(first) else {
                    continue;
                };
                let at = head.next().and_then(|(line, _)| line::mark(line));
                let at = at.unwrap_or_else(|| modified(path));
                oldest = oldest.min(at);
                let start = starts.entry(id.into()).or_insert(at);
                *start = at.min(*start);
            }
        }
        let mut boots: Vec<Boot> = Vec::new();
        for start in self.records() {
            boots.push(Boot { id: None, start });
        }
        for (id, at) in starts {
            // The record is there before the first message, within the same second.
            let record = boots.iter().rposition(|boot| boot.start <= at + 2_000_000);
            let id = Some(Rc::from(&*id));
            match record {
                Some(index) if boots[index].id.is_none() => {
                    boots[index].id = id;
                    boots[index].start = at.min(boots[index].start);
                }
                _ => boots.push(Boot { id, start: at }),
            }
            boots.sort_by_key(|boot| boot.start);
        }
        // One that ended before the first message has nothing here.
        let ended = |index: usize| {
            boots[index].id.is_none()
                && boots.get(index + 1).is_none_or(|next| next.start <= oldest)
        };
        let gone = (0..boots.len()).take_while(|&index| ended(index)).count();
        self.boots = boots.split_off(gone);
        Ok(())
    }

    fn records(&self) -> Vec<i64> {
        let data = fs::read(self.folder.join("wtmp")).unwrap_or_default();
        let records = bu_utmp::read(&data).unwrap_or_default();
        let boots = records.iter().filter(|record| record.kind == bu_utmp::BOOT);
        let mut starts: Vec<_> = boots.map(|r| r.seconds * 1_000_000 + r.micros).collect();
        starts.sort_unstable();
        starts.dedup();
        starts
    }

    /// Logs from elsewhere: a service's log names no host, so take the one that messages name.
    fn find_host(&mut self, families: &[Family]) {
        let system = families.iter().filter(|family| family.system());
        for path in system.flat_map(|family| family.files.iter().rev()) {
            let head = head(path).ok().flatten().unwrap_or_default();
            let found = lines(&head).find_map(|(line, _)| line::system(line, &self.zone, 0).host);
            if let Some(host) = found {
                self.host = host.into();
                return;
            }
        }
    }

    fn boot_at(&self, at: i64) -> Option<usize> {
        self.boots.iter().rposition(|boot| boot.start <= at)
    }

    /// Whether the logs of a service, or of the kernel, are here.
    pub fn has(&self, name: &str) -> bool {
        self.ends.contains_key(&format!("{name}.log"))
    }

    /// The messages of the logs that `wanted` takes by name, in the order of their times. Logs that
    /// end before `since` are left out, and the others are whole.
    pub fn read(
        &mut self,
        wanted: &dyn Fn(&str) -> bool,
        since: Option<i64>,
    ) -> io::Result<Vec<Entry>> {
        let mut entries = Vec::new();
        let families = self.families()?;
        let mut first = None;
        for family in &families {
            let mut end = End::default();
            let heads = family.files.iter().map(|path| self.starts(family, path));
            let heads: Vec<_> = heads.collect::<io::Result<_>>()?;
            let last = family.files.len() - 1;
            let take = family.system() || wanted(family.service());
            let before = entries.len();
            for (index, path) in family.files.iter().enumerate() {
                let next = heads.get(index + 1).copied().flatten();
                let over = next.zip(since).is_some_and(|(next, since)| next < since);
                let live = family.live && index == last;
                if !take || over {
                    // What comes later may still be wanted.
                    if live {
                        end = End {
                            state: State::default(),
                            ..position(path)?
                        };
                    }
                    continue;
                }
                end = self.file(family, path, End::default(), &mut entries)?;
            }
            if family.name == SYSTEM[0] {
                first = entries[before..].iter().find_map(|e: &Entry| e.at);
            }
            self.ends.insert(family.name.clone(), end);
        }
        // syslogd writes a message there and here. auth.log has other lines, in another form.
        if let Some(first) = first {
            let second = first - first.rem_euclid(1_000_000);
            entries.retain(|e| e.transport != OLDER || e.at.is_none_or(|at| at < second));
        }
        settle(&mut entries);
        Ok(entries)
    }

    /// The time of the first message of a log.
    fn starts(&self, family: &Family, path: &Path) -> io::Result<Option<i64>> {
        let head = head(path)?.unwrap_or_default();
        let mut head = lines(&head).map(|(line, _)| line);
        if family.system() {
            let first = head.next().unwrap_or_default();
            return Ok(line::system(first, &self.zone, modified(path)).at);
        }
        Ok(head.nth(1).and_then(line::mark))
    }

    /// The rest of a log from where it was read to.
    fn file(
        &self,
        family: &Family,
        path: &Path,
        from: End,
        entries: &mut Vec<Entry>,
    ) -> io::Result<End> {
        let mut end = position(path)?;
        let data = if from.offset > 0 {
            let mut file = File::open(path)?;
            file.seek(SeekFrom::Start(from.offset))?;
            let mut data = Vec::new();
            file.read_to_end(&mut data)?;
            data
        } else {
            bytes(path)?
        };
        end.offset = from.offset;
        end.state = from.state;
        let year = modified(path);
        for (line, whole) in lines(&data) {
            // Its writer is not done with it, unless nobody writes here anymore.
            if !whole && family.live && self.folder == Path::new(LOGS) {
                break;
            }
            end.offset += line.len() as u64 + u64::from(whole);
            if family.system() {
                entries.push(self.message(family, line, year, &mut end.state));
            } else {
                entries.extend(self.output(family, line, &mut end.state));
            }
        }
        Ok(end)
    }

    /// A line of a log that blogd keeps, if it is a message.
    fn output(&self, family: &Family, line: &[u8], state: &mut State) -> Option<Entry> {
        if line.starts_with(HEADER) {
            let id = line::boot(line)?;
            state.boot = self
                .boots
                .iter()
                .position(|boot| boot.id.as_deref() == Some(id));
            state.order = state
                .boot
                .map_or(state.order, |index| self.boots[index].start);
            state.at = None;
            return None;
        }
        if let Some(at) = line::mark(line) {
            state.at = Some(at);
            state.order = later(state.order, at);
            return None;
        }
        let name = family.service();
        let (level, facility, transport, text) = match name {
            KERNEL => {
                let (level, text) = line::kernel(line);
                (level, 0, "kernel", text)
            }
            INIT => (6, 3, "stdout", line::init(line)),
            _ => (6, 3, "stdout", line::service(line)),
        };
        // The times are whole seconds. What a service wrote in its last one comes before its end.
        let ends = [" exited (", " stopped (", " killed by "];
        let ends = ends.iter().any(|end| text.windows(end.len()).any(|part| part == end.as_bytes()));
        if name == INIT && ends {
            state.order = state.at.map_or(state.order, |at| later(state.order, at + 1));
        }
        let own = name != KERNEL && name != INIT;
        Some(Entry {
            at: state.at,
            boot: state.boot,
            host: self.host.clone(),
            tag: name.as_bytes().into(),
            pid: None,
            level: Some(level),
            facility: Some(facility),
            transport,
            service: own.then(|| name.into()),
            text: text.to_vec(),
            order: state.order,
        })
    }

    /// A line of the system log.
    fn message(&self, family: &Family, line: &[u8], year: i64, state: &mut State) -> Entry {
        let found = line::system(line, &self.zone, year);
        if let Some(at) = found.at {
            state.order = later(state.order, at);
            state.boot = self.boot_at(at);
        }
        let named = |name: &str| name.as_bytes().eq_ignore_ascii_case(&found.tag);
        let program = self.programs.iter().find(|(program, _)| named(program));
        let twice = family.name != SYSTEM[0] && !found.signed;
        Entry {
            at: found.at,
            boot: state.boot,
            host: found.host.map_or(self.host.clone(), Rc::from),
            tag: found.tag.as_slice().into(),
            pid: found.pid,
            level: found.priority.map(|p| p & 7),
            facility: found.priority.map(|p| p >> 3),
            transport: if twice { OLDER } else { "syslog" },
            service: program.map(|(_, service)| service.clone()),
            text: found.text,
            order: state.order,
        }
    }

    /// What the logs that `wanted` takes have got since the last call, also in one that was rotated
    /// in between.
    pub fn more(&mut self, wanted: &dyn Fn(&str) -> bool) -> io::Result<Vec<Entry>> {
        let mut entries = Vec::new();
        for path in fs::read_dir(&self.folder)? {
            let name = path?.file_name();
            let Some((family, 0)) = name.to_str().and_then(place) else {
                continue;
            };
            let family = Family {
                name: family.into(),
                files: Vec::new(),
                live: true,
            };
            // The messages are in the first of these as soon as it is there.
            let twice =
                family.system() && family.name != SYSTEM[0] && self.ends.contains_key(SYSTEM[0]);
            if !(family.system() || wanted(family.service()))
                || (twice && family.name != "auth.log")
            {
                continue;
            }
            let path = self.folder.join(&family.name);
            let Ok(now) = position(&path) else {
                continue;
            };
            let mut from = self.ends.get(&family.name).cloned().unwrap_or_default();
            if from.inode == now.inode && from.offset == now.offset {
                continue;
            }
            if from.inode != 0 && from.inode != now.inode {
                // The rest of the old one, and those that came and went.
                let mut older = self.families()?;
                older.retain(|other| other.name == family.name);
                let files = older.pop().map_or(Vec::new(), |other| other.files);
                let at = files
                    .iter()
                    .position(|p| position(p).is_ok_and(|e| e.inode == from.inode));
                for file in files.iter().skip(at.unwrap_or(files.len())) {
                    if *file != path {
                        self.file(&family, file, std::mem::take(&mut from), &mut entries)?;
                    }
                }
                from = End::default();
            } else if now.offset < from.offset {
                from = End::default();
            }
            if from.offset == 0
                && !family.system()
                && head(&path)?.is_none_or(|h| !h.starts_with(HEADER))
            {
                continue;
            }
            self.learn(&path)?;
            let end = self.file(&family, &path, from, &mut entries)?;
            self.ends.insert(family.name, end);
        }
        entries.retain(|e| e.transport != OLDER || !self.ends.contains_key(SYSTEM[0]));
        settle(&mut entries);
        Ok(entries)
    }

    /// A header may name a boot that is new here.
    fn learn(&mut self, path: &Path) -> io::Result<()> {
        let head = head(path)?.unwrap_or_default();
        let first = lines(&head).next().map_or(&b""[..], |(line, _)| line);
        let known = |id: &str| self.boots.iter().any(|boot| boot.id.as_deref() == Some(id));
        if let Some(id) = line::boot(first).filter(|id| !known(id)) {
            let start = lines(&head).nth(1).and_then(|(line, _)| line::mark(line));
            let start = start.unwrap_or_else(|| modified(path));
            self.boots.push(Boot {
                id: Some(id.into()),
                start,
            });
        }
        Ok(())
    }
}

/// The transport of a line that syslogd wrote without its level, until it is known to be the only
/// copy.
const OLDER: &str = "syslog ";

/// A clock that is set back does not change the order of what one program wrote. After a longer way
/// back the times are all there is.
fn later(order: i64, at: i64) -> i64 {
    if order > at && order - at < 3_600_000_000 {
        order
    } else {
        at
    }
}

fn settle(entries: &mut [Entry]) {
    for entry in &mut *entries {
        entry.transport = entry.transport.trim_end();
    }
    entries.sort_by_key(|entry| (entry.boot, entry.order));
}

fn modified(path: &Path) -> i64 {
    fs::metadata(path).map_or(0, |meta| meta.mtime() * 1_000_000)
}

fn position(path: &Path) -> io::Result<End> {
    let meta = fs::metadata(path)?;
    Ok(End {
        inode: meta.ino(),
        offset: meta.len(),
        state: State::default(),
    })
}

/// The first lines of a log, or None if it is empty.
fn head(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let mut data = vec![0; 4096];
    if path.extension().is_some_and(|end| end == "gz") {
        let mut unpacked = Vec::new();
        let mut unpacker = bu_flate::GzipUnpacker::new();
        let count = File::open(path)?.read(&mut data)?;
        // A damaged one is told of when it is read.
        let _ = unpacker.unpack(&data[..count], &mut unpacked, 4096);
        data = unpacked;
    } else {
        let count = File::open(path)?.read(&mut data)?;
        data.truncate(count);
    }
    Ok(Some(data).filter(|data| !data.is_empty()))
}

#[cfg(test)]
mod tests;
