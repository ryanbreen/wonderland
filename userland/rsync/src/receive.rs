//! The part of the receiver that reads: lists, what the sender says of each file, and the data of files.
//! It never writes to the sender, so that this one can always go on.
use crate::{
    convert,
    attrs::Look,
    files::{mark, Extra, File, Files},
    ids::Map,
    info,
    link::{lock, In, Out},
    options::Options,
    pack::Unpacker,
    place::Place,
    report::{item, Line, Report},
    rules::{Ask, Side},
    say::{IO_ANY, Quit, Say, Shown},
    source::{is_unsafe, MUNGED},
    tree::Tree,
};
use bu_rsync::{
    attrs::SHORT_VALUE,
    data::Head,
    list::{self, flag, Entry, Lists},
    plan::{can, Agreed, Squeeze},
    sums::Running,
    wire::{Indexes, Source as _, DELETED, DONE, LIST_OF, NO_MORE_LISTS},
};
use std::{
    collections::{HashSet, VecDeque},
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
    /// The file is in its place, or it will not come at all.
    Arrived(i32),
    Lost(i32),
    /// Its data was not right.
    Again(i32),
    Done,
    End(Result<(), Quit>),
    Many(Vec<Event>),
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
        if !matches!(event, Event::Arrived(_) | Event::Lost(_)) {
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
    pub asked: Option<Vec<Vec<u8>>>,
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
    matched: u64,
    literal: u64,
    bytes: Vec<u8>,
}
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
}
impl Target {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        if !self.sparse {
            self.at += bytes.len() as u64;
            return self.file.write_all(bytes);
        }
        const HOLE: usize = 1024;
        let is_hole = |part: &[u8]| part.iter().all(|b| *b == 0);
        for run in bytes.chunks(HOLE) {
            if is_hole(run) && (self.at >= self.had || punch(&self.file, self.at, run.len() as u64)) {
                self.file.seek(SeekFrom::Current(run.len() as i64))?;
            } else {
                self.file.write_all(run)?;
            }
            self.at += run.len() as u64;
        }
        Ok(())
    }
    fn skip(&mut self, n: usize) -> io::Result<()> {
        self.at += n as u64;
        self.file.seek(SeekFrom::Current(n as i64)).map(drop)
    }
}
/// What the sender says of a file.
struct Item {
    index: i32,
    flags: u16,
    base: u8,
    name: Vec<u8>,
    values: Vec<(usize, Vec<u8>)>,
}

impl<'a> Receiver<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        o: &'a Options, a: &'a Agreed, out: &'a Out, say: &'a Say, report: &'a Mutex<Option<Report>>, tell: Sender<Event>,
        places: Queue<Place<'a>>, asked: Option<Vec<Vec<u8>>>,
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
            place: None,
            lists: VecDeque::new(),
            kept: None,
            reader: Lists::new(),
            got: Indexes::new(a.protocol),
            users: Map::new(o, true, say)?,
            groups: Map::new(o, false, say)?,
            unpacker: Unpacker::new(a),
            folders: Vec::new(),
            parts: a.has(can::PARTS) && a.options.recursive,
            count: 0,
            more: true,
            again: HashSet::new(),
            matched: 0,
            literal: 0,
            bytes: vec![0; 1 << 17],
        })
    }
    fn tell(&self, event: Event) -> Result<(), Quit> {
        self.tell.tell(event)
    }
    pub fn run(mut self, mut from: In) -> In {
        from.lost = Some(self.tell.clone());
        let result = self.read(&mut from);
        from.lost = None;
        let _ = self.tell(Event::End(result));
        from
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
                    if let Some(list) = self.lists.pop_front() {
                        self.round(list.ahead + list.items.len());
                        self.kept = Some(list);
                        self.tell(Event::Done)?;
                        continue;
                    }
                    left -= 1;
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
                    let number = (LIST_OF - index) as usize;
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
            *number = from.get(|r| if p >= 30 { r.var(3) } else { r.long() })?.max(0) as u64;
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
        let mut files = Files::new(start, of.unwrap_or(0), if self.o.checksum { a.list_sum.size() } else { 0 });
        if let Some(number) = of {
            let Some((name, file, extra)) = self.folders.get_mut(number).and_then(Option::take) else {
                return Err(Quit::saying(2, "flist.c(2905)", format!("rsync: a list came of folder {number}, which is not there")));
            };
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
            // The first name of a file is known by its place, as it was sent.
            if a.protocol >= 30 && entry.flags & flag::FIRST_LINK != 0 && entry.flags & flag::LINKED != 0 {
                entry.link = Some((0, i64::from(start) + files.items.len() as i64));
            }
            if entry.uid != 0 || entry.user.is_some() {
                self.learn(true, entry.uid, entry.user.as_deref());
            }
            if entry.gid != 0 || entry.group.is_some() {
                self.learn(false, entry.gid, entry.group.as_deref());
            }
            let lost = !self.convert(&mut entry);
            let takes = self.takes(&entry, files.own.as_ref().map(|(name, _)| &name[..]))?;
            if !self.o.server && !self.o.chmod.is_empty() {
                entry.mode = self.o.chmod.of(entry.mode);
            }
            if self.o.munge_links && entry.kind() == list::LINK {
                entry.target.splice(..0, MUNGED.iter().copied());
            }
            let file = files.add(&entry);
            if !takes {
                file.marks |= mark::LEFT;
            }
            if lost {
                // It keeps its place in the count.
                file.marks |= mark::DOUBLE;
            }
            self.say.count(files.items.len());
        };
        self.say.io_error.fetch_or(error as u32, Relaxed);
        if of.is_none() && !self.parts {
            self.ids(from)?;
        }
        files.map_ids(self.o, self.parts, &mut self.users, &mut self.groups);
        files.sort(a.protocol, self.o.convert.is_some());
        files.join_doubles();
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
                self.folders[number] = Some((files.name(file), file.clone(), files.extra(file).cloned()));
            }
        }
        if let Some(report) = &mut *lock(self.report) {
            report.stats.list_size += from.came() - before;
            files.items.iter().for_each(|file| report.stats.listed(file));
        }
        let files = Arc::new(files);
        self.lists.push_back(files.clone());
        Ok(files)
    }
    /// Bring the names of an entry in the character set of this side. One that cannot be is left out.
    fn convert(&self, entry: &mut Entry) -> bool {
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
        if entry.kind() == list::LINK && self.a.protocol >= 30 {
            match convert.here(&entry.target) {
                Ok(target) => entry.target = target,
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
                    let id = if a.protocol >= 30 { r.varint()? } else { r.int()? } as u32;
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
            self.say.io_error.fetch_or(error as u32, Relaxed);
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
            if !self.was_asked(asked, name) {
                return reject("unrequested", "flist.c(1370)");
            }
            let folder = entry.is_folder();
            let ask = Ask { side: Side::Sender, root: b"", scope: None, dying: false, excluded: false };
            if !o.rules.is_empty() && !o.rules.has_files() && name != b"." && !o.is_relative() && !o.rules.takes(&ask, name, folder) {
                return reject("excluded", "flist.c(1366)");
            }
        }
        Ok(!(o.safe_links && o.links && entry.kind() == list::LINK && is_unsafe(&entry.target, name)))
    }
    /// Whether NAME is one of those that the user ASKED for, or in one of them.
    fn was_asked(&self, asked: &[Vec<u8>], name: &[u8]) -> bool {
        let relative = self.o.is_relative();
        asked.iter().any(|path| {
            let path = match path.windows(3).position(|three| three == b"/./") {
                Some(at) if relative => &path[at + 3..],
                _ if relative && name == b"." && path.starts_with(b"./") => return true,
                _ => &path[..],
            };
            let mut parts: Vec<&[u8]> = path.split(|b| *b == b'/').collect();
            let contents = matches!(parts.last(), Some(&b"" | &b"." | &b".."));
            if !relative {
                if contents {
                    return true;
                }
                parts.drain(..parts.len() - 1);
            }
            parts.retain(|part| !matches!(*part, b"" | b"."));
            let fits = |(wanted, part): (&&[u8], &[u8])| *wanted == part || crate::rules::matches(wanted, part);
            parts.is_empty() || std::iter::zip(&parts, name.split(|b| *b == b'/')).all(fits)
        })
    }

    fn find(&self, index: i32) -> Option<(Arc<Files>, Option<usize>)> {
        self.lists.iter().chain(&self.kept).find_map(|files| {
            let at = index - files.start;
            match at {
                -1 => Some((files.clone(), None)),
                0.. => Some((files.clone(), Some(files.place(index)?))),
                _ => None,
            }
        })
    }
    fn item(&mut self, index: i32, from: &mut In) -> Result<(), Quit> {
        let (o, a) = (self.o, self.a);
        let mut item = Item { index, flags: item::DATA, base: 0, name: Vec::new(), values: Vec::new() };
        if a.protocol >= 29 {
            item = from.get(|r| {
                item.flags = r.short()?;
                if item.flags & item::BASE != 0 {
                    item.base = r.byte()?;
                }
                if item.flags & item::NAMED != 0 {
                    item.name = r.string()?.to_vec();
                }
                let bare = item.flags & item::NAMED != 0 && !a.has(can::LINK_XATTRS);
                if item.flags & item::XATTR != 0 && o.xattrs > 0 && !o.dry && !bare {
                    let mut last = 0_usize;
                    loop {
                        match r.var_count()? {
                            0 => break,
                            step => last += step,
                        }
                        let size = r.var_count()?;
                        item.values.push((last, r.take(size)?.to_vec()));
                    }
                }
                Ok(item)
            })?;
            item.name = convert::here(o.convert, item.name);
            // What is like a file is in the same folder.
            if item.flags & item::BASE != 0 && item.base >= FUZZY && (item.name.contains(&b'/') || item.name == b"..") {
                return Err(Quit::saying(2, "rsync.c(406)", format!("rsync: the sender names a file in another folder: {}", Shown(&item.name))));
            }
        }
        let Some((files, at)) = self.find(index) else {
            return Err(Quit::saying(2, "rsync.c(406)", format!("rsync: the sender speaks of file {index}, which is not there")));
        };
        let none = Extra::default();
        let own;
        let (name, file, extra) = match (at, &files.own) {
            (Some(at), _) => {
                let file = &files.items[at];
                own = files.name(file);
                (&own[..], file, files.extra(file).unwrap_or(&none))
            }
            (None, Some((name, file))) => (&name[..], file, files.own_extra.as_ref().unwrap_or(&none)),
            (None, None) => (&b"."[..], &files.items[0], files.extra(&files.items[0]).unwrap_or(&none)),
        };
        let mut shown = name.to_vec();
        if file.is_folder() {
            shown.push(b'/');
        }
        let linked = item.flags & (item::LOCAL | item::NAMED) == item::LOCAL | item::NAMED;
        let mut line = Line {
            file: Some(file),
            flags: item.flags,
            name: &shown,
            source: name,
            target: &extra.target,
            linked: linked.then_some(&item.name[..]),
            sum: b"",
            crossed: 0,
            sums: 0,
        };
        if let Some(report) = &mut *lock(self.report) {
            report.before(self.say, &line);
        }
        let mut sum = Vec::new();
        let mut arrived = file.clone();
        let start = from.data();
        if !item.values.is_empty() {
            self.place()?.learn(extra, std::mem::take(&mut item.values));
        }
        if item.flags & item::DATA != 0 && !o.dry {
            (sum, arrived.mode) = self.data(&item, name, file, extra, from)?;
            let place = at.map_or(0, |at| files.ahead + at + 1);
            if let Some(report) = &mut *lock(self.report) {
                report.copied(self.say, name, file.size.max(0) as u64, self.count - place, self.count, self.more);
            }
        } else if !linked && item.flags & item::XATTR != 0 && o.xattrs > 0 && !o.dry && extra.attrs.xattrs.iter().any(|one| one.size > SHORT_VALUE) {
            self.values(name, file, extra)?;
        }
        line.sum = if a.protocol >= 30 { &sum } else { b"" };
        line.file = Some(&arrived);
        line.crossed = from.data() - start;
        if let Some(report) = &mut *lock(self.report) {
            report.after(self.say, &line);
        }
        Ok(())
    }
    /// Now all long values of the extended attributes are here for a file that needs no data.
    fn values(&mut self, name: &[u8], file: &File, extra: &Extra) -> Result<(), Quit> {
        let place = self.place()?;
        let here = place.here(name);
        if let Ok(Some(look)) = place.look(&here) {
            let mode = place.mode(&here, file, Some(&look));
            place.set(&here, file, extra, &place.near(file, &look), mode, !file.is_folder(), Some(None));
        }
        Ok(())
    }
    fn place(&mut self) -> Result<&mut Place<'a>, Quit> {
        if self.place.is_none() {
            let place = self.places.recv().map_err(|_| Quit { code: 12, told: true, ..Quit::default() })?;
            self.place = Some(place);
        }
        self.place.as_mut().ok_or_else(Quit::default)
    }

    /// Where the old file is that the sender counted with.
    fn old(&mut self, item: &Item, name: &[u8]) -> io::Result<std::fs::File> {
        let (o, old_protocol) = (self.o, self.a.protocol < 29);
        let place = self.place().map_err(|_| io::ErrorKind::NotFound)?;
        let here = place.here(name);
        let (dir, _) = Tree::split(&here);
        let old = match item.base {
            PARTIAL => place.partial(&here).unwrap_or(here),
            BACKUP => place.backup_name(&here),
            FUZZY => Tree::join(dir, &item.name),
            n if item.flags & item::BASE != 0 => {
                if n > FUZZY {
                    place.elsewhere((n - FUZZY - 1).into(), &Tree::join(dir, &item.name))
                } else {
                    place.elsewhere(n.into(), &here)
                }
            }
            // Below 29 nothing says which one it is.
            _ if old_protocol => {
                let partial = place.partial(&here).filter(|name| place.look(name).is_ok_and(|look| look.is_some()));
                match partial {
                    Some(partial) => partial,
                    None if o.others.is_empty() || place.look(&here).is_ok_and(|look| look.is_some()) => here,
                    None => place.elsewhere(0, &here),
                }
            }
            _ => here,
        };
        place.tree_at(&old, |entry| entry.open_read_nofollow())
    }

    /// Take the data of a file, and put it in its place. Gives the sum, and the mode that it has.
    fn data(&mut self, item: &Item, name: &[u8], file: &File, extra: &Extra, from: &mut In) -> Result<(Vec<u8>, u32), Quit> {
        let o = self.o;
        let head = from.get(Head::read)?;
        let again = self.again.contains(&item.index);
        let in_place = o.inplace;
        let old = if head.count > 0 { self.old(item, name) } else { Err(io::ErrorKind::NotFound.into()) };
        let old = match old {
            Ok(old) => Some(old),
            Err(e) => {
                // A similar file can have given way to something else since it was chosen. If its blocks are in the
                // new one, the sum says so, and the file comes again.
                if head.count > 0 && item.base != FUZZY {
                    let place = self.place()?;
                    place.lost("open", name, &e);
                }
                None
            }
        };
        let place = self.place()?;
        let here = place.here(name);
        let look = if item.flags & item::NEW != 0 && !in_place { None } else { place.look(&here).ok().flatten() };
        let look = look.filter(|look| in_place || look.is_file());
        let like = look.filter(|look| look.is_file() || o.write_devices).or_else(|| if o.perms { None } else { place.found_elsewhere(&here) });
        let mode = place.mode(&here, file, like.as_ref());
        let made = if in_place {
            open_in_place(place, &here, look.as_ref()).map(|file| (here.clone(), file)).inspect_err(|e| {
                place.lost("open", &here, e);
            })
        } else {
            place.temporary(&here, |place, new| place.tree_at(new, |entry| entry.create_new(0o600))).map_err(|(new, e)| {
                place.lost("mkstemp", &new, &e);
                e
            })
        };
        // What cannot be written is read all the same, to come to what follows it.
        let had = match look.filter(|_| in_place) {
            Some(look) => look.size.max(0) as u64,
            None if o.preallocate => file.size.max(0) as u64,
            None => 0,
        };
        let mut target = made.ok().map(|(at, file)| (at, Target { file, at: 0, sparse: o.sparse, had }));
        if let (Some((_, target)), true) = (&target, o.preallocate && file.size > 0) {
            reserve(&target.file, file.size.max(0) as u64);
        }
        let result = self.pieces(from, item, &head, old.as_ref(), target.as_mut().map(|(_, target)| target), file, in_place, again);
        let (sum, right) = match result {
            Ok(result) => result,
            Err(quit) => {
                if let Some((temp, target)) = target.filter(|_| !in_place) {
                    drop(target);
                    let place = self.place()?;
                    if !(o.partial && place.keep(&temp, &here, file, extra)) {
                        let _ = place.tree_at(&temp, |entry| entry.remove(false));
                    }
                }
                return Err(quit);
            }
        };
        let place = self.place()?;
        let Some((temp, mut target)) = target else {
            self.tell(Event::Lost(item.index))?;
            return Ok((sum, file.mode));
        };
        let finish = |target: &mut Target| -> io::Result<()> {
            if target.sparse || in_place || o.preallocate {
                target.file.set_len(target.at)?;
            }
            if o.fsync { target.file.sync_all() } else { Ok(()) }
        };
        if let Err(e) = finish(&mut target) {
            return Err(write_failed(place, &here, &e));
        }
        if !right {
            let name = Shown(name);
            if !in_place {
                let kept = again && o.partial && place.keep(&temp, &here, file, extra);
                if !kept {
                    let _ = place.tree_at(&temp, |entry| entry.remove(false));
                }
            }
            let what = if in_place || again && o.partial { "retained" } else { "discarded" };
            if again {
                self.say.failed.store(1, Relaxed);
                self.say.error(format!("ERROR: {name} failed verification -- update {what}.\n").as_bytes());
                self.tell(Event::Lost(item.index))?;
            } else {
                if o.info[info::NAME] > 0 || o.itemize > 0 || o.out_format.is_some() {
                    self.say.error(format!("WARNING: {name} failed verification -- update {what} (will try again).\n").as_bytes());
                }
                self.again.insert(item.index);
                self.tell(Event::Again(item.index))?;
            }
            return Ok((sum, file.kind() | mode));
        }
        let now = target.file.metadata().map(Look::from).unwrap_or_default();
        place.open = Some(target.file);
        place.set(&temp, file, extra, &now, mode, true, Some(Some(&here)));
        place.open = None;
        let mut arrived = true;
        if !in_place {
            arrived = if o.delay { place.delay(&temp, &here) } else { place.arrive(&temp, &here) };
        }
        if arrived && !o.delay && (item.flags & item::BASE != 0 && item.base == PARTIAL || o.partial_dir.is_some()) {
            place.forget_partial(&here);
        }
        self.tell(if arrived { Event::Arrived(item.index) } else { Event::Lost(item.index) })?;
        Ok((sum, file.kind() | mode))
    }
    /// Read the pieces of a file and its sum. Gives this sum, and whether it is right.
    #[allow(clippy::too_many_arguments)]
    fn pieces(
        &mut self, from: &mut In, item: &Item, head: &Head, old: Option<&std::fs::File>, mut target: Option<&mut Target>,
        file: &File, in_place: bool, again: bool,
    ) -> Result<(Vec<u8>, bool), Quit> {
        let (o, a) = (self.o, self.a);
        let mut sum = Running::whole(a);
        let size = file.size.max(0) as u64;
        let mut done = 0_u64;
        let mut bad = head.count > 0 && old.is_none();
        let own = in_place && item.flags & item::BASE == 0;
        let name = |it: &mut Self| -> Vec<u8> {
            it.find(item.index).and_then(|(files, at)| Some(files.name(files.items.get(at?)?))).unwrap_or_default()
        };
        if o.append > 0 && !again && head.count > 0 {
            // Only what is behind the old file comes.
            let had = head.block as u64 * (head.count as u64 - 1) + head.length(head.count - 1) as u64;
            if a.protocol < 30 || o.append > 1 {
                let mut at = 0;
                while let Some(old) = old.filter(|_| at < had) {
                    let n = self.bytes.len().min((had - at) as usize);
                    if old.read_exact_at(&mut self.bytes[..n], at).is_err() {
                        bad = true;
                        break;
                    }
                    sum.add(&self.bytes[..n]);
                    at += n as u64;
                }
            }
            if let Some(target) = &mut target {
                let to = target.file.seek(SeekFrom::Start(had));
                target.at = had;
                bad |= to.is_err();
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
                if !(0x40..=0x7f).contains(&first) {
                    let held = self.unpacker.pause()?;
                    if !held.is_empty() {
                        sum.add(held);
                        done += held.len() as u64;
                        self.literal += held.len() as u64;
                        if let Some(target) = &mut target {
                            if let Err(e) = target.write(held) {
                                let name = name(self);
                                return Err(write_failed(self.place()?, &name, &e));
                            }
                        }
                    }
                }
                match first {
                    0 => break,
                    0x40..=0x7f => {
                        let bytes = from.get(|r| {
                            let n = low << 8 | usize::from(r.byte()?);
                            r.take(n).map(<[u8]>::to_vec)
                        })?;
                        let bytes = self.unpacker.bytes(&bytes)?;
                        sum.add(bytes);
                        done += bytes.len() as u64;
                        self.literal += bytes.len() as u64;
                        if let Some(target) = &mut target {
                            if let Err(e) = target.write(bytes) {
                                let name = name(self);
                                return Err(write_failed(self.place()?, &name, &e));
                            }
                        }
                    }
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
                    n if n > 0 => plain = n as usize,
                    n => blocks = Some((!n as usize, 1)),
                }
            }
            if !o.server && (plain > 0 || blocks.is_some() || packed && done > 0) {
                if let Some(report) = &mut *lock(self.report) {
                    report.progress(self.say, done, size);
                }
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
                if first + count > head.count {
                    let text = format!("rsync: the sender names block {first} and {} more, of {}", count - 1, head.count);
                    return Err(Quit::saying(12, "receiver.c(430)", text));
                }
                for n in first..first + count {
                    let size = head.length(n);
                    let at = n as u64 * head.block as u64;
                    self.bytes.resize(self.bytes.len().max(size), 0);
                    let bytes = &mut self.bytes[..size];
                    match old.map(|old| old.read_exact_at(bytes, at)) {
                        Some(Ok(())) => {}
                        // The sum will not be right then, and the file comes again.
                        _ => {
                            bytes.fill(0);
                            bad = true;
                        }
                    }
                    sum.add(bytes);
                    self.unpacker.learn(bytes)?;
                    if let Some(target) = &mut target {
                        // What is there already needs no writing.
                        let result = if own && target.at == at { target.skip(size) } else { target.write(bytes) };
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
        let mine = sum.finish();
        let right = matches!(a.sum, bu_rsync::plan::Sum::None) || mine == theirs;
        Ok((theirs, right && !bad))
    }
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
        Some(_) => {
            place.tree_at(name, |entry| entry.remove(false))?;
            place.tree_at(name, |entry| entry.create_new(0o600))
        }
        None => place.tree_at(name, |entry| entry.create_new(0o600)),
    }
}
fn write_failed(place: &Place<'_>, name: &[u8], e: &io::Error) -> Quit {
    let (reason, number) = (bu_sys::errno::reason(e), e.raw_os_error().unwrap_or(0));
    let full = place.tree.full(name);
    let text = format!("rsync: [receiver] write failed on \"{}\": {reason} ({number})", Shown(&full));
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
/// Have the room for a file ahead of its data, if the system can do that.
fn reserve(file: &std::fs::File, size: u64) {
    #[cfg(target_os = "linux")]
    let _ = bu_sys::fallocate(file, 0, 0, size);
    #[cfg(target_os = "freebsd")]
    let _ = bu_sys::reserve(file, 0, size);
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    let _ = (file, size);
}
