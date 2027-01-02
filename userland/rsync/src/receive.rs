//! The part of the receiver that reads: lists, what the sender says of each file, and the data of files.
//! It never writes to the sender, so that this one can always go on.
use crate::{
    debug::tell,
    asked::Asked,
    convert,
    attrs::Look,
    files::{mark, Extra, File, Files},
    ids::Map,
    info,
    link::{lock, In, Out, Stop},
    options::Options,
    pack::Unpacker,
    place::Place,
    report::{item, Line, Put, Report},
    rules::{Ask, Side},
    say::{Full, IO_ANY, Quit, Say, Shown},
    source::{is_unsafe, MUNGED},
};
use bu_rsync::{
    attrs::{LARGEST_VALUE, MOST_XATTRS},
    data::Head,
    list::{self, flag, Entry, Lists},
    plan::{can, Agreed, Squeeze},
    sums::Running,
    wire::{Indexes, Source as _, DELETED, DONE, LIST_OF, NO_MORE_LISTS},
};
use bu_sys::server::close_checked;
use std::{
    cell::Cell,
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    io::{self, Seek, SeekFrom, Write},
    os::unix::fs::FileExt,
    sync::{
        atomic::Ordering::Relaxed,
        mpsc::{Receiver as Queue, Sender},
        Arc, Mutex,
    },
};

pub const PARTIAL: u8 = 0x81;
pub const BACKUP: u8 = 0x82;
pub const FUZZY: u8 = 0x83;

/// What the generator hears of.
pub enum Event {
    List(Arc<Files>),
    NoMore,
    /// The file is in its place, and whole if all was set that was asked for. Or it will not come at all.
    Arrived(i32, bool),
    Lost(i32),
    /// The long values of its extended attributes were set, or not all of them.
    Set(i32, bool),
    /// Its data was not right.
    Again(i32),
    Done,
    /// The reader goes on when the generator has looked at all that it was told and drops this.
    Meet(Sender<()>),
    End(Result<(), Quit>),
    Many(Vec<Event>),
}
/// What the generator has said to the sender of a file. The sender says it again ahead of the data, and what it
/// says is only compared with this: the file that is used and how it was cut come from here.
#[derive(Default)]
pub struct Wish {
    pub index: i32,
    pub flags: u16,
    pub base: Option<u8>,
    /// As it was sent.
    pub name: Option<Vec<u8>>,
    /// The numbers of the long values that were asked for.
    pub values: Vec<usize>,
    pub head: Head,
    /// The file that was cut.
    pub old: Option<Vec<u8>>,
    /// The file lacks long values, and gets them when they are here.
    pub owes: bool,
}
/// All of them, in the order in which the answers come.
pub type Wishes = Arc<Mutex<VecDeque<Wish>>>;
/// The wishes when a batch answers, which does not listen: it has what somebody else has asked for.
struct Open {
    wishes: BTreeMap<i32, Wish>,
    /// The file that was asked for of those that are hard links to each other.
    links: HashMap<(i64, i64), i32>,
    /// The generator was told of something since, which can lead to more of them.
    grows: Cell<bool>,
}

/// The way to the generator. What only says that a file is there or not waits for the next ones, because each
/// call would wake it up: until there are many, something else is told, or this side waits itself.
#[derive(Clone)]
pub struct Post {
    to: Sender<Event>,
    held: Arc<Mutex<Vec<Event>>>,
}
impl Post {
    pub fn new(to: Sender<Event>) -> Self {
        Self { to, held: Arc::default() }
    }
    pub fn send(&self) -> Result<(), Quit> {
        let held = std::mem::take(&mut *lock(&self.held));
        if held.is_empty() {
            return Ok(());
        }
        self.now(Event::Many(held))
    }
    fn now(&self, event: Event) -> Result<(), Quit> {
        // If nobody hears it, the generator has ended with an error of its own.
        self.to.send(event).map_err(|_| Quit { code: 12, told: true, ..Quit::default() })
    }
    pub fn tell(&self, event: Event) -> Result<(), Quit> {
        if !matches!(event, Event::Arrived(..) | Event::Lost(_)) {
            self.send()?;
            return self.now(event);
        }
        let many = {
            let mut held = lock(&self.held);
            held.push(event);
            held.len() >= 64
        };
        if many { self.send() } else { Ok(()) }
    }
}

pub struct Receiver<'a> {
    pub o: &'a Options,
    pub a: &'a Agreed,
    pub out: &'a Out,
    pub say: &'a Say,
    pub report: &'a Mutex<Option<Report>>,
    pub tell: Post,
    /// Where the files go, once the generator has found that out.
    pub places: Queue<Place<'a>>,
    /// The names that the user asked for, if this side is the client.
    pub asked: Option<Asked>,
    wishes: Wishes,
    batch: Option<Open>,
    place: Option<Place<'a>>,
    lists: VecDeque<Arc<Files>>,
    kept: Option<Arc<Files>>,
    reader: Lists,
    got: Indexes,
    users: Map,
    groups: Map,
    unpacker: Unpacker,
    /// The folders whose own lists are still to come.
    folders: Vec<Option<Announced>>,
    parts: bool,
    count: usize,
    more: bool,
    again: HashSet<i32>,
    /// Whether the file that came last is in its place.
    stands: bool,
    matched: u64,
    literal: u64,
    /// Old blocks of the file that is read now are not there, so what is written of it is no part of it.
    lacks: bool,
    bytes: Vec<u8>,
    /// The memory for what the sender has told of and is still needed: lists, names of folders, and values. With
    /// that of the attributes in the lists it is at most MOST.
    held: u64,
    most: u64,
}
/// What --max-alloc=0 leaves.
const NO_LIMIT: u64 = 1 << 36;
/// The name of a folder, and what the list ahead said of it.
type Announced = (Vec<u8>, File, Option<Extra>);
/// The file that is being written.
struct Target {
    file: std::fs::File,
    at: u64,
    /// Runs of zeros are left out.
    sparse: bool,
    /// Up to here the file has blocks already, so zeros have to be made there.
    had: u64,
    /// It is a file, and no device, which has no size to be set.
    plain: bool,
}
impl Target {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        if !self.sparse {
            return self.put(bytes);
        }
        const HOLE: usize = 1024;
        let is_hole = |part: &[u8]| part.iter().all(|b| *b == 0);
        for run in bytes.chunks(HOLE) {
            if self.plain && is_hole(run) && (self.at >= self.had || punch(&self.file, self.at, run.len() as u64)) {
                self.skip(run.len() as u64)?;
            } else {
                self.put(run)?;
            }
        }
        Ok(())
    }
    /// Only what the system has taken counts.
    fn put(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            match self.file.write(bytes) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => {
                    self.at += n as u64;
                    bytes = &bytes[n..];
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
    fn skip(&mut self, n: u64) -> io::Result<()> {
        self.at = self.file.seek(SeekFrom::Start(self.at.saturating_add(n)))?;
        Ok(())
    }
}

impl<'a> Receiver<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        o: &'a Options, a: &'a Agreed, out: &'a Out, say: &'a Say, report: &'a Mutex<Option<Report>>, tell: Sender<Event>,
        places: Queue<Place<'a>>, asked: Option<Asked>, wishes: Wishes,
    ) -> Result<Self, Quit> {
        Ok(Self {
            o,
            a,
            out,
            say,
            report,
            tell: Post::new(tell),
            places,
            asked,
            wishes,
            batch: o.read_batch.is_some().then(|| Open { wishes: BTreeMap::new(), links: HashMap::new(), grows: Cell::new(true) }),
            place: None,
            lists: VecDeque::new(),
            kept: None,
            reader: Lists::limited(if o.most > 0 { o.most } else { NO_LIMIT }),
            got: Indexes::new(a.protocol),
            users: Map::new(o, true, say)?,
            groups: Map::new(o, false, say)?,
            unpacker: Unpacker::new(a, o.most),
            folders: Vec::new(),
            parts: a.has(can::PARTS) && a.options.recursive,
            count: 0,
            more: true,
            again: HashSet::new(),
            stands: true,
            matched: 0,
            literal: 0,
            lacks: false,
            bytes: vec![0; 1 << 17],
            held: 0,
            most: if o.most > 0 { o.most } else { NO_LIMIT },
        })
    }
    /// Whether N bytes more can be held.
    fn has_room(&self, n: u64) -> Result<(), Quit> {
        if self.held.saturating_add(self.reader.size()).saturating_add(n) <= self.most {
            return Ok(());
        }
        let text = format!("[Receiver] exceeded --max-alloc={} setting (lists, attributes, and values together)", self.most);
        Err(Quit::saying(22, "util2.c(80)", text))
    }
    fn tell(&self, event: Event) -> Result<(), Quit> {
        if let Some(open) = self.batch.as_ref().filter(|_| !matches!(event, Event::Arrived(..))) {
            open.grows.set(true);
        }
        self.tell.tell(event)
    }
    pub fn run(mut self, from: &mut In, stop: &Stop) -> Result<(), Quit> {
        from.lost = Some(self.tell.clone());
        let result = self.read(from);
        from.lost = None;
        let _ = self.tell(Event::End(result.clone()));
        if result.is_err() {
            // The sender may wait until somebody takes what it writes, and the generator for the sender.
            from.swallow(|| stop.is_set());
        }
        result
    }
    fn read(&mut self, from: &mut In) -> Result<(), Quit> {
        let o = self.o;
        let p = self.a.protocol;
        let told = o.info[info::FLIST] > 0 && !o.server && (o.takes_folders() || o.files_from.is_some());
        self.say.log(b"receiving file list");
        if told && self.parts {
            self.say.show(b"receiving incremental file list\n");
        } else if told {
            self.say.list("receiving file list ... ", o.info[info::FLIST] > 1 || o.progress);
        }
        let first = self.list(from, i32::from(self.parts), None)?;
        tell!(o, self.say, RECV 1, "recv_files({}) starting", first.items.len());
        let mut phase = 0;
        let mut next = |say: &Say| {
            phase += 1;
            match phase {
                1 | 2 => tell!(o, say, RECV 1, "recv_files phase={phase}"),
                3 => tell!(o, say, RECV 1, "recv_files finished"),
                _ => {}
            }
        };
        if told && !self.parts {
            self.say.listed(first.items.len());
        }
        if first.items.is_empty() && !o.server {
            // The sender has ended after a list with nothing in it.
            if let Some(report) = &mut *lock(self.report) {
                (report.stats.written, report.stats.read) = (self.out.wrote(), from.came());
            }
            return Ok(());
        }
        self.tell(Event::List(first))?;
        if !self.parts {
            self.more = false;
            self.tell(Event::NoMore)?;
        }
        from.acts_as("receiver");
        // The "done" that come behind those of the lists.
        let mut left = match p {
            31.. => 3,
            29.. => 2,
            _ => 1,
        };
        loop {
            let got = &mut self.got;
            let index = from.get(|r| got.read(r))?;
            match index {
                DONE => {
                    self.miss()?;
                    if let Some(list) = self.lists.pop_front() {
                        self.round(list.ahead + list.items.len());
                        if let Some(old) = self.kept.replace(list) {
                            self.held -= old.size();
                        }
                        self.tell(Event::Done)?;
                        continue;
                    }
                    left -= 1;
                    next(self.say);
                    if !self.parts && left > 0 {
                        self.round(self.count);
                    }
                    if left == u8::from(p >= 31) && !o.server {
                        self.stats(from)?;
                    }
                    self.tell(Event::Done)?;
                    if left == 0 {
                        return Ok(());
                    }
                }
                NO_MORE_LISTS => {
                    self.more = false;
                    self.tell(Event::NoMore)?;
                }
                DELETED => {
                    for _ in 0..5 {
                        from.get(|r| r.varint())?;
                    }
                }
                index if index <= LIST_OF => {
                    let number = usize::try_from(i64::from(LIST_OF) - i64::from(index)).unwrap_or(usize::MAX);
                    let start = self.lists.back().or(self.kept.as_ref()).map_or(1, |last| last.end() + 1);
                    let list = self.list(from, start, Some(number))?;
                    self.tell(Event::List(list))?;
                }
                index => self.item(index, from)?,
            }
        }
    }
    /// The first files, up to number PLACE, need nothing more.
    fn round(&self, place: usize) {
        if let Some(report) = &mut *lock(self.report) {
            report.round(self.say, self.count - place, self.count, self.more);
        }
    }
    fn stats(&mut self, from: &mut In) -> Result<(), Quit> {
        let p = self.a.protocol;
        let count = if p >= 29 { 5 } else { 3 };
        let mut numbers = [0_u64; 5];
        for number in &mut numbers[..count] {
            *number = from.get(|r| if p >= 30 { r.var(3) } else { r.long() })?.try_into().unwrap_or(0);
        }
        if let Some(report) = &mut *lock(self.report) {
            let [read, written, size, made, told] = numbers;
            let to = &mut report.stats;
            (to.written, to.read, to.size) = (read, written, size);
            to.list_times = (p >= 29).then_some((made, told));
            (to.literal, to.matched) = (self.literal, self.matched);
        }
        Ok(())
    }

    /// Read a list. OF is the folder that it is of.
    fn list(&mut self, from: &mut In, start: i32, of: Option<usize>) -> Result<Arc<Files>, Quit> {
        let a = self.a;
        let role = if of.is_some() { "receiver" } else { "Receiver" };
        if let Some(number) = of {
            tell!(self.o, self.say, FLIST 2, "[{role}] receiving flist for dir {number}");
        }
        let mut files = Files::new(start, of.unwrap_or(0), if self.o.checksum { a.list_sum.size() } else { 0 });
        if let Some(number) = of {
            let Some((name, file, extra)) = self.folders.get_mut(number).and_then(Option::take) else {
                return Err(Quit::saying(2, "flist.c(2905)", format!("rsync: a list came of folder {number}, which is not there")));
            };
            self.held -= size_of::<Announced>() as u64 + name.len() as u64;
            (files.own, files.own_extra) = (Some((name, file)), extra);
        }
        let mut entry = Entry::default();
        let before = from.came();
        let error = loop {
            let reader = &mut self.reader;
            let end = from.get(|r| reader.read(r, a, start, |n| files.entry(n), &mut entry))?;
            if let Some(error) = end {
                break error;
            }
            tell!(self.o, self.say, FLIST 2, "recv_file_name({})", Shown(&entry.name));
            if let (true, Some((_, first))) = (entry.flags & flag::FIRST_LINK == 0, entry.link) {
                tell!(self.o, self.say, HLINK 1, "[{role}] #{} hard-links #{first}", files.end());
            }
            // The first name of a file is known by its place, as it was sent.
            if a.protocol >= 30 && entry.flags & flag::FIRST_LINK != 0 && entry.flags & flag::LINKED != 0 {
                entry.link = Some((0, i64::from(files.end())));
            }
            if entry.uid != 0 || entry.user.is_some() {
                self.learn(true, entry.uid, entry.user.as_deref());
            }
            if entry.gid != 0 || entry.group.is_some() {
                self.learn(false, entry.gid, entry.group.as_deref());
            }
            // What a further link to a file took from the first one was changed for this side already.
            let taken = a.protocol >= 30 && entry.flags & (flag::LINKED | flag::FIRST_LINK) == flag::LINKED
                && entry.link.is_some_and(|(_, first)| first >= i64::from(start));
            if taken && self.o.munge_links {
                entry.target = entry.target.strip_prefix(MUNGED).unwrap_or(&entry.target).into();
            }
            let lost = !self.convert(&mut entry, taken);
            let takes = self.takes(&entry, files.own.as_ref().map(|(name, _)| &name[..]))?;
            if !self.o.server && !self.o.chmod.is_empty() && !taken {
                entry.mode = self.o.chmod.of(entry.mode);
            }
            if self.o.munge_links && entry.kind() == list::LINK {
                entry.target = [MUNGED, &entry.target].concat().into();
            }
            let Some(file) = files.add(&entry) else {
                return Err(Quit::saying(22, "flist.c(2905)", "rsync: a list with more names than can be counted"));
            };
            if !takes {
                file.marks |= mark::LEFT;
            }
            if lost {
                // It keeps its place in the count.
                file.marks |= mark::DOUBLE;
            }
            self.say.count(files.items.len());
            self.has_room(files.size())?;
        };
        self.say.io_error.fetch_or(error.cast_unsigned(), Relaxed);
        if of.is_none() && !self.parts {
            self.ids(from)?;
        }
        tell!(self.o, self.say, FLIST 2, "received {} names", files.items.len());
        files.map_ids(self.o, self.parts, &mut self.users, &mut self.groups);
        self.users.tell(self.say);
        self.groups.tell(self.say);
        files.sort(a.protocol, self.o.convert.is_some());
        files.join_doubles();
        files.tell(self.o, self.say, role, |_, name| {
            let depth = if name == b"." { 0 } else { 1 + name.iter().filter(|b| **b == b'/').count() };
            depth.to_string()
        });
        tell!(self.o, self.say, FLIST 2, "recv_file_list done");
        if self.o.prune {
            let ask = Ask { side: Side::Receiver, root: b"", scope: None, dying: false, excluded: self.o.delete_excluded };
            files.prune(|name| self.o.rules.say(&ask, name, true) == Some(false));
        }
        (files.ahead, files.folders) = (self.count, self.folders.len());
        self.count += files.items.len();
        if self.parts {
            let first = self.folders.len();
            let numbers = files.numbers(first);
            self.folders.resize_with(first + numbers.len(), || None);
            for (at, number) in numbers {
                let file = &files.items[at];
                let name = files.name(file);
                self.held += size_of::<Announced>() as u64 + name.len() as u64;
                self.folders[number] = Some((name, file.clone(), files.extra(file).cloned()));
            }
        }
        if let Some(report) = &mut *lock(self.report) {
            report.stats.list_size += from.came() - before;
            files.items.iter().for_each(|file| report.stats.listed(file));
        }
        self.held += files.size();
        let files = Arc::new(files);
        self.lists.push_back(files.clone());
        Ok(files)
    }
    /// Bring the names of an entry in the character set of this side. One that cannot be is left out. Its target
    /// can be TAKEN from an entry that has it so already.
    fn convert(&self, entry: &mut Entry, taken: bool) -> bool {
        let Some(convert) = self.o.convert else { return true };
        let failed = |what: &str, why: &str| {
            self.say.io_error.fetch_or(IO_ANY, Relaxed);
            self.say.lost_names.store(true, Relaxed);
            self.say.error(format!("[Receiver] cannot convert {what} ({why})\n").as_bytes());
        };
        match convert.here(&entry.name) {
            Ok(name) => entry.name = name,
            Err(why) => {
                failed(&format!("filename: {}", convert::shown(&entry.name, self.o.server)), why);
                return false;
            }
        }
        if entry.kind() == list::LINK && self.a.protocol >= 30 && !taken {
            match convert.here(&entry.target) {
                Ok(target) => entry.target = target.into(),
                Err(why) => {
                    failed(&format!("symlink data for: \"{}\"", Shown(&crate::source::absolute(&entry.name))), why);
                    return false;
                }
            }
        }
        true
    }
    fn learn(&mut self, users: bool, id: u32, name: Option<&[u8]>) {
        let map = if users { &mut self.users } else { &mut self.groups };
        if name.is_some() {
            map.learn(id, name);
        }
    }
    /// The names of users and groups behind a list of one piece, and the error number of older protocols.
    fn ids(&mut self, from: &mut In) -> Result<(), Quit> {
        let (o, a) = (self.o, self.a);
        for users in [true, false] {
            if o.numeric || !(if users { o.owner } else { o.group } || o.acls) {
                continue;
            }
            loop {
                let (id, name) = from.get(|r| {
                    let id = if a.protocol >= 30 { r.varint()? } else { r.int()? }.cast_unsigned();
                    if id == 0 && !a.has(can::ID0) {
                        return Ok((0, None));
                    }
                    let size = usize::from(r.byte()?);
                    Ok((id, Some(r.take(size)?.to_vec())))
                })?;
                self.learn(users, id, name.as_deref().filter(|name| !name.is_empty()));
                if id == 0 {
                    break;
                }
            }
        }
        if a.protocol < 30 {
            let error = from.get(|r| r.int())?;
            self.say.io_error.fetch_or(error.cast_unsigned(), Relaxed);
        }
        Ok(())
    }
    /// Whether an entry is one that can be here. A name that leads out of the folder ends the run.
    fn takes(&self, entry: &Entry, own: Option<&[u8]>) -> Result<bool, Quit> {
        // The slash of a path from the root says nothing here.
        let (o, name) = (self.o, entry.name.strip_prefix(b"/").unwrap_or(&entry.name));
        let refuse = |what: &str| {
            Err(Quit::saying(2, "flist.c(1062)", format!("ERROR: rejecting {what} name: {} [Receiver]", Shown(name))))
        };
        let reject = |what: &str, place: &'static str| {
            Err(Quit::saying(4, place, format!("ERROR: rejecting {what} file-list name: {}", Shown(name))))
        };
        let bad = |part: &[u8]| matches!(part, b"" | b".." | b".");
        if name != b"." && name.split(|b| *b == b'/').any(bad) {
            return refuse("an unsafe file-list");
        }
        // What a folder's own list has is in this folder.
        if let Some(own) = own.filter(|own| *own != b".") {
            if name.strip_prefix(own).and_then(|rest| rest.strip_prefix(b"/")).is_none() {
                return refuse("a misplaced file-list");
            }
        }
        if let Some(asked) = self.asked.as_ref().filter(|_| !o.trust) {
            let folder = entry.is_folder();
            if !asked.has(name, folder) {
                return reject("unrequested", "flist.c(1370)");
            }
            let ask = Ask { side: Side::Sender, root: b"", scope: None, dying: false, excluded: false };
            if !o.rules.is_empty() && !o.rules.has_files() && name != b"." && !o.is_relative() && !o.rules.takes(&ask, name, folder) {
                return reject("excluded", "flist.c(1366)");
            }
        }
        Ok(!(o.safe_links && o.links && entry.kind() == list::LINK && is_unsafe(&entry.target, name)))
    }
    fn find(&self, index: i32) -> Option<(Arc<Files>, Option<usize>)> {
        self.lists.iter().chain(&self.kept).find_map(|files| {
            match i64::from(index) - i64::from(files.start) {
                -1 => Some((files.clone(), None)),
                0.. => Some((files.clone(), Some(files.place(index)?))),
                _ => None,
            }
        })
    }
    /// What this side has said of the file with INDEX. What it said ahead of that is not answered any more.
    fn wish(&mut self, index: i32) -> Option<Wish> {
        let mut passed: Vec<Wish> = {
            let mut wishes = lock(&self.wishes);
            let at = wishes.iter().position(|wish| wish.index == index)?;
            wishes.drain(..=at).collect()
        };
        let wish = passed.pop();
        if self.a.protocol >= 30 {
            for wish in passed.iter().filter(|wish| wish.flags & item::DATA != 0) {
                let _ = self.tell(Event::Lost(wish.index));
            }
        }
        wish
    }
    /// What the generator has said of the file with INDEX by now, if a batch has that file.
    fn open_wish(&mut self, index: i32) -> Result<Option<Wish>, Quit> {
        let Some(open) = &self.batch else { return Ok(None) };
        let meets = open.grows.get() && !open.wishes.contains_key(&index) && !lock(&self.wishes).iter().any(|wish| wish.index == index);
        if meets {
            let (to, dropped) = std::sync::mpsc::channel();
            self.tell(Event::Meet(to))?;
            let _ = dropped.recv();
        }
        let new = std::mem::take(&mut *lock(&self.wishes));
        let new: Vec<_> = new.into_iter().filter(|wish| wish.flags & item::DATA != 0 || wish.owes).collect();
        let links: Vec<_> = new.iter().filter_map(|wish| Some((self.link_of(wish.index)?, wish.index))).collect();
        let Some(open) = &mut self.batch else { return Ok(None) };
        open.grows.set(open.grows.get() && !meets);
        open.links.extend(links);
        open.wishes.extend(new.into_iter().map(|wish| (wish.index, wish)));
        Ok(open.wishes.remove(&index))
    }
    fn link_of(&self, index: i32) -> Option<(i64, i64)> {
        let (files, at) = self.find(index).filter(|_| self.o.hard_links)?;
        files.extra(files.items.get(at?)?)?.link
    }
    /// A batch has nothing more of the files of the first list. What was asked for and did not come is lost.
    fn miss(&mut self) -> Result<(), Quit> {
        let end = self.lists.front().map_or(i32::MAX, |list| list.end());
        while self.batch.is_some() {
            // No file has this number, so all wishes are here then.
            self.open_wish(i32::MIN)?;
            let first = self.batch.as_mut().and_then(|open| open.wishes.first_entry().filter(|first| *first.key() < end));
            let Some(wish) = first.map(|first| first.remove()) else { break };
            let name = self.find(wish.index).and_then(|(files, at)| Some(files.name(files.items.get(at?)?))).unwrap_or_default();
            self.say.failed.store(1, Relaxed);
            self.say.error(format!("(No batched update for \"{}\")\n", Shown(&name)).as_bytes());
            self.tell(if wish.owes { Event::Set(wish.index, false) } else { Event::Lost(wish.index) })?;
        }
        Ok(())
    }
    fn item(&mut self, mut index: i32, from: &mut In) -> Result<(), Quit> {
        let (o, a) = (self.o, self.a);
        let odd = move |what: &str| Quit::saying(2, "rsync.c(406)", format!("rsync: the sender speaks of file {index}, {what}"));
        let (mut files, mut at) = self.find(index).ok_or_else(|| odd("which is not there"))?;
        let batched = self.batch.is_some();
        let (mut flags, mut base, mut told, mut values) = (item::DATA, None, None, Vec::new());
        let mut wish = if batched { None } else { Some(self.wish(index).ok_or_else(|| odd("which nobody asked for"))?) };
        if a.protocol >= 29 {
            flags = from.get(|r| r.short())?;
            base = if flags & item::BASE != 0 { Some(from.get(|r| r.byte())?) } else { None };
            told = if flags & item::NAMED != 0 { Some(from.get(|r| r.string().map(<[u8]>::to_vec))?) } else { None };
            if wish.as_ref().is_some_and(|wish| (flags, base, &told) != (wish.flags, wish.base, &wish.name)) {
                return Err(odd("and not of what was asked for"));
            }
        }
        if batched && flags & (item::DATA | item::XATTR) != 0 {
            wish = self.open_wish(index)?;
            let early = wish.take_if(|wish| wish.flags & item::DATA != 0 && flags & item::DATA == 0);
            if let (Some(early), Some(open)) = (early, &mut self.batch) {
                // Only attributes come, and the data are still to come.
                open.wishes.insert(index, early);
            }
            if flags & item::DATA != 0 && wish.is_none() {
                // It can have the data under another name of the same file than the one that was asked for here.
                let other = self.link_of(index).and_then(|link| self.batch.as_mut()?.links.remove(&link));
                let place = other.and_then(|other| Some((other, self.find(other)?)));
                if let (Some((other, place)), Some(open)) = (place, &mut self.batch) {
                    wish = open.wishes.remove(&other);
                    if wish.is_some() {
                        (index, (files, at)) = (other, place);
                    }
                }
            }
        }
        let mut wish = wish.unwrap_or_default();
        let bare = told.is_some() && !a.has(can::LINK_XATTRS);
        if a.protocol >= 29 && flags & item::XATTR != 0 && o.xattrs > 0 && (o.says_all() || batched) && !bare {
            values = self.values_of(&wish, from)?;
        }
        if let (true, Some(base @ FUZZY..), Some(told)) = (batched, base, &told) {
            // Which file is like this one was chosen when the batch was written.
            let told = convert::here(o.convert, told.clone());
            let plain = !matches!(&told[..], b"" | b"." | b"..") && !told.contains(&b'/');
            let place = self.place()?;
            let own = at.map_or_else(Vec::new, |at| files.name(&files.items[at]));
            let here = place.here(&own);
            let there = match usize::from(base - FUZZY).checked_sub(1) {
                None => Some(here.into_owned()),
                Some(n) => (n < o.others.len()).then(|| place.elsewhere(n, &here)),
            };
            wish.old = there.filter(|_| plain).map(|there| crate::tree::Tree::beside(&there, &told));
            wish.base = Some(base);
        } else if batched && a.protocol >= 29 && wish.flags & flags & item::DATA != 0 {
            // It also says of which file it has blocks. What stays here from another run says nothing of that.
            let place = self.place()?;
            let own = at.map_or_else(Vec::new, |at| files.name(&files.items[at]));
            let here = place.here(&own);
            let old = match base {
                None | Some(BACKUP) => Some(here.into_owned()),
                Some(PARTIAL) => place.partial(&here),
                Some(n) => (usize::from(n) < o.others.len()).then(|| place.elsewhere(n.into(), &here)),
            };
            wish.old = old.filter(|old| place.tree.status(old).is_ok_and(|status| Look::from(status).is_file()));
            wish.base = base;
        }
        let none = Extra::default();
        let own;
        let (name, file, extra) = match (at, &files.own) {
            (Some(at), _) => {
                let file = &files.items[at];
                own = files.name(file);
                (&own[..], file, files.extra(file).unwrap_or(&none))
            }
            (None, Some((name, file))) => (&name[..], file, files.own_extra.as_ref().unwrap_or(&none)),
            (None, None) => match files.items.first() {
                Some(file) => (&b"."[..], file, files.extra(file).unwrap_or(&none)),
                None => return Err(odd("which is not there")),
            },
        };
        tell!(o, self.say, RECV 1, "recv_files({})", Shown(name));
        let skips = flags & item::DATA != 0 && wish.flags & item::DATA == 0;
        if skips {
            self.say.show(format!("(Skipping batched update for \"{}\")\n", Shown(name)).as_bytes());
        }
        let mut shown = name.to_vec();
        if file.is_folder() {
            shown.push(b'/');
        }
        let linked = flags & (item::LOCAL | item::NAMED) == item::LOCAL | item::NAMED;
        let other = convert::here(o.convert, told.unwrap_or_default());
        let mut line = Line {
            file: Some(file),
            flags,
            name: &shown,
            source: name,
            target: &extra.target,
            linked: linked.then_some(&other[..]),
            sum: b"",
            crossed: 0,
            sums: 0,
        };
        if let Some(report) = lock(self.report).as_mut().filter(|_| !skips) {
            report.before(self.say, &line);
        }
        let mut sum = Vec::new();
        let mut arrived = file.clone();
        let start = from.data();
        let came = !values.is_empty() && !o.dry;
        if came {
            self.held += values.iter().map(|(_, value)| value.len() as u64).sum::<u64>();
            self.place()?.learn(extra, values);
        }
        if flags & item::DATA != 0 && (skips || o.dry) {
            // They come from a server that sends, or from a batch.
            if batched || o.only_batch && !o.server {
                sum = self.skip(file, from)?;
            }
        } else if flags & item::DATA != 0 {
            self.stands = false;
            (sum, arrived.mode) = self.data(&mut wish, name, file, extra, from)?;
            let place = at.map_or(0, |at| files.ahead + at + 1);
            if let Some(report) = &mut *lock(self.report) {
                report.copied(self.say, name, file.size.unsigned_abs(), self.count - place, self.count, self.more);
            }
        }
        if wish.owes {
            let whole = self.set_values(name, file, extra)?;
            self.tell(Event::Set(index, whole))?;
        }
        if came {
            // The file itself has them now.
            let gone = self.place()?.unload(name, extra);
            self.held = self.held.saturating_sub(gone);
        }
        let put = if !std::mem::replace(&mut self.stands, true) {
            Put::Nowhere
        } else if o.delay && !o.dry && file.is_file() && self.is_waiting(name)? {
            Put::Waits(index)
        } else {
            Put::There
        };
        line.sum = if a.protocol >= 30 { &sum } else { b"" };
        line.file = Some(&arrived);
        line.crossed = from.data() - start;
        if let Some(report) = lock(self.report).as_mut().filter(|_| !skips) {
            report.after(self.say, &line, put);
        }
        Ok(())
    }
    /// Read the data of a file, and forget them. Gives the sum.
    fn skip(&mut self, file: &File, from: &mut In) -> Result<Vec<u8>, Quit> {
        let a = self.a;
        let wish = Wish { head: from.get(|r| Head::read(r, a))?, ..Wish::default() };
        self.pieces(from, &wish, None, None, file, false, false).map(|(sum, _)| sum)
    }
    /// The long values that were asked for of a file. All of them together have to fit.
    fn values_of(&self, wish: &Wish, from: &mut In) -> Result<Vec<(usize, Vec<u8>)>, Quit> {
        let (mut last, mut all) = (0, 0);
        let mut values = Vec::new();
        while let Some(n) = from.get(|r| r.step(last, MOST_XATTRS))? {
            let wanted = wish.values.contains(&n);
            if !wanted && self.batch.is_none() {
                return Err(Quit::saying(2, "xattrs.c(797)", format!("rsync: the sender gives value {n} of file {}, which nobody asked for", wish.index)));
            }
            let size = from.get(|r| {
                let size = r.var_count()?;
                r.at_most(size, LARGEST_VALUE, "bytes of a value")
            })?;
            last = n;
            self.has_room(all + size as u64)?;
            let value = from.get(|r| r.take(size).map(<[u8]>::to_vec))?;
            if wanted {
                all += size as u64;
                values.push((n, value));
            }
        }
        Ok(values)
    }
    /// Now all long values of the extended attributes are here for a file that needs no data. Gives whether it
    /// has all of them.
    fn set_values(&mut self, name: &[u8], file: &File, extra: &Extra) -> Result<bool, Quit> {
        let place = self.place()?;
        let here = place.here(name);
        let Ok(Some(look)) = place.look(&here) else { return Ok(false) };
        let mode = place.mode(&here, file, Some(&look));
        place.lacking = false;
        place.set(&here, file, extra, &place.near(file, &look), mode, !file.is_folder(), Some(None));
        Ok(!place.lacking)
    }
    fn is_waiting(&mut self, name: &[u8]) -> Result<bool, Quit> {
        let place = self.place()?;
        Ok(place.waiting(&place.here(name)).is_some())
    }
    fn place(&mut self) -> Result<&mut Place<'a>, Quit> {
        if self.place.is_none() {
            let place = self.places.recv().map_err(|_| Quit { code: 12, told: true, ..Quit::default() })?;
            self.place = Some(place);
        }
        self.place.as_mut().ok_or_else(Quit::default)
    }

    /// Take the data of a file, and put it in its place. Gives the sum, and the mode that it has.
    fn data(&mut self, wish: &mut Wish, name: &[u8], file: &File, extra: &Extra, from: &mut In) -> Result<(Vec<u8>, u32), Quit> {
        let (o, a) = (self.o, self.a);
        let head = from.get(|r| Head::read(r, a))?;
        let mine = std::mem::replace(&mut wish.head, head);
        let again = self.again.contains(&wish.index);
        if self.batch.is_some() {
            let old = wish.old.clone().unwrap_or_default();
            let size = self.place()?.tree.status(&old).map_or(0, |status| Look::from(status).size.unsigned_abs());
            if head.count > 0 && head.size() != size {
                // The batch is made of the blocks of another file. It is of use only if it has all of the new one.
                wish.old = None;
            }
        } else if head != mine && (head.count > 0 || mine.count > 0) {
            let text = format!("rsync: the sender counts with other blocks than those of file {}", wish.index);
            return Err(Quit::saying(2, "receiver.c(430)", text));
        }
        // A batch can be of another file, and end early. So the old one stays until the new one is whole and right.
        let direct = o.inplace && self.batch.is_none();
        let place = self.place()?;
        let here = place.here(name);
        let old = match wish.old.as_ref().filter(|_| head.count > 0) {
            // A similar file can have given way to something else since it was chosen. If its blocks are in the
            // new one, the sum says so, and the file comes again.
            Some(old) => place.tree_at(old, |entry| entry.open_read_nofollow()).inspect_err(|e| {
                if wish.base != Some(FUZZY) {
                    place.lost("open", name, e);
                }
            }).ok(),
            None => None,
        };
        if let (Some(_), Some(path)) = (&old, &wish.old) {
            tell!(o, place.say, DELTASUM 2, "recv mapped {} of size {}", Shown(path), head.size());
        }
        let look = if wish.flags & item::NEW != 0 && !direct { None } else { place.look(&here).ok().flatten() };
        // Only a file can be written where it is, or a device if the user says so. All else gives way to a new file.
        let over = o.over && look.is_some_and(|look| look.is_file() || o.write_devices && look.is_device());
        let in_place = direct && look.is_none_or(|look| look.is_file() || o.write_devices && look.is_device());
        let look = look.filter(|look| in_place || over || look.is_file());
        let like = look.filter(|look| look.is_file() || o.write_devices).or_else(|| if o.perms { None } else { place.found_elsewhere(&here) });
        let mode = place.mode(&here, file, like.as_ref());
        let made = if in_place {
            let own = look.map(|look| place.own(&here, &look)).transpose();
            own.and_then(|own| open_in_place(place, &here, own.as_ref())).map(|file| (here.to_vec(), file)).inspect_err(|e| {
                place.lost("open", &here, e);
            })
        } else {
            place.temporary(&here, |place, new| place.tree_at(new, |entry| entry.create_new(0o600))).map_err(|(new, e)| {
                place.lost("mkstemp", &new, &e);
                e
            })
        };
        // The old file may be what the batch needs for a second try, so no part takes its place.
        let gives_way = self.batch.is_none() || o.partial_dir.is_some() || look.is_none();
        // What cannot be written is read all the same, to come to what follows it.
        let size = file.size.unsigned_abs();
        let before = look.filter(|_| in_place).map_or(0, |look| look.size.unsigned_abs());
        let had = if in_place && look.is_some() { before } else if o.preallocate { size } else { 0 };
        let plain = !(in_place && look.is_some_and(|look| !look.is_file()));
        let mut target = made.ok().map(|(at, file)| (at, Target { file, at: 0, sparse: o.sparse, had, plain }));
        // Where a file grows by it, a run that ends early would leave an old one longer than it is.
        let grows = cfg!(target_os = "freebsd") && in_place;
        if let (Some((_, target)), true) = (&target, plain && o.preallocate && size > 0 && !grows) {
            reserve(&target.file, size);
        }
        let result = self.pieces(from, wish, old.as_ref(), target.as_mut().map(|(_, target)| target), file, in_place, again);
        let (sum, right) = match result {
            Ok(result) => result,
            Err(quit) => {
                let Some((temp, target)) = target else { return Err(quit) };
                let at = target.at;
                // Nothing but what was written is a part of the file.
                let cut = !plain || target.file.set_len(if in_place { at.max(before) } else { at }).is_ok();
                drop(target);
                let keeps = o.partial && !self.lacks && gives_way;
                let place = self.place()?;
                // With nothing in it, it would not even be that.
                if !(in_place || keeps && cut && at > 0 && place.keep(&temp, &here, file, extra)) {
                    place.discard(&temp);
                }
                return Err(quit);
            }
        };
        let keeps = again && o.partial && !self.lacks && gives_way;
        let place = self.place()?;
        let Some((temp, target)) = target else {
            self.tell(Event::Lost(wish.index))?;
            return Ok((sum, file.mode));
        };
        let finish = || -> io::Result<()> {
            if plain && (target.sparse || in_place || o.preallocate) {
                target.file.set_len(if right { target.at } else { target.at.max(before) })?;
            }
            if o.fsync { target.file.sync_all() } else { Ok(()) }
        };
        if let Err(e) = finish() {
            if !in_place {
                place.discard(&temp);
            }
            return Err(write_failed(place, &here, &e));
        }
        if !right {
            let kept = in_place || keeps && place.keep(&temp, &here, file, extra);
            if !kept {
                place.discard(&temp);
            }
            if over && self.is_there(&here, file, &sum)? {
                // It is a hard link to a file that got its data before.
                let place = self.place()?;
                let look = place.look(&here).ok().flatten().unwrap_or_default();
                place.lacking = false;
                place.set(&here, file, extra, &look, mode, true, Some(Some(&here)));
                let whole = !place.lacking;
                self.stands = true;
                self.tell(Event::Arrived(wish.index, whole))?;
                return Ok((sum, file.kind() | mode));
            }
            self.wrong(wish.index, name, if kept { "retained" } else { "discarded" }, again)?;
            return Ok((sum, file.kind() | mode));
        }
        let (mut made, mut at) = (target.file, &temp[..]);
        if over {
            if o.backup && !place.copy_backup(&here) {
                place.discard(&temp);
                self.tell(Event::Lost(wish.index))?;
                return Ok((sum, file.kind() | mode));
            }
            let own = look.map(|look| place.own(&here, &look)).transpose();
            let written = own.and_then(|own| write_over(place, &temp, &here, own.as_ref(), o.fsync));
            place.discard(&temp);
            (made, at) = (written.map_err(|e| crate::link::interrupted().unwrap_or_else(|| write_failed(place, &here, &e)))?, &here);
        }
        let now = made.metadata().map(Look::from).unwrap_or_default();
        place.open = Some(made);
        place.lacking = false;
        place.set(at, file, extra, &now, mode, true, Some(Some(&here)));
        // Some file systems tell only now that the data could not be written.
        if let Err(e) = place.open.take().map_or(Ok(()), close_checked) {
            if !in_place && !over {
                place.discard(&temp);
            }
            return Err(write_failed(place, &here, &e));
        }
        let whole = !place.lacking;
        let mut arrived = true;
        if !in_place && !over {
            arrived = if o.delay { place.delay(&temp, &here) } else { place.arrive(&temp, &here) };
        }
        if arrived && !o.delay && o.partial_dir.is_some() {
            place.forget_partial(&here);
        }
        self.stands = arrived;
        self.tell(if arrived { Event::Arrived(wish.index, whole) } else { Event::Lost(wish.index) })?;
        Ok((sum, file.kind() | mode))
    }
    /// Whether the file HERE has all the data of FILE, whose SUM the sender gives.
    fn is_there(&mut self, here: &[u8], file: &File, theirs: &[u8]) -> Result<bool, Quit> {
        let a = self.a;
        let place = self.place()?;
        if a.sum.size() == 0 || a.options.append || !place.look(here).ok().flatten().is_some_and(|look| look.is_file() && look.size == file.size) {
            return Ok(false);
        }
        let Ok(data) = place.tree_at(here, |entry| entry.open_read_nofollow()) else { return Ok(false) };
        let mut sum = Running::whole(a);
        while let Ok(n @ 1..) = io::Read::read(&mut &data, &mut self.bytes) {
            self.out.bulk()?;
            sum.add(&self.bytes[..n]);
        }
        Ok(sum.finish() == theirs)
    }
    /// The sum of a file was not right. It comes once more, but not AGAIN, and a batch may have it once only.
    fn wrong(&mut self, index: i32, name: &[u8], what: &str, again: bool) -> Result<(), Quit> {
        let (o, name) = (self.o, Shown(name));
        if again {
            self.say.failed.store(1, Relaxed);
            self.say.error(format!("ERROR: {name} failed verification -- update {what}.\n").as_bytes());
            return self.tell(Event::Lost(index));
        }
        if o.info[info::NAME] > 0 || o.itemize > 0 || o.out_format.is_some() {
            let then = if self.batch.is_some() { "may" } else { "will" };
            self.say.error(format!("WARNING: {name} failed verification -- update {what} ({then} try again).\n").as_bytes());
        }
        self.again.insert(index);
        self.tell(Event::Again(index))
    }
    /// Read the pieces of a file and its sum. Gives this sum, and whether it is right.
    #[allow(clippy::too_many_arguments)]
    fn pieces(
        &mut self, from: &mut In, wish: &Wish, old: Option<&std::fs::File>, mut target: Option<&mut Target>,
        file: &File, in_place: bool, again: bool,
    ) -> Result<(Vec<u8>, bool), Quit> {
        let (o, a, head) = (self.o, self.a, wish.head);
        let mut sum = Running::whole(a);
        let size = file.size.unsigned_abs();
        let mut done = 0_u64;
        let mut bad = false;
        self.lacks = false;
        let own = in_place && wish.base.is_none();
        let name = |it: &mut Self| -> Vec<u8> {
            it.find(wish.index).and_then(|(files, at)| Some(files.name(files.items.get(at?)?))).unwrap_or_default()
        };
        if o.append > 0 && !again && head.count > 0 {
            // Only what is behind the old file comes.
            let had = head.size();
            let counts = a.protocol < 30 || o.append > 1;
            if counts || !in_place {
                let mut at = 0;
                while at < had {
                    self.out.bulk()?;
                    let n = self.bytes.len().min(usize::try_from(had - at).unwrap_or(usize::MAX));
                    if old.is_none_or(|old| old.read_exact_at(&mut self.bytes[..n], at).is_err()) {
                        (bad, self.lacks) = (true, true);
                        break;
                    }
                    if counts {
                        sum.add(&self.bytes[..n]);
                    }
                    if let Some(Err(e)) = target.as_mut().filter(|_| !in_place).map(|target| target.write(&self.bytes[..n])) {
                        let name = name(self);
                        return Err(write_failed(self.place()?, &name, &e));
                    }
                    at += n as u64;
                }
            }
            if let Some(target) = target.as_mut().filter(|_| in_place) {
                if let Err(e) = target.file.seek(SeekFrom::Start(had)) {
                    let name = name(self);
                    return Err(write_failed(self.place()?, &name, &e));
                }
                target.at = had;
            }
            done = had;
        }
        let packed = a.squeeze != Squeeze::None;
        self.unpacker.start()?;
        let mut last = 0_usize;
        loop {
            // Bytes, or blocks from the first on.
            let mut plain = 0_usize;
            let mut blocks = None;
            if packed {
                let first = from.get(|r| r.byte())?;
                let low = usize::from(first & 0x3f);
                let mut plain = Plain { sum: &mut sum, target: target.as_deref_mut(), size: 0, failed: None };
                let result = if (0x40..=0x7f).contains(&first) {
                    let bytes = from.get(|r| {
                        let n = low << 8 | usize::from(r.byte()?);
                        r.take(n).map(<[u8]>::to_vec)
                    })?;
                    self.unpacker.bytes(&bytes, &mut plain)
                } else {
                    self.unpacker.pause(&mut plain)
                };
                let Plain { size, failed, .. } = plain;
                if let Some(e) = failed {
                    let name = name(self);
                    return Err(write_failed(self.place()?, &name, &e));
                }
                result?;
                done += size;
                self.literal += size;
                match first {
                    0 => break,
                    0x40..=0x7f => {}
                    0x80.. | 0x20 | 0x21 => {
                        let block = if first < 0x80 { from.get(|r| r.count())? } else { last + low };
                        let more = if first >= 0xc0 || first == 0x21 { usize::from(from.get(|r| r.short())?) } else { 0 };
                        last = block + more;
                        blocks = Some((block, more + 1));
                    }
                    _ => return Err(from.get(|r| r.fault::<()>(format!("a piece that begins with {first:02x}"))).err().unwrap_or_default()),
                }
            } else {
                match from.get(|r| r.int())? {
                    0 => break,
                    n => match usize::try_from(n) {
                        Ok(n) => plain = n,
                        Err(_) => blocks = Some((usize::try_from(!n).unwrap_or(usize::MAX), 1)),
                    },
                }
            }
            if !o.server && (plain > 0 || blocks.is_some() || packed && done > 0) {
                if let Some(report) = &mut *lock(self.report) {
                    report.progress(self.say, done, size);
                }
            }
            if plain > 0 {
                tell!(o, self.say, DELTASUM 3, "data recv {plain} at {done}");
            }
            while plain > 0 {
                let mut failed = None;
                let n = from.get(|r| {
                    let bytes = r.piece(plain)?;
                    sum.add(bytes);
                    if let Some(target) = &mut target {
                        failed = target.write(bytes).err();
                    }
                    Ok(bytes.len())
                })?;
                if let Some(e) = failed {
                    let name = name(self);
                    return Err(write_failed(self.place()?, &name, &e));
                }
                plain -= n;
                done += n as u64;
                self.literal += n as u64;
            }
            if let Some((first, count)) = blocks {
                if first.checked_add(count).is_none_or(|end| end > head.count) {
                    let text = format!("rsync: the sender names block {first} and {} more, of {}", count - 1, head.count);
                    return Err(Quit::saying(12, "receiver.c(430)", text));
                }
                let Some(old) = old else {
                    // Whatever is there, the file is not right.
                    (bad, self.lacks) = (true, true);
                    let size = head.block as u64 * (count as u64 - 1) + head.length(first + count - 1) as u64;
                    self.unpacker.learn(&[0; 1 << 15][..size.min(1 << 15) as usize])?;
                    if let Some(Err(e)) = target.as_mut().map(|target| target.skip(size)) {
                        let name = name(self);
                        return Err(write_failed(self.place()?, &name, &e));
                    }
                    self.matched = self.matched.saturating_add(size);
                    done = done.saturating_add(size);
                    continue;
                };
                for n in first..first + count {
                    let size = head.length(n);
                    let at = n as u64 * head.block as u64;
                    tell!(o, self.say, DELTASUM 3, "chunk[{n}] of size {size} at {at} offset={done}");
                    self.bytes.resize(self.bytes.len().max(size), 0);
                    let bytes = &mut self.bytes[..size];
                    let there = old.read_exact_at(bytes, at).is_ok();
                    if !there {
                        // The sum will not be right then, and the file comes again.
                        bytes.fill(0);
                        (bad, self.lacks) = (true, true);
                    }
                    sum.add(bytes);
                    self.unpacker.learn(bytes)?;
                    if let Some(target) = &mut target {
                        // What is there already needs no writing, and what is not is no part of the file.
                        let result = if own && target.at == at || in_place && !there { target.skip(size as u64) } else { target.write(bytes) };
                        if let Err(e) = result {
                            let name = name(self);
                            return Err(write_failed(self.place()?, &name, &e));
                        }
                    }
                    self.matched += size as u64;
                    done += size as u64;
                }
            }
        }
        let theirs = from.get(|r| r.take(a.sum.size()).map(<[u8]>::to_vec))?;
        tell!(o, self.say, DELTASUM 2, "got file_sum");
        let mine = sum.finish();
        // Without a checksum this is still the word of the sender that it has read the whole file.
        let right = mine == theirs && !bad;
        Ok((theirs, right))
    }
}
/// Takes the plain bytes of what was packed.
struct Plain<'t> {
    sum: &'t mut Running,
    target: Option<&'t mut Target>,
    size: u64,
    /// The error of the file, and not of the packed data.
    failed: Option<io::Error>,
}
impl Write for Plain<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.sum.add(bytes);
        self.size += bytes.len() as u64;
        if let Some(e) = self.target.as_mut().and_then(|target| target.write(bytes).err()) {
            self.failed = Some(e);
            return Err(io::ErrorKind::WriteZero.into());
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
/// Bring the whole new file TEMP into the old one, which stays the same file.
fn write_over(place: &mut Place<'_>, temp: &[u8], name: &[u8], look: Option<&Look>, sync: bool) -> io::Result<std::fs::File> {
    let from = place.tree_at(temp, |entry| entry.open_read_nofollow())?;
    let mut to = open_in_place(place, name, look)?;
    crate::link::copy(&from, &mut to)?;
    if look.is_some_and(Look::is_file) {
        let size = to.stream_position()?;
        to.set_len(size)?;
    }
    if sync {
        to.sync_all()?;
    }
    Ok(to)
}
fn open_in_place(place: &mut Place<'_>, name: &[u8], look: Option<&Look>) -> io::Result<std::fs::File> {
    match look {
        Some(look) if look.is_file() || place.o.write_devices => {
            place.tree_at(name, |entry| entry.open_write_nofollow()).or_else(|e| {
                // The owner of a file can write it whatever its mode says.
                if e.kind() != io::ErrorKind::PermissionDenied {
                    return Err(e);
                }
                let mode = look.mode & 0o7777;
                place.tree_at(name, |entry| bu_sys::Found::named(entry)?.set_mode(mode | 0o200))?;
                place.tree_at(name, |entry| entry.open_write_nofollow())
            })
        }
        Some(_) => Err(io::ErrorKind::AlreadyExists.into()),
        None => place.tree_at(name, |entry| entry.create_new(0o600)),
    }
}
fn write_failed(place: &Place<'_>, name: &[u8], e: &io::Error) -> Quit {
    let (reason, number) = (bu_sys::errno::reason(e), e.raw_os_error().unwrap_or(0));
    let full = place.tree.full(name);
    let text = format!("rsync: [receiver] write failed on {}: {reason} ({number})", Full(&full));
    Quit::saying(11, "receiver.c(384)", text).of("receiver")
}
/// Make a hole in a file, if the system can do that.
fn punch(file: &std::fs::File, at: u64, size: u64) -> bool {
    #[cfg(target_os = "linux")]
    return bu_sys::fallocate(file, 3, at, size).is_ok();
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (file, at, size);
        false
    }
}
/// Have the room for a file ahead of its data, if the system can do that. On Linux the file does not grow by it.
fn reserve(file: &std::fs::File, size: u64) {
    #[cfg(target_os = "linux")]
    let _ = bu_sys::fallocate(file, 1, 0, size);
    #[cfg(target_os = "freebsd")]
    let _ = bu_sys::reserve(file, 0, size);
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    let _ = (file, size);
}
