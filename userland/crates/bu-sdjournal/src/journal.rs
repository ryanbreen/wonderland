//! All files of a journal as one: which messages are asked for, and in which order they came.
use crate::file::{Entry, Field, File, Id, Names, ARCHIVED};
use bu_sys::below::Folder;
use std::{
    cmp::Ordering,
    collections::{HashSet, VecDeque},
    io,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, SystemTime},
};

/// What a message has to have.
#[derive(Clone, Debug)]
pub enum Match {
    /// This field, as `NAME=value`.
    Is(Vec<u8>),
    All(Vec<Match>),
    Any(Vec<Match>),
}
impl Match {
    pub fn is(name: &str, value: &str) -> Self {
        Self::Is(format!("{name}={value}").into_bytes())
    }
    /// Everything.
    pub fn every() -> Self {
        Self::All(Vec::new())
    }

    /// The places of the messages in a file that match, or None if all do.
    fn list(&self, file: &mut File) -> Option<Vec<u64>> {
        match self {
            Self::Is(whole) => Some(file.find(whole).map_or(Vec::new(), |at| file.with(at))),
            Self::All(parts) => {
                let mut found: Option<Vec<u64>> = None;
                for part in parts {
                    if found.as_ref().is_some_and(Vec::is_empty) {
                        break;
                    }
                    found = match (found, part.list(file)) {
                        (Some(one), Some(other)) => Some(both(&one, &other)),
                        (one, other) => one.or(other),
                    };
                }
                found
            }
            Self::Any(parts) => {
                let mut all = Vec::new();
                for part in parts {
                    all.extend(part.list(file)?);
                }
                all.sort_unstable();
                all.dedup();
                Some(all)
            }
        }
    }

    /// Whether a message that is in memory matches.
    pub fn takes(&self, fields: &[Rc<Field>]) -> bool {
        match self {
            Self::Is(whole) => fields.iter().any(|field| field.whole() == whole),
            Self::All(parts) => parts.iter().all(|part| part.takes(fields)),
            Self::Any(parts) => parts.iter().any(|part| part.takes(fields)),
        }
    }
}

/// What is in both lists. The longer one is searched, which may be all messages of a file.
fn both(one: &[u64], other: &[u64]) -> Vec<u64> {
    let (few, mut many) = if one.len() < other.len() {
        (one, other)
    } else {
        (other, one)
    };
    let mut found = Vec::new();
    for &at in few {
        // The next one is likely to be near.
        let mut step = 1;
        while many.get(step).is_some_and(|&next| next < at) {
            step *= 2;
        }
        let skip = many[..many.len().min(step + 1)].partition_point(|&next| next < at);
        many = &many[skip..];
        if many.first() == Some(&at) {
            found.push(at);
        }
    }
    found
}

/// Where a cursor stands, as `s=...;i=...;b=...;m=...;t=...;x=...`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cursor {
    pub sequence: Option<(Id, u64)>,
    pub boot: Option<(Id, u64)>,
    pub real: Option<u64>,
    pub hash: Option<u64>,
}

pub fn hex(id: &Id) -> String {
    use std::fmt::Write;
    id.iter().fold(String::with_capacity(32), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// 32 hexadecimal digits, or a UUID.
pub fn id(text: &str) -> Option<Id> {
    let parts: Vec<_> = text.split('-').map(str::len).collect();
    if parts != [32] && parts != [8, 4, 4, 4, 12] {
        return None;
    }
    let text = text.replace('-', "");
    let mut id = [0; 16];
    for (at, byte) in id.iter_mut().enumerate() {
        let digits = text.get(at * 2..at * 2 + 2)?;
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        *byte = u8::from_str_radix(digits, 16).ok()?;
    }
    Some(id)
}

impl Cursor {
    pub fn read(text: &str) -> Option<Self> {
        let mut cursor = Self::default();
        let (mut sequence, mut number, mut boot, mut mono) = (None, None, None, None);
        for part in text.split(';') {
            let (name, value) = part.split_once('=')?;
            let count = || u64::from_str_radix(value, 16).ok();
            match name {
                "s" => sequence = Some(id(value)?),
                "i" => number = Some(count()?),
                "b" => boot = Some(id(value)?),
                "m" => mono = Some(count()?),
                "t" => cursor.real = Some(count()?),
                "x" => cursor.hash = Some(count()?),
                _ => {}
            }
        }
        cursor.sequence = sequence.zip(number);
        cursor.boot = boot.zip(mono);
        let good = cursor.sequence.is_some() || cursor.boot.is_some() || cursor.real.is_some();
        good.then_some(cursor)
    }

    /// Where a message stands to the cursor, by the best that both know.
    fn order(&self, entry: &Entry) -> Ordering {
        if let Some((sequence, number)) = self.sequence {
            if sequence == entry.sequence {
                return entry.number.cmp(&number);
            }
        }
        let boot = self.boot.filter(|(boot, _)| *boot == entry.boot);
        let mono = boot.map_or(Ordering::Equal, |(_, mono)| entry.mono.cmp(&mono));
        let real = self
            .real
            .map_or(Ordering::Equal, |real| entry.real.cmp(&real));
        let hash = self
            .hash
            .map_or(Ordering::Equal, |hash| entry.hash.cmp(&hash));
        mono.then(real).then(hash)
    }
    /// Whether this is the message of the cursor.
    pub fn is(&self, entry: &Entry) -> bool {
        self.order(entry).is_eq()
    }
}
impl Entry {
    pub fn cursor(&self) -> String {
        format!(
            "s={};i={:x};b={};m={:x};t={:x};x={:x}",
            hex(&self.sequence),
            self.number,
            hex(&self.boot),
            self.mono,
            self.real,
            self.hash
        )
    }
}

/// Where to begin.
#[derive(Clone, Debug, Default)]
pub enum From {
    #[default]
    End,
    Time(u64),
    Cursor(Cursor),
}

/// Messages that somebody asks for.
#[derive(Clone, Debug)]
pub struct Ask {
    pub wants: Match,
    pub from: From,
    /// Not after this time.
    pub until: Option<u64>,
    /// Not after this message.
    pub last: Option<Cursor>,
    /// The newest first. `from` is then still the oldest.
    pub back: bool,
}
impl Default for Ask {
    fn default() -> Self {
        Self {
            wants: Match::every(),
            from: From::End,
            until: None,
            last: None,
            back: false,
        }
    }
}

/// What of the files of a folder is meant.
#[derive(Clone, Debug, Default)]
pub struct Which {
    /// Only the system's, or only those of this user.
    pub system: bool,
    pub user: Option<u32>,
}
impl Which {
    fn takes(&self, name: &str) -> bool {
        if !self.system && self.user.is_none() {
            return true;
        }
        let of = |start: &str| {
            let rest = name.strip_prefix(start);
            rest.is_some_and(|rest| rest.starts_with(['.', '@']))
        };
        self.system && of("system") || self.user.is_some_and(|user| of(&format!("user-{user}")))
    }
}

struct Part {
    file: File,
    /// The messages that are asked for, and which of them comes next.
    list: Vec<u64>,
    next: usize,
    end: usize,
    head: Option<Entry>,
    /// How many of all messages of the file are known, for those that come later.
    seen: u64,
    /// It was looked at again after it was first read.
    done: bool,
}

/// A folder where new files can come.
struct Watched {
    folder: Folder,
    which: Which,
    /// When its names last changed, if they were read long enough after that.
    seen: Option<SystemTime>,
}

/// The clock of a file system can stand still for so long while names change.
const TICK: Duration = Duration::from_secs(2);

pub struct Journal {
    parts: Vec<Part>,
    folders: Vec<Watched>,
    nodes: HashSet<(u64, u64)>,
    back: bool,
    /// The part whose message is the next one, and the best of the others.
    ahead: Option<(usize, Option<usize>)>,
    last: Option<Entry>,
    /// Files that may not be read, and those that are damaged or too new, with the reason.
    pub denied: Vec<PathBuf>,
    pub wrong: Vec<(PathBuf, io::Error)>,
}

/// A message, and the file that it is in.
pub struct Found {
    pub entry: Entry,
    part: usize,
}

impl Default for Journal {
    fn default() -> Self {
        Self::new()
    }
}

impl Journal {
    pub fn new() -> Self {
        Self {
            parts: Vec::new(),
            folders: Vec::new(),
            nodes: HashSet::new(),
            back: false,
            ahead: None,
            last: None,
            denied: Vec::new(),
            wrong: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    pub fn files(&mut self) -> impl Iterator<Item = &mut File> {
        self.parts.iter_mut().map(|part| &mut part.file)
    }

    /// Adds a file that somebody names, unless it is there already. Says whether it was added.
    pub fn add(&mut self, path: &Path) -> bool {
        self.put(path, File::open(path))
    }

    fn put(&mut self, path: &Path, file: io::Result<File>) -> bool {
        let file = match file {
            Ok(file) => file,
            Err(e) => {
                let (denied, wrong) = (&mut self.denied, &mut self.wrong);
                match e.kind() {
                    // A file can go while others are read.
                    io::ErrorKind::NotFound => {}
                    io::ErrorKind::PermissionDenied if denied.iter().all(|p| p != path) => {
                        denied.push(path.to_owned())
                    }
                    io::ErrorKind::PermissionDenied => {}
                    _ if wrong.iter().all(|(p, _)| p != path) => wrong.push((path.to_owned(), e)),
                    _ => {}
                }
                return false;
            }
        };
        if file.node().is_some_and(|node| !self.nodes.insert(node)) {
            return false;
        }
        self.parts.push(Part {
            file,
            list: Vec::new(),
            next: 0,
            end: 0,
            head: None,
            seen: 0,
            done: false,
        });
        // All files together keep up to 32 MiB.
        let room = (2048 / self.parts.len()).clamp(8, 512);
        self.parts.iter_mut().for_each(|part| part.file.room = room);
        true
    }

    /// Adds the files of a folder, and looks there again for new ones.
    pub fn add_folder(&mut self, folder: &Folder, which: &Which) -> io::Result<()> {
        self.look(folder, which)?;
        self.folders.push(Watched {
            folder: folder.clone(),
            which: which.clone(),
            seen: None,
        });
        Ok(())
    }

    /// Looks for new files, unless the folder is as it was. Says whether it can have changed.
    fn look_again(&mut self, watched: &mut Watched) -> bool {
        let open = watched.folder.folder(&watched.folder.path);
        let changed = open.and_then(|open| open.metadata()?.modified());
        let changed = changed.ok();
        if changed.is_some() && watched.seen == changed {
            return false;
        }
        let good = self.look(&watched.folder, &watched.which).is_ok();
        watched.seen = changed.filter(|at| good && at.elapsed().is_ok_and(|ago| ago > TICK));
        true
    }

    fn look(&mut self, folder: &Folder, which: &Which) -> io::Result<bool> {
        let mut paths = Vec::new();
        for name in folder.names(&folder.path)? {
            let text = name.to_string_lossy();
            let journal = text.ends_with(".journal") || text.ends_with(".journal~");
            if journal && which.takes(&text) {
                paths.push(folder.path.join(&name));
            }
        }
        paths.sort();
        let mut new = false;
        for path in paths {
            let file = folder.file(&path);
            new |= self.put(&path, file.and_then(|disk| File::read(&path, disk)));
        }
        Ok(new)
    }

    /// Starts to read what is asked for.
    pub fn ask(&mut self, ask: &Ask) {
        self.back = ask.back;
        self.last = None;
        for part in &mut self.parts {
            let file = &mut part.file;
            part.seen = file.header.entries;
            part.list = ask.wants.list(file).unwrap_or_else(|| file.all());
            part.next = match &ask.from {
                From::End => 0,
                From::Time(time) => file.before(&part.list, *time),
                From::Cursor(cursor) => part
                    .list
                    .partition_point(|&at| file.entry(at).is_ok_and(|e| cursor.order(&e).is_lt())),
            };
            part.end = match ask.until {
                Some(time) => file.before(&part.list, time.saturating_add(1)),
                None => part.list.len(),
            };
            if let Some(last) = &ask.last {
                let list = &part.list[..part.end.max(part.next)];
                let not_after = |&at: &u64| file.entry(at).is_ok_and(|e| last.order(&e).is_le());
                part.end = list.partition_point(not_after);
            }
            part.end = part.end.max(part.next);
            part.head = None;
            part.advance(ask.back);
        }
        self.choose();
    }

    /// Whether `one` comes before `other` in the direction in which this reads.
    fn sooner(&self, one: &Entry, other: &Entry) -> bool {
        let order = one.order(other);
        if self.back {
            order.is_gt()
        } else {
            order.is_lt()
        }
    }

    fn choose(&mut self) {
        let mut best: Option<usize> = None;
        let mut second: Option<usize> = None;
        for (index, part) in self.parts.iter().enumerate() {
            let Some(head) = &part.head else { continue };
            let head_of = |index: Option<usize>| index.and_then(|i| self.parts[i].head.as_ref());
            if head_of(best).is_none_or(|other| self.sooner(head, other)) {
                second = best;
                best = Some(index);
            } else if head_of(second).is_none_or(|other| self.sooner(head, other)) {
                second = Some(index);
            }
        }
        self.ahead = best.map(|best| (best, second));
    }

    /// The next message. One that is in several files comes once.
    pub fn next(&mut self) -> Option<Found> {
        loop {
            let (best, second) = self.ahead?;
            let entry = self.parts[best].head.take()?;
            self.parts[best].advance(self.back);
            // Most messages in a row are in one file.
            let still = match (&self.parts[best].head, second) {
                (Some(_), None) => true,
                (Some(head), Some(second)) => {
                    let other = self.parts[second].head.as_ref();
                    other.is_some_and(|other| self.sooner(head, other))
                }
                _ => false,
            };
            if !still {
                self.choose();
            }
            let twice = self
                .last
                .as_ref()
                .is_some_and(|last| last.order(&entry).is_eq());
            if !twice {
                self.last = Some(Entry {
                    items: Vec::new(),
                    ..entry
                });
                let entry = Entry {
                    items: entry.items,
                    ..entry
                };
                return Some(Found { entry, part: best });
            }
        }
    }

    /// The fields of a message that have these names. A damaged one is left out.
    pub fn fields(&mut self, found: &Found, names: &Rc<Names>) -> Vec<Rc<Field>> {
        let part = self.parts.get_mut(found.part);
        part.map_or(Vec::new(), |part| {
            part.file.fields(&found.entry.items, names)
        })
    }

    /// The messages that came since the last look, in their order, if they match.
    pub fn more(&mut self, ask: &Ask) -> Vec<Found> {
        // A file that is deleted was read to its end by now, and takes room as long as it is open.
        let nodes = &mut self.nodes;
        self.parts.retain(|part| {
            let gone = part.done && part.file.gone;
            if let Some(node) = part.file.node().filter(|_| gone) {
                nodes.remove(&node);
            }
            !gone
        });
        self.ahead = None;
        let mut folders = std::mem::take(&mut self.folders);
        let mut moved = false;
        for folder in &mut folders {
            moved |= self.look_again(folder);
        }
        self.folders = folders;
        let mut lists = Vec::new();
        let names = Names::all();
        for (index, part) in self.parts.iter_mut().enumerate() {
            // Nobody writes to an archived file, but it can be deleted.
            if part.done && part.file.header.state == ARCHIVED && !moved {
                continue;
            }
            let changed = matches!(part.file.refresh(), Ok(true));
            part.done = true;
            if !changed && part.seen != 0 {
                continue;
            }
            let mut found = VecDeque::new();
            let list = part.file.all();
            let known = usize::try_from(part.seen).unwrap_or(usize::MAX);
            for &at in list.get(known..).unwrap_or_default() {
                let Ok(entry) = part.file.entry(at) else {
                    continue;
                };
                let fields = part.file.fields(&entry.items, &names);
                if ask.wants.takes(&fields) {
                    found.push_back(Found { entry, part: index });
                }
            }
            part.seen = part.seen.max(list.len() as u64);
            lists.push(found);
        }
        let mut found = merged(lists);
        // A rotated file has the messages of the one before it only if it was renamed.
        found.dedup_by(|a, b| a.entry.order(&b.entry).is_eq());
        if let Some(last) = &self.last {
            found.retain(|found| !(found.entry.order(last).is_eq()));
        }
        found
    }

    /// The values of a field in all files, each once and the newest of each file first.
    pub fn values(&mut self, name: &[u8]) -> Vec<Vec<u8>> {
        let mut known = HashSet::new();
        let mut values = Vec::new();
        for part in &mut self.parts {
            for at in part.file.values(name) {
                if let Ok(field) = part.file.field(at) {
                    if !known.contains(field.value()) {
                        known.insert(field.value().to_vec());
                        values.push(field.value().to_vec());
                    }
                }
            }
        }
        values
    }

    pub fn names(&mut self) -> Vec<Vec<u8>> {
        let mut known = HashSet::new();
        let mut names: Vec<_> = self.files().flat_map(File::names).collect();
        names.retain(|name| known.insert(name.clone()));
        names
    }

    /// For each value of the field, the first and the last message that has it and what is wanted.
    pub fn spans(&mut self, name: &[u8], wants: &Match) -> Vec<(Vec<u8>, Entry, Entry)> {
        let mut spans: Vec<(Vec<u8>, Entry, Entry)> = Vec::new();
        for part in &mut self.parts {
            let file = &mut part.file;
            let list = wants.list(file);
            for at in file.values(name) {
                let Ok(field) = file.field(at) else { continue };
                let mut own = file.with(at);
                if let Some(list) = &list {
                    own = both(list, &own);
                }
                let first = own.iter().find_map(|&at| file.entry(at).ok());
                let last = own.iter().rev().find_map(|&at| file.entry(at).ok());
                let (Some(first), Some(last)) = (first, last) else {
                    continue;
                };
                match spans.iter_mut().find(|(value, ..)| value == field.value()) {
                    Some((_, start, end)) => {
                        if first.order(start).is_lt() {
                            *start = first;
                        }
                        if last.order(end).is_gt() {
                            *end = last;
                        }
                    }
                    None => spans.push((field.value().to_vec(), first, last)),
                }
            }
        }
        spans.sort_by_key(|(_, first, _)| (first.real, first.mono, first.number, first.boot));
        spans
    }
}

/// Lists that are in order each as one. Clocks that were set can put three messages of three files
/// in a circle, so there is no order of all of them that a sort could rely on.
fn merged(mut lists: Vec<VecDeque<Found>>) -> Vec<Found> {
    let mut all = Vec::new();
    loop {
        let mut best: Option<(usize, &Entry)> = None;
        for (index, list) in lists.iter().enumerate() {
            let Some(head) = list.front() else { continue };
            if best.is_none_or(|(_, other)| head.entry.order(other).is_lt()) {
                best = Some((index, &head.entry));
            }
        }
        let Some(index) = best.map(|(index, _)| index) else {
            return all;
        };
        all.extend(lists[index].pop_front());
    }
}

impl Part {
    /// Goes to the next message that can be read.
    fn advance(&mut self, back: bool) {
        self.head = None;
        while self.head.is_none() && self.next < self.end {
            let at = if back {
                self.end -= 1;
                self.list[self.end]
            } else {
                self.next += 1;
                self.list[self.next - 1]
            };
            self.head = self.file.entry(at).ok();
        }
    }
}
