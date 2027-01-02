//! The part of the receiver that goes through the lists, compares them with what is there, makes folders and
//! links, and asks the sender for files. It alone sends to the sender.
use crate::{
    debug::{self, tell},
    attrs::Look,
    convert,
    files::{mark, Extra, File, Files},
    info,
    link::{lock, In, Out, Stop},
    options::{Delete, Options, Other},
    asked::Asked,
    place::{self, Place},
    receive::{Event, Receiver, Wish, Wishes, BACKUP, FUZZY, PARTIAL},
    report::{item, Kinds, Line, Put, Report},
    say::{Quit, Say, Shown, IO_ANY},
    similar::Names,
    tree::Tree,
    source::content_sum,
};
use bu_rsync::{
    data::Head,
    frame::kind,
    list,
    plan::{can, Agreed},
    sums::{self, Strong},
    wire::{number, Indexes, DELETED, DONE},
};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    io::{self, Read},
    sync::{
        atomic::Ordering::Relaxed,
        mpsc::{Receiver as Queue, RecvTimeoutError, TryRecvError},
        Arc, Mutex,
    },
    time::Duration,
};

pub const ROLE: &str = "generator";
const STEP: Duration = Duration::from_millis(250);

/// A list whose files are not all there yet.
struct Work {
    files: Arc<Files>,
    /// The files that the sender was asked for, and the links that wait for one of them.
    open: usize,
}
/// A folder that gets its times and its mode when all is in it.
struct Folder {
    name: Vec<u8>,
    file: File,
    extra: Extra,
    flags: u16,
    /// It was made by this run.
    made: bool,
    /// Something is there, or was made.
    there: bool,
}
/// What one of the folders of --compare-dest and the like has under a name.
struct Found {
    n: usize,
    path: Vec<u8>,
    look: Look,
    /// How its attributes differ.
    flags: u16,
    /// The content is right too.
    same: bool,
}
impl Found {
    fn is_exact(&self) -> bool {
        self.same && self.flags & item::CHANGE & !item::ATIME == 0
    }
}
/// The names of one file.
#[derive(Default)]
struct Group {
    /// How many names are still to come in the lists that are here.
    left: usize,
    /// The sender was asked for one of them.
    asked: bool,
    /// The index and the name of the one that is right.
    done: Option<(i32, Vec<u8>)>,
    waiting: Vec<i32>,
}
/// What there is for the sender to count with.
struct Old {
    file: std::fs::File,
    path: Vec<u8>,
    size: u64,
    base: Option<u8>,
    name: Vec<u8>,
}

pub struct Generator<'a> {
    pub o: &'a Options,
    pub a: &'a Agreed,
    pub out: &'a Out,
    pub say: &'a Say,
    pub report: &'a Mutex<Option<Report>>,
    pub place: Place<'a>,
    stop: &'a Stop,
    events: Queue<Event>,
    sent: Indexes,
    parts: bool,
    lists: VecDeque<Work>,
    /// The only list, if it came in one piece.
    pub whole: Option<Arc<Files>>,
    /// Lists that came and were not looked at yet.
    fresh: VecDeque<Arc<Files>>,
    no_more: bool,
    ended: Option<Result<(), Quit>>,
    dones: usize,
    told: usize,
    /// The reader waits until all that it has told is looked at. It goes on when this is dropped.
    meets: Vec<std::sync::mpsc::Sender<()>>,
    folders: BTreeMap<usize, Folder>,
    links: HashMap<(i64, i64), Group>,
    /// The index of each member's group.
    again: Vec<i32>,
    /// What was asked for and did not come yet.
    asked: HashSet<i32>,
    /// All that was said to the sender, for what comes back.
    wishes: Wishes,
    /// Files whose long values of extended attributes are on the way, and the names whose sources can go after that.
    owed: HashMap<i32, Vec<(i32, Vec<u8>)>>,
    /// Files that did not get all that was asked for. Their sources stay, and those of their other names.
    lacking: HashSet<i32>,
    /// Folders that could not be made.
    closed: HashSet<Vec<u8>>,
    /// Folders in whose place a link leads away, in a run that only says what it would do.
    refused: HashSet<Vec<u8>>,
    /// Names of folders in whose place something else was left.
    blocked: HashSet<Vec<u8>>,
    strong: Strong,
    /// The file that the sender was asked for last.
    asked_now: Option<i32>,
    /// The first item goes off by itself when the whole list is here, ahead of what is to be said about later files.
    first: bool,
    /// The file that was looked at last is not made, because --compare-dest has it.
    absent: bool,
    /// With --delay-updates: the files that are whole, and not in their places yet, each with the one that it
    /// is a hard link to, or itself.
    later: BTreeMap<i32, i32>,
    /// With --fuzzy: what is in a folder, and in the same one of each of the other trees.
    near: Option<(Vec<u8>, Vec<Names>)>,
    /// The files of that folder that change in this run, so that nothing can be made from them.
    changing: (Vec<u8>, HashSet<Vec<u8>>),
    pub deleted: Kinds,
    pub skipped: u64,
    pub delayed: Vec<Vec<u8>>,
    pub warned: bool,
    /// The rules for what is in a folder here, if this run has deleted a file with some of them.
    pub scopes: HashMap<Vec<u8>, Option<Arc<crate::rules::Scope>>>,
    /// The files with rules that could not be read, as far as they were told.
    pub unread: HashSet<Vec<u8>>,
    /// Something is to come in the place of a folder. Until it is there, nothing of that is deleted, and what may
    /// go is only noted here.
    pub clearing: Option<HashSet<Vec<u8>>>,
    /// The folder in which the last backup was made meanwhile, so that it cannot go.
    pub filled: Option<Vec<u8>>,
    /// The file system of the destination, beyond which -x deletes nothing.
    pub own_system: Option<u64>,
    /// Changes without data are told for things that did not change too.
    all: bool,
    names: bool,
    bytes: Vec<u8>,
}

/// Receive all that the sender has into DEST. ASKED are the names that a client asked for.
#[allow(clippy::too_many_arguments)]
pub fn run(
    o: &Options, a: &Agreed, out: &Out, from: &mut In, say: &Say, report: Option<Report>, dest: &[u8],
    asked: Option<Asked>, stop: &Stop,
) -> Result<Option<Report>, Quit> {
    let report = Mutex::new(report);
    let wishes = Wishes::default();
    let (tell, events) = std::sync::mpsc::channel();
    let (places, take) = std::sync::mpsc::channel();
    from.acts_as("Receiver");
    from.flushes(None);
    let reader = Receiver::new(o, a, out, say, &report, tell, take, asked, wishes.clone())?;
    let result = std::thread::scope(|scope| {
        let reader = scope.spawn(move || reader.run(from, stop));
        let result = generate(o, a, out, say, &report, dest, stop, events, places, wishes)
            .map_err(|quit| if quit.role.is_empty() { quit.of(ROLE) } else { quit });
        // If only the other side does not listen any more, what it has said last tells why.
        let deaf = result.as_ref().is_err_and(|quit| quit.place == crate::link::LOST);
        if result.is_err() && !deaf {
            stop.set();
        }
        let read = reader.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        // The same if the reader has ended the run, and this side only saw that it did.
        let led = result.as_ref().is_err_and(|quit| quit.told);
        if deaf || led { read.and(result) } else { result }
    });
    result.map(|()| report.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner))
}
#[allow(clippy::too_many_arguments)]
fn generate<'a>(
    o: &'a Options, a: &'a Agreed, out: &'a Out, say: &'a Say, report: &'a Mutex<Option<Report>>, dest: &[u8], stop: &'a Stop,
    events: Queue<Event>, places: std::sync::mpsc::Sender<Place<'a>>, wishes: Wishes,
) -> Result<(), Quit> {
    // Where all goes depends on what comes.
    let next = || loop {
        out.flush()?;
        match events.recv_timeout(STEP) {
            Ok(event) => return Ok(event),
            Err(RecvTimeoutError::Disconnected) => return Err(Quit { code: 12, told: true, ..Quit::default() }),
            _ => stop.check()?,
        }
    };
    // Whoever waits to meet this side goes on when the event is dropped, for nothing was asked for yet.
    let first = loop {
        match next()? {
            Event::List(files) => break files,
            // There was nothing in the list.
            Event::End(result) => return result,
            _ => {}
        }
    };
    let parts = a.has(can::PARTS) && a.options.recursive;
    if o.list_only {
        tell_deltas(o, say);
        return only_list(o, a, out, say, first, events, parts);
    }
    // A single thing can get the name of the destination, and for that all of a folder has to be known.
    let mut early = Vec::new();
    let mut one = first.items.len() == 1 && !first.name(&first.items[0]).contains(&b'/');
    while one && parts && first.items[0].is_folder() {
        let event = next()?;
        one = !matches!(&event, Event::List(files) if !files.items.is_empty());
        let ends = matches!(event, Event::NoMore | Event::End(_) | Event::Meet(_));
        early.push(event);
        if ends {
            break;
        }
    }
    let (tree, single, made) = place::find(o, say, dest, &first, one)?;
    if let (Some(_), Some(report)) = (crate::guest::get(), &mut *lock(report)) {
        report.under(&tree.path);
    }
    let mut place = Place::new(o, say, tree, ROLE, single);
    place.made = made || place.single.is_some() && first.items[0].is_folder();
    if let Some(temp) = &o.temp_dir {
        let wrong = match place.tree.look_named(temp).map(|look| look.is_folder()) {
            Ok(true) if !temp.is_empty() => None,
            Ok(true) => Some(("does not exist", "main.c(1056)")),
            Err(e) if e.kind() == io::ErrorKind::NotFound && (!place.tree.empty || temp.starts_with(b"/")) => Some(("does not exist", "main.c(1056)")),
            Err(e) if e.kind() != io::ErrorKind::NotADirectory => None,
            _ => Some(("is not a directory", "main.c(1052)")),
        };
        if let Some((what, at)) = wrong {
            return Err(Quit::usage(format!("The temp-dir {what}: {}", Shown(temp)), at).of("Receiver"));
        }
    }
    let other = place.again("receiver").map_err(|e| Quit::saying(11, "main.c(855)", bu_sys::errno::reason(&e)))?;
    let _ = places.send(other);
    if place.is_shared() {
        let (backup, partial) = (o.backup_dir.as_deref().unwrap_or_default(), o.partial_dir.as_deref().unwrap_or_default());
        let text = format!("rsync: --backup-dir={} and --partial-dir={} could give two files one name", Shown(backup), Shown(partial));
        return Err(Quit::usage(text, "main.c(1032)").of("Receiver"));
    }
    let mut it = Generator {
        o,
        a,
        out,
        say,
        report,
        place,
        stop,
        events,
        sent: Indexes::new(a.protocol),
        parts,
        lists: VecDeque::new(),
        whole: (!parts).then(|| first.clone()),
        fresh: VecDeque::new(),
        no_more: false,
        ended: None,
        dones: 0,
        told: 0,
        meets: Vec::new(),
        folders: BTreeMap::new(),
        links: HashMap::new(),
        again: Vec::new(),
        asked: HashSet::new(),
        wishes,
        owed: HashMap::new(),
        lacking: HashSet::new(),
        closed: HashSet::new(),
        refused: HashSet::new(),
        blocked: HashSet::new(),
        strong: Strong::new(a),
        asked_now: None,
        first: !parts,
        absent: false,
        bytes: Vec::new(),
        later: BTreeMap::new(),
        near: None,
        changing: Default::default(),
        deleted: Kinds::default(),
        skipped: 0,
        delayed: Vec::new(),
        warned: false,
        scopes: HashMap::new(),
        unread: HashSet::new(),
        clearing: None,
        filled: None,
        own_system: None,
        all: o.itemize > 1 || o.info[info::NAME] > 1,
        names: o.info[info::NAME] > 1 && (o.itemize == 0 || o.server && a.protocol < 29),
    };
    for dir in &o.others {
        let what = match it.place.tree.look_named(dir) {
            Ok(look) if look.is_folder() => continue,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => continue,
            Err(e) if e.kind() == io::ErrorKind::NotFound => "does not exist",
            _ => "is not a dir",
        };
        let option = o.other.map_or("", Other::name);
        say.warning(format!("{option} arg {what}: {}\n", Shown(&it.place.tree.full(dir))).as_bytes());
    }
    if let Some(dir) = &o.backup_dir {
        let there = match it.place.tree.look_named(dir) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                let text = format!("Failed to stat {}: {}", Shown(dir), bu_sys::errno::reason(&e));
                return Err(Quit::saying(11, "main.c(1036)", text).of("Receiver"));
            }
            there => there.ok(),
        };
        if there.is_some_and(|look| !look.is_folder()) {
            let text = format!("The backup-dir is not a directory: {}", Shown(dir));
            return Err(Quit::saying(1, "main.c(1032)", text).of("Receiver"));
        }
        if o.info[info::BACKUP] > 0 {
            say.line(format_args!("{}backup_dir is {}", if there.is_some() { "" } else { "(new) " }, Shown(dir)));
        }
    }
    tell_deltas(o, say);
    tell!(o, say, GENR 1, "generator starting pid={}", std::process::id());
    it.expect(&first);
    it.fresh.push_back(first);
    for event in early {
        it.event(event)?;
    }
    it.all_files()
}

/// Print the lists, and ask for nothing.
fn only_list(
    o: &Options, a: &Agreed, out: &Out, say: &Say, first: Arc<Files>, events: Queue<Event>, parts: bool,
) -> Result<(), Quit> {
    let mut sent = Indexes::new(a.protocol);
    let mut done = |n: usize| (0..n).for_each(|_| out.put(|w| sent.write(w, DONE)));
    let mut next = Some(first);
    let mut no_more = !parts;
    loop {
        if let Some(files) = next.take() {
            for file in files.items.iter().filter(|file| !file.has(mark::DOUBLE | mark::LEFT)) {
                let mut name = say.name(&files.name(file)).into_owned();
                if let Some(extra) = files.extra(file).filter(|_| file.is_link() && o.links) {
                    name.extend_from_slice(b" -> ");
                    name.extend_from_slice(&say.name(&extra.target));
                }
                let (mode, size) = (crate::report::permissions(file.mode), say.number(file.size));
                let time = crate::time::local(file.time, ' ');
                let mut line = format!("{mode} {size:>0$} {time} ", if o.human == Some(0) { 11 } else { 14 }).into_bytes();
                line.extend_from_slice(&name);
                line.push(b'\n');
                say.info(&line);
            }
            done(1);
        }
        if no_more {
            break;
        }
        out.flush()?;
        match events.recv().unwrap_or(Event::End(Err(Quit { code: 12, told: true, ..Quit::default() }))) {
            Event::List(files) => next = Some(files),
            Event::NoMore => no_more = true,
            Event::End(result) => return result,
            _ => {}
        }
    }
    done(match a.protocol {
        31.. => 3,
        29.. => 2,
        _ => 1,
    });
    out.flush()?;
    loop {
        match events.recv() {
            Ok(Event::End(result)) => {
                result?;
                break;
            }
            Ok(_) => {}
            Err(_) => return Err(Quit { code: 12, told: true, ..Quit::default() }),
        }
    }
    done(1);
    out.flush()
}

fn tell_deltas(o: &Options, say: &Say) {
    if o.debug.has(debug::FLIST, 1) {
        say.line(match o.whole {
            Some(true) if o.append == 0 => "delta-transmission disabled for local transfer or --whole-file",
            _ => "delta-transmission enabled",
        });
    }
}

impl Generator<'_> {
    fn all_files(&mut self) -> Result<(), Quit> {
        let p = self.a.protocol;
        let before = self.o.delete == Delete::Before || self.o.delete == Delete::Some && p < 30;
        if before {
            self.delete_all()?;
        }
        loop {
            // The lists that a batch has ahead of the first file were there when somebody else chose the names to ask for.
            while self.o.read_batch.is_some() && self.meets.is_empty() && !self.no_more && self.ended.is_none() {
                self.wait()?;
            }
            while let Some(files) = self.fresh.pop_front() {
                self.list(files)?;
            }
            if p < 30 && self.dones == 0 {
                break;
            }
            self.complete()?;
            if self.no_more && self.fresh.is_empty() && self.lists.is_empty() {
                break;
            }
            self.wait()?;
        }
        if p < 30 {
            // The files that came by the time that this is answered are all that come.
            self.done();
            self.until(1)?;
            let again = std::mem::take(&mut self.again);
            let lost = std::mem::take(&mut self.asked);
            for index in lost.into_iter().filter(|index| !again.contains(index)) {
                self.never_came(index)?;
            }
            for index in again {
                self.ask_again(index)?;
            }
            while self.lists.iter().any(|work| work.open > 0) {
                let before = self.dones;
                self.done();
                self.until(before + 1)?;
                for index in std::mem::take(&mut self.asked) {
                    self.never_came(index)?;
                }
                if self.asked.is_empty() {
                    break;
                }
            }
            if self.dones == 1 {
                self.done();
            }
            self.finish_lists()?;
        }
        tell!(self.o, self.say, GENR 1, "generate_files phase=1");
        if p >= 30 {
            // The answers say that nothing is under way any more. What the sender could not read it says
            // ahead of the first of these two, and nothing is deleted then.
            self.done();
            self.done();
            self.until(self.told)?;
        }
        tell!(self.o, self.say, GENR 1, "generate_files phase=2");
        self.at_the_end()?;
        match p {
            31.. => {
                if self.deleted.all() > 0 {
                    let (sent, deleted) = (&mut self.sent, self.deleted.0);
                    self.out.put(|w| {
                        sent.write(w, DELETED);
                        deleted.iter().for_each(|n| w.varint(i32::try_from(*n).unwrap_or(i32::MAX)));
                    });
                }
                self.done();
            }
            29 => self.done(),
            _ => {}
        }
        if let Some(report) = &mut *lock(self.report) {
            report.stats.deleted = self.deleted;
        }
        // The last one says that this side has all that it waits for.
        while self.ended.is_none() {
            self.wait()?;
        }
        self.done();
        self.out.flush()?;
        tell!(self.o, self.say, GENR 1, "generate_files phase=3\ngenerate_files finished");
        self.ended.take().unwrap_or(Ok(()))
    }
    fn done(&mut self) {
        self.told += 1;
        let sent = &mut self.sent;
        self.out.put(|w| sent.write(w, DONE));
    }
    fn until(&mut self, dones: usize) -> Result<(), Quit> {
        while self.dones < dones {
            self.wait()?;
        }
        Ok(())
    }
    /// Take the next event, and all others that are there.
    fn wait(&mut self) -> Result<(), Quit> {
        self.out.flush()?;
        if !self.o.server {
            self.say.flush();
        }
        self.meets.clear();
        match self.events.recv_timeout(STEP) {
            Ok(event) => self.event(event)?,
            Err(RecvTimeoutError::Timeout) => self.stop.check()?,
            Err(RecvTimeoutError::Disconnected) => return Err(Quit { code: 12, told: true, ..Quit::default() }),
        }
        self.look_up()
    }
    /// Take the events that are there.
    fn look_up(&mut self) -> Result<(), Quit> {
        loop {
            match self.events.try_recv() {
                Ok(event) => self.event(event)?,
                Err(TryRecvError::Empty) => return Ok(()),
                Err(TryRecvError::Disconnected) if self.ended.is_some() => return Ok(()),
                Err(TryRecvError::Disconnected) => return Err(Quit { code: 12, told: true, ..Quit::default() }),
            }
        }
    }
    fn event(&mut self, event: Event) -> Result<(), Quit> {
        match event {
            Event::List(files) => {
                self.expect(&files);
                self.fresh.push_back(files);
            }
            Event::NoMore => self.no_more = true,
            // What nobody waits for is no news.
            Event::Arrived(index, whole) if self.asked.remove(&index) => self.arrived(index, true, whole)?,
            Event::Lost(index) if self.asked.remove(&index) => self.arrived(index, false, false)?,
            Event::Arrived(..) | Event::Lost(_) => {}
            Event::Set(index, whole) => self.has_values(index, whole),
            Event::Again(index) if self.a.protocol < 30 => self.again.push(index),
            Event::Again(index) => self.ask_again(index)?,
            Event::Done => self.dones += 1,
            Event::Meet(answer) => self.meets.push(answer),
            Event::Many(events) => {
                for event in events {
                    self.event(event)?;
                }
            }
            Event::End(result) => {
                result?;
                self.ended = Some(Ok(()));
            }
        }
        Ok(())
    }

    /// Count the names of files with several of them.
    fn expect(&mut self, files: &Files) {
        if !self.o.hard_links {
            return;
        }
        for file in files.items.iter().filter(|file| !file.has(mark::DOUBLE)) {
            if let Some(link) = files.extra(file).and_then(|extra| extra.link) {
                self.links.entry(link).or_default().left += 1;
            }
        }
    }
    /// Look at all that is in a list, and ask for what has to come.
    fn list(&mut self, files: Arc<Files>) -> Result<(), Quit> {
        self.lists.push_back(Work { files: files.clone(), open: 0 });
        let own = if self.parts { self.folders.get(&files.folder).map(|folder| (folder.file.clone(), folder.flags, folder.there)) } else { None };
        let mut name = Vec::new();
        if let (Some(_), Some((own_name, _)), Some((file, flags, there))) = (&files.own, &files.own, own) {
            name.clone_from(own_name);
            tell!(self.o, self.say, GENR 1, "recv_generator({},{})", Shown(&name), files.start - 1);
            if there && !file.has(mark::EMPTY) {
                self.delete_in(&files, &name, &file)?;
            }
            let extra = files.own_extra.clone().unwrap_or_default();
            self.tell(files.start - 1, &name, &file, &extra, flags, None)?;
        }
        if let (true, Some((name, file))) = (self.parts, files.own.as_ref().filter(|(name, _)| self.blocked.contains(name))) {
            self.delete_in(&files, name, file)?;
        }
        let mut numbers = files.numbers(files.folders).into_iter().peekable();
        for (at, file) in files.items.iter().enumerate() {
            let index = files.index(at);
            let folder = numbers.next_if(|(place, _)| *place == at).map_or(0, |(_, number)| number);
            if file.has(mark::DOUBLE) {
                continue;
            }
            files.name_into(file, &mut name);
            tell!(self.o, self.say, GENR 1, "recv_generator({},{index})", Shown(&name));
            let none;
            let extra = match files.extra(file) {
                Some(extra) => extra,
                None => {
                    none = Extra::default();
                    &none
                }
            };
            if file.has(mark::LEFT) {
                if self.o.info[info::NAME] > 0 {
                    self.say.line(format_args!("ignoring unsafe symlink \"{}\" -> \"{}\"", Shown(&name), Shown(&extra.target)));
                }
                self.leave(extra)?;
                continue;
            }
            if is_below(&self.closed, &name) {
                self.leave(extra)?;
                continue;
            }
            let here = self.place.here(&name);
            let tame;
            let extra = match self.o.tame_links && file.is_link() {
                true => {
                    let target = crate::source::tamed(&extra.target, self.place.tree.depth(&here));
                    tame = Extra { target: target.into(), ..extra.clone() };
                    &tame
                }
                false => extra,
            };
            if self.place.tree.hides(&here, file.is_folder()) {
                let what = if file.is_folder() { "directory" } else { "file" };
                self.say.failed.store(1, Relaxed);
                self.say.error(format!("ERROR: daemon refused to receive {what} \"{}\"\n", Shown(&name)).as_bytes());
                if file.is_folder() {
                    self.closed.insert(name.clone());
                }
                self.leave(extra)?;
                continue;
            }
            if !file.is_folder() && file.mode != 0 && self.place.is_taken(&self.place.here(&name)) {
                self.say.failed.store(1, Relaxed);
                self.say.error(format!("an option uses the name of \"{}\" for a folder, so it is left out\n", Shown(&name)).as_bytes());
                self.leave(extra)?;
                continue;
            }
            if file.is_folder() {
                self.folder(&files, index, folder, &name, file, extra)?;
            } else {
                self.other(index, &name, file, extra, &files)?;
            }
            self.out.bulk()?;
            if at % 64 == 63 {
                self.look_up()?;
            }
        }
        Ok(())
    }
    /// Say that the lists are done whose files are all there.
    fn complete(&mut self) -> Result<(), Quit> {
        while let Some(work) = self.lists.front() {
            if work.open > 0 || !self.parts && !self.no_more {
                break;
            }
            let files = work.files.clone();
            self.lists.pop_front();
            self.finish(&files)?;
            self.done();
        }
        Ok(())
    }
    fn finish_lists(&mut self) -> Result<(), Quit> {
        while let Some(work) = self.lists.pop_front() {
            self.finish(&work.files)?;
        }
        Ok(())
    }
    /// All is in the folders of a list, so they get their times.
    fn finish(&mut self, files: &Files) -> Result<(), Quit> {
        if self.o.dry {
            return Ok(());
        }
        if self.parts {
            // The first list is of the folder itself, if it was named so.
            if let Some(folder) = self.folders.get(&files.folder).filter(|_| self.is_quiet()) {
                if files.own.is_some() || folder.name == b"." {
                    if let Some(folder) = self.folders.remove(&files.folder) {
                        self.finish_folder(files.folder, &folder);
                        // A later backup can still make its folder in here.
                        if self.o.backup_dir.as_ref().is_some_and(|dir| folder.name == b"." || dir.strip_prefix(&folder.name[..]).is_some_and(|rest| rest.starts_with(b"/"))) {
                            self.folders.insert(files.folder, folder);
                        }
                    }
                }
            }
        }
        Ok(())
    }
    /// Whether nothing changes any more in a folder whose list is done.
    fn is_quiet(&self) -> bool {
        !self.o.delay && !matches!(self.o.delete, Delete::Delay | Delete::After)
    }
    fn finish_folder(&mut self, number: usize, folder: &Folder) {
        if !folder.there {
            return;
        }
        tell!(self.o, self.say, TIME 2, "touch_up_dirs: {} ({number})", Shown(&folder.name));
        let here = self.place.here(&folder.name);
        match self.place.look_through(&here) {
            Ok(Some(look)) if look.is_folder() => {
                let old = self.old_mode(&here, folder, &look);
                self.place.finish(&here, &folder.file, &folder.extra, &look, old);
            }
            Ok(_) => {}
            Err(e) => self.place.lost("stat", &here, &e),
        }
    }
    /// The mode that a folder has in the end.
    fn old_mode(&mut self, here: &[u8], folder: &Folder, look: &Look) -> u32 {
        match (self.o.perms, folder.made) {
            (true, _) => self.place.mode(here, &folder.file, None),
            // The group of the folder around it came with this bit.
            (false, true) => self.place.mode(here, &folder.file, None) | look.mode & 0o2000,
            (false, false) => self.place.mode(here, &folder.file, Some(look)),
        }
    }
    fn at_the_end(&mut self) -> Result<(), Quit> {
        self.put_in_place()?;
        match self.o.delete {
            Delete::After => self.delete_all()?,
            Delete::Delay => self.delete_delayed()?,
            _ => {}
        }
        if !self.o.dry {
            let folders = std::mem::take(&mut self.folders);
            for (number, folder) in folders.iter().rev() {
                self.finish_folder(*number, folder);
            }
        }
        self.max_reached();
        Ok(())
    }

    /// Tell the sender what happens to a file for which it sends nothing.
    fn tell(
        &mut self, index: i32, name: &[u8], file: &File, extra: &Extra, flags: u16, linked: Option<&[u8]>,
    ) -> Result<(), Quit> {
        let here = self.place.here(name);
        self.tell_from(index, name, file, extra, flags, linked, &here)
    }
    /// The same with the PATH of what the extended attributes are compared with.
    #[allow(clippy::too_many_arguments)]
    fn tell_from(
        &mut self, index: i32, name: &[u8], file: &File, extra: &Extra, flags: u16, linked: Option<&[u8]>, path: &[u8],
    ) -> Result<(), Quit> {
        let (o, a) = (self.o, self.a);
        if flags & item::CHANGE == 0 && !self.all {
            return Ok(());
        }
        if a.protocol < 29 {
            let put = if self.place.waiting(&self.place.here(name)).is_some() { Put::Waits(index) } else { Put::There };
            self.show(name, file, extra, flags, linked, put);
            return Ok(());
        }
        let wants = flags & item::XATTR != 0 && o.xattrs > 0 && o.says_all() && (linked.is_none() || a.has(can::LINK_XATTRS));
        let lacks = if wants && linked.is_none() { self.place.lacks(Some(path), extra) } else { Vec::new() };
        // The receiver sets them when they are there.
        let owes = !lacks.is_empty() && !o.dry;
        let wanted = self.place.wanted_values(lacks, extra);
        if owes && !file.is_folder() {
            self.owed.insert(index, Vec::new());
            self.opened(index, 1);
        }
        let linked = linked.map(|name| convert::out(o.convert, name.to_vec()));
        let sent = &mut self.sent;
        lock(&self.wishes).push_back(Wish { index, flags, name: linked.clone(), values: wanted.clone(), owes, ..Wish::default() });
        self.out.put(|w| {
            sent.write(w, index);
            w.short(flags);
            if let Some(name) = linked {
                w.string(&name);
            }
            if wants {
                numbers(w, &wanted);
            }
        });
        // What owes something is not made yet, and its answer waits for that.
        if !owes && std::mem::take(&mut self.first) {
            self.out.flush()?;
        }
        Ok(())
    }
    /// The receiver has set the long values of a file.
    fn has_values(&mut self, index: i32, whole: bool) {
        let Some(waiting) = self.owed.remove(&index) else { return };
        self.opened(index, -1);
        if !whole {
            self.lacking.insert(index);
        }
        for (index, name) in waiting.into_iter().filter(|_| whole) {
            self.tell_success(index, &name);
        }
    }
    /// In 27 and 28 the sender does not hear of it, so this side says it.
    fn show(&mut self, name: &[u8], file: &File, extra: &Extra, flags: u16, linked: Option<&[u8]>, put: Put) {
        let mut shown = name.to_vec();
        if file.is_folder() {
            shown.push(b'/');
        }
        let line = Line {
            file: Some(file),
            flags,
            name: &shown,
            source: name,
            target: &extra.target,
            linked,
            sum: b"",
            crossed: 0,
            sums: 0,
        };
        let mut report = lock(self.report);
        let mut own = None;
        let report = match &mut *report {
            Some(report) => report,
            None => own.insert(Report::plain(self.o)),
        };
        report.by_receiver(self.say, &line, put);
    }
    /// Say the name of a file for which nothing is sent, as -vv does.
    fn name(&self, name: &[u8], flags: u16) {
        if !self.names {
            return;
        }
        let name = Shown(name);
        if flags & item::CHANGE & !(item::LOCAL | item::DATA | item::NEW) == 0 {
            self.say.line(format_args!("{name} is uptodate"));
        } else {
            self.say.line(name);
        }
    }

    fn folder(
        &mut self, files: &Arc<Files>, index: i32, number: usize, name: &[u8], file: &File, extra: &Extra,
    ) -> Result<(), Quit> {
        let o = self.o;
        if o.no_implied && o.is_relative() && file.has(mark::TOP) && file.has(mark::EMPTY) {
            // It is only on the way to another one, and is made when that comes.
            return Ok(());
        }
        let here = self.place.here(name);
        let top = name == b".";
        let mut look = match self.place.look_through(&here) {
            Ok(look) => look,
            // To make it fails in the same way, and says so.
            Err(e) if e.raw_os_error() == Some(bu_sys::errno::ELOOP) => {
                if o.dry {
                    self.refused.insert(name.to_vec());
                }
                None
            }
            Err(e) => {
                self.place.failed("recv_generator: failed to stat", &here, &e);
                None
            }
        };
        let skips = o.info[info::SKIP];
        if let (true, Some(old)) = (o.ignore_existing, look.filter(|look| !look.is_folder())) {
            if skips > 0 {
                let why = if skips > 1 { self.why(&here, file, extra, &old, files) } else { "" };
                self.say.line(format_args!("{} exists{why}", Shown(name)));
            }
            self.blocked.insert(name.to_vec());
            return if self.parts { Ok(()) } else { self.delete_in(files, name, file) };
        }
        if o.existing && look.is_none() && !(top && self.place.tree.empty) && !is_below(&self.blocked, name) {
            if skips > 0 {
                self.say.line(format_args!("not creating new directory \"{}\"", Shown(name)));
            }
            self.closed.insert(name.to_vec());
            return Ok(());
        }
        let in_the_way = look.is_some_and(|look| !look.is_folder());
        if in_the_way {
            look = None;
        }
        let mut flags = 0;
        let (mut there, mut exact) = (true, false);
        let made = look.is_none() || top && self.place.made;
        match &look {
            Some(look) if !made => {
                flags = self.place.differs(&here, file, extra, look);
            }
            _ => match self.search(&here, file, extra, files) {
                Some(found) => {
                    if o.xattrs > 0 && !o.dry {
                        self.place.remember(&found.path, extra);
                    }
                    let other = found.flags != 0 || o.times && !self.place.same_time(file.time, file.nanos, &found.look);
                    let late = (!o.times || o.omit_dir_times) && other;
                    flags = item::LOCAL | found.flags | if late { item::TIME } else { 0 };
                    if found.is_exact() {
                        self.name(&[name, b"/"].concat(), flags);
                        exact = true;
                    }
                }
                None => flags |= item::LOCAL | item::NEW | if extra.attrs.xattrs.is_empty() { 0 } else { item::XATTR },
            },
        }
        if look.is_none() {
            there = !o.dry;
            if o.dry && is_below(&self.blocked, name) {
                self.closed.insert(name.to_vec());
            }
            if !o.dry {
                let made = match in_the_way {
                    true => self.place.put_folder(&here, file),
                    false => self.make_folder(&here, name, file).map(|()| true),
                };
                if let Err(e) = &made {
                    self.place.lost("recv_generator: mkdir", &here, e);
                }
                if !matches!(made, Ok(true)) {
                    self.say.error(b"*** Skipping any contents from this failed directory ***\n");
                    self.closed.insert(name.to_vec());
                    there = false;
                }
                look = self.place.look(&here).ok().flatten().filter(Look::is_folder);
            }
        }
        // Below 29 the sender does not hear of folders, and this side names those whose attributes it has to set.
        let mut named = flags & item::CHANGE & !item::LOCAL != 0 && (o.dry || !made);
        if let Some(look) = &look {
            let mode = match (o.perms, made) {
                (true, _) => self.place.mode(&here, file, None),
                (false, true) => self.place.mode(&here, file, None) | look.mode & 0o2000,
                _ => self.place.mode(&here, file, Some(look)),
            };
            named |= !made && mode != look.mode & 0o7777;
            if !o.dry {
                // This user has to be able to write in it for now.
                let mode = if self.place.is_root() { mode } else { mode | 0o700 };
                let values = (flags & item::XATTR != 0 || o.xattrs > 0 && made).then_some(None);
                let owned = o.owner && self.place.is_root() && look.uid != file.uid || o.group && look.gid != file.gid;
                named |= made && !exact && (o.times && !o.omit_dir_times || owned || mode != look.mode & 0o7777);
                self.place.set(&here, file, extra, look, mode, false, values);
            }
        }
        if o.atimes == 0 && o.omit_dir_times && !made {
            flags &= !item::TIME;
        }
        self.folders.insert(number, Folder { name: name.to_vec(), file: file.clone(), extra: extra.clone(), flags, made, there });
        if !self.parts {
            if there && !file.has(mark::EMPTY) {
                self.delete_in(files, name, file)?;
            }
            if self.a.protocol >= 29 || o.itemize > 0 && !o.server {
                self.tell(index, name, file, extra, flags, None)?;
            } else if o.info[info::NAME] > 0 && named {
                self.say.line(format_args!("{}/", Shown(name)));
            }
        } else if top && files.place(index) == Some(0) {
            if there {
                self.delete_in(files, name, file)?;
            }
            self.tell(files.start - 1, name, file, extra, flags, None)?;
        }
        Ok(())
    }
    fn make_folder(&mut self, here: &[u8], name: &[u8], file: &File) -> io::Result<()> {
        self.place.make_folder(here, file).or_else(|e| {
            // With -R the folders above it may not be in the list.
            if e.kind() != io::ErrorKind::NotFound || !self.o.is_relative() || !name.contains(&b'/') {
                return Err(e);
            }
            self.make_above(here)?;
            self.place.make_folder(here, file)
        })
    }
    /// Make the folders that lead to NAME.
    fn make_above(&mut self, name: &[u8]) -> io::Result<()> {
        for (end, _) in name.iter().enumerate().filter(|(_, b)| **b == b'/') {
            match self.place.tree_at(&name[..end], |entry| entry.create_directory(0o777)) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }
    /// The folder that stands in the place of WHAT may go when that is there, if it is empty or can be deleted.
    fn make_way(&mut self, here: &[u8], what: &str, name: &[u8]) -> Result<bool, Quit> {
        self.clearing = Some(HashSet::new());
        let goes = self.delete_tree(here, self.o.force || self.o.delete != Delete::No);
        let all = self.clearing.take().unwrap_or_default();
        if goes? {
            if !self.o.dry {
                self.place.clear(here, all);
            }
            return Ok(true);
        }
        self.say.failed.store(1, Relaxed);
        self.say.error(format!("could not make way for new {what}: {}\n", Shown(name)).as_bytes());
        Ok(false)
    }

    /// Something that is no folder.
    fn other(&mut self, index: i32, name: &[u8], file: &File, extra: &Extra, files: &Files) -> Result<(), Quit> {
        let o = self.o;
        let takes = match file.kind() {
            list::FILE => true,
            list::LINK => o.links,
            list::CHAR | list::BLOCK => o.devices && !o.drop_devices && (self.place.root || o.fake_super),
            _ => o.specials && !o.drop_devices,
        };
        if file.mode == 0 {
            // The name was given, and there is nothing at the sender.
            return self.missing(name);
        }
        let here = self.place.here(name);
        let mut look = match self.place.look(&here) {
            Ok(look) => look,
            Err(_) if is_below(&self.refused, name) => None,
            Err(e) => {
                self.place.failed("recv_generator: failed to stat", &here, &e);
                self.doubt(&here)?;
                return self.leave(extra);
            }
        };
        let skips = o.info[info::SKIP];
        if is_below(&self.blocked, name) {
            if file.is_file() {
                self.place.failed("recv_generator: failed to stat", &here, &io::Error::from_raw_os_error(20));
                return self.leave(extra);
            }
        } else if o.existing && look.is_none() {
            if skips > 0 {
                self.say.line(format_args!("not creating new file \"{}\"", Shown(name)));
            }
            return self.leave(extra);
        }
        if let (true, Some(look)) = (o.ignore_existing, &look) {
            if skips > 0 {
                let why = if skips > 1 { self.why(&here, file, extra, look, files) } else { "" };
                self.say.line(format_args!("{} exists{why}", Shown(name)));
            }
            return self.leave(extra);
        }
        if !takes {
            if o.info[info::NONREG] > 0 {
                self.say.line(format_args!("skipping non-regular file \"{}\"", Shown(name)));
            }
            return self.leave(extra);
        }
        let newer = |look: &Look| look.is_file() && look.time.saturating_add(o.window) > file.time;
        if o.update && file.is_file() && look.as_ref().is_some_and(newer) {
            if skips > 0 {
                self.say.line(format_args!("{} is newer", Shown(name)));
            }
            return self.leave(extra);
        }
        // Nothing can be put behind a file that is as long already.
        if let (true, true, Some(old)) = (o.append > 0, file.is_file(), look.filter(|old| old.is_file() && old.size >= file.size)) {
            if !self.is_same(&here, file, &old, files) {
                return self.leave(extra);
            }
        }
        // Once one name of a file is right, or its data is on the way, this is the way for the others, whatever
        // they are now.
        let group = extra.link.filter(|_| o.hard_links).and_then(|link| Some((link, self.links.get(&link)?)));
        if let Some((link, _)) = group.filter(|(_, group)| (group.done.is_some() || group.asked) && !look.is_some_and(|look| look.is_folder())) {
            return self.linked(link, index, name, file, extra, look, files);
        }
        if file.is_file() {
            for (over, limit, what) in [(true, o.max_size, "over max-size"), (false, o.min_size, "under min-size")] {
                if limit.is_some_and(|limit| if over { file.size > limit } else { file.size < limit }) {
                    if skips > 0 {
                        self.say.line(format_args!("{} is {what}", Shown(name)));
                    }
                    return self.leave(extra);
                }
            }
        }
        if look.is_some_and(|look| look.is_folder()) {
            let what = match file.kind() {
                list::FILE => "regular file",
                list::LINK => "symlink",
                list::CHAR | list::BLOCK => "device file",
                _ => "special file",
            };
            if !self.make_way(&here, what, name)? {
                return self.leave(extra);
            }
            look = None;
        }
        if let Some(link) = extra.link.filter(|_| o.hard_links) {
            return self.linked(link, index, name, file, extra, look, files);
        }
        self.one(index, name, file, extra, look, files, false).map(drop)
    }
    /// A file, a link, a device, or the like is to be right. Gives whether it is, without waiting for data.
    #[allow(clippy::too_many_arguments)]
    fn one(
        &mut self, index: i32, name: &[u8], file: &File, extra: &Extra, look: Option<Look>, files: &Files, waits: bool,
    ) -> Result<bool, Quit> {
        self.place.lacking = false;
        let here = self.place.here(name);
        let same = match &look {
            Some(look) if look.kind() == file.kind() => self.has_content(&here, file, extra, look, files),
            _ => false,
        };
        let found = if look.is_none() || file.is_file() && !matches!(self.o.other, None | Some(Other::Copy)) {
            self.search(&here, file, extra, files)
        } else {
            None
        };
        // What is here already needs no other file for its time of access alone.
        let near = same && self.o.other == Some(Other::Link);
        if let Some(found) = found.as_ref().filter(|found| found.is_exact() && !(near && found.flags & item::ATIME != 0)) {
            return self.exact(index, name, file, extra, look.as_ref(), found);
        }
        if let (true, Some(look)) = (same, &look) {
            let mut flags = self.place.differs(&here, file, extra, look);
            // The list says it all. Folders are told of both.
            if file.is_file() && !self.o.dry && flags & item::ACL != 0 {
                flags &= !item::MODE;
            }
            let near = self.place.near(file, look);
            let time = self.o.checksum && self.o.times && (file.time, file.nanos) != (near.time, near.nanos);
            // A mode that --fake-super would not give a file itself may not be kept as it should be.
            let odd = self.o.fake_super && crate::fake::own_mode(look.kind() | look.mode) != look.mode & 0o7777;
            let mode = self.place.mode(&here, file, Some(look));
            let odd = odd || !file.is_link() && mode != look.mode & 0o7777;
            let sets = !self.o.dry && (flags & item::CHANGE != 0 || time || odd || file.is_link() && self.o.atimes > 0);
            let near = match if sets { self.place.own(&here, look) } else { Ok(near) } {
                Ok(own) => self.place.near(file, &own),
                Err(e) => {
                    self.place.lost("copy_file", &here, &e);
                    self.place.lacking = true;
                    self.success(index, index, name);
                    return Ok(true);
                }
            };
            self.name(name, flags | if time { item::TIME } else { 0 });
            // The sender hears of it ahead of the change, so that the long values can still be compared.
            self.tell(index, name, file, extra, flags, None)?;
            if sets {
                let values = (flags & item::XATTR != 0 && self.place.lacks(Some(&here), extra).is_empty()).then_some(None);
                self.place.set(&here, file, extra, &near, mode, true, values);
            }
            if !self.o.remove_sent {
                self.success(index, index, name);
            }
            return Ok(true);
        }
        let found = found.filter(|_| look.is_none());
        if let (true, Some(found)) = (file.is_file(), found.as_ref().filter(|found| found.same)) {
            return self.adjusted(index, name, file, extra, found);
        }
        if waits && found.is_none() && !look.is_some_and(|look| look.is_file()) {
            return Ok(false);
        }
        if file.is_file() {
            self.ask(index, name, file, extra, look.as_ref(), found.as_ref(), false)?;
            return Ok(false);
        }
        self.make(index, name, file, extra, look.as_ref(), found.as_ref())
    }
    /// Whether what is at HERE, which is of the same kind, has the right content, target, or number.
    fn has_content(&mut self, here: &[u8], file: &File, extra: &Extra, look: &Look, files: &Files) -> bool {
        match file.kind() {
            list::FILE => self.is_same(here, file, look, files),
            list::LINK => self.target(here).is_some_and(|target| target[..] == extra.target[..]),
            list::CHAR | list::BLOCK => look.device == extra.device,
            _ => true,
        }
    }
    /// Look in the folders of --compare-dest, --copy-dest, and --link-dest. The first one that has it as it is
    /// to be counts, or else the first with the same content, or else the first with something of this kind.
    fn search(&mut self, here: &[u8], file: &File, extra: &Extra, files: &Files) -> Option<Found> {
        let mut best: Option<Found> = None;
        for n in 0..self.o.others.len() {
            let path = self.place.elsewhere(n, here);
            let Some(look) = self.place.look(&path).ok().flatten().filter(|look| look.kind() == file.kind()) else { continue };
            let same = file.is_folder() || self.has_content(&path, file, extra, &look, files);
            let mut flags = self.place.differs(&path, file, extra, &look);
            // A link to it would have its mode, and not the one that a module gives to all that comes.
            if self.o.other == Some(Other::Link) && !file.is_link() && self.place.mode(&path, file, Some(&look)) != look.mode & 0o7777 {
                flags |= item::MODE;
            }
            let found = Found { n, path, look, flags, same };
            if found.is_exact() {
                return Some(found);
            }
            if best.as_ref().is_none_or(|best| found.same && !best.same) {
                best = Some(found);
            }
        }
        best
    }
    /// One of those folders has just this file.
    fn exact(
        &mut self, index: i32, name: &[u8], file: &File, extra: &Extra, look: Option<&Look>, found: &Found,
    ) -> Result<bool, Quit> {
        let o = self.o;
        let here = self.place.here(name);
        if let (Some(look), Some(Other::Link)) = (look, o.other) {
            if look.is_same(&found.look) {
                self.name(name, 0);
                self.tell(index, name, file, extra, 0, None)?;
                self.success(index, index, name);
                return Ok(true);
            }
        }
        let mut flags = 0;
        let mut linked = None;
        self.absent = o.other == Some(Other::Compare);
        let result = match o.other {
            Some(Other::Compare) if look.is_none() || o.dry => Ok(true),
            // There is no need for a second one.
            Some(Other::Compare) => self.place.take_away(&here),
            // A link would have the time of access of the older copy, so it is copied if that has to be another one.
            Some(Other::Link) if found.flags & item::ATIME == 0 => {
                flags = item::LOCAL | item::NAMED;
                linked = Some(&b""[..]);
                if o.dry { Ok(true) } else { self.link_found(&here, look.is_some(), found) }
            }
            _ => {
                flags = item::LOCAL | if file.is_file() && !o.times { item::TIME } else { 0 };
                if o.dry { Ok(true) } else { self.copied(&here, look.is_some(), file, extra, found) }
            }
        };
        let result = match result {
            // What cannot be linked is copied.
            Err(_) if linked.is_some() => {
                (flags, linked) = (item::LOCAL, None);
                self.copied(&here, look.is_some(), file, extra, found)
            }
            result => result,
        };
        match result {
            Ok(true) => {}
            Ok(false) => return Ok(false),
            Err(e) => {
                self.place.lost("copy_file", &here, &e);
                return Ok(false);
            }
        }
        self.name(name, flags & !item::NAMED);
        flags |= found.flags & item::ATIME;
        self.tell(index, name, file, extra, flags, linked)?;
        // With --compare-dest it is not here, so its source stays. The original removes only the source of a
        // plain file that is in the folder of --link-dest already.
        if self.absent || o.other == Some(Other::Link) && !file.is_file() {
            return Ok(true);
        }
        self.success(index, index, name);
        Ok(true)
    }
    fn link_found(&mut self, here: &[u8], there: bool, found: &Found) -> io::Result<bool> {
        let made = |place: &mut Place<'_>, new: &[u8]| place.link(&found.path, new);
        self.place.put_new(here, there, made).or_else(|e| {
            if there || e.kind() != io::ErrorKind::NotFound || !self.o.is_relative() {
                return Err(e);
            }
            self.make_above(here)?;
            self.place.put_new(here, there, made)
        })
    }
    /// Make HERE a copy of what was found, with the attributes of the list. THERE says that something is there.
    fn copied(&mut self, here: &[u8], there: bool, file: &File, extra: &Extra, found: &Found) -> io::Result<bool> {
        if self.o.is_relative() && self.place.tree.folder(Tree::split(here).0).is_err() {
            self.make_above(here)?;
        }
        if file.is_file() {
            return self.place.take(&found.path, here, file, extra);
        }
        let mode = self.place.mode(here, file, None);
        self.make_new(here, there, file, extra, mode, Some(&found.path))
    }
    /// Make the link, the device, or the like HERE, with its attributes. THERE says that something has to go for it.
    fn make_new(
        &mut self, here: &[u8], there: bool, file: &File, extra: &Extra, mode: u32, old: Option<&[u8]>,
    ) -> io::Result<bool> {
        let made = |place: &mut Place<'_>, new: &[u8]| -> io::Result<()> {
            place.make(new, file, extra)?;
            if let Some(now) = place.look(new)? {
                place.set(new, file, extra, &now, mode, true, Some(old));
            }
            Ok(())
        };
        self.place.put_new(here, there, made).or_else(|e| {
            if there || e.kind() != io::ErrorKind::NotFound || !self.o.is_relative() {
                return Err(e);
            }
            self.make_above(here)?;
            self.place.put_new(here, there, made)
        })
    }
    /// The content is in one of those folders, and other attributes. So it is copied from there.
    fn adjusted(&mut self, index: i32, name: &[u8], file: &File, extra: &Extra, found: &Found) -> Result<bool, Quit> {
        let here = self.place.here(name);
        let mut flags = item::LOCAL | found.flags;
        if !self.o.times {
            flags |= item::TIME;
        }
        // The long values that it lacks come with the answer. Without them it is told of, and logged, when it is there.
        let early = self.o.xattrs > 0;
        if early {
            self.tell_from(index, name, file, extra, flags, None, &found.path)?;
        }
        if !self.o.dry {
            match self.copied(&here, false, file, extra, found) {
                Ok(true) => {}
                Ok(false) => return Ok(false),
                Err(e) => {
                    self.place.lost("copy_file", &here, &e);
                    return Ok(false);
                }
            }
        }
        if !early {
            self.tell_from(index, name, file, extra, flags, None, &found.path)?;
        }
        self.success(index, index, name);
        Ok(true)
    }
    /// Make a link, a device, or the like, in the place of what is there.
    fn make(
        &mut self, index: i32, name: &[u8], file: &File, extra: &Extra, look: Option<&Look>, found: Option<&Found>,
    ) -> Result<bool, Quit> {
        let o = self.o;
        let here = self.place.here(name);
        let old = look.filter(|look| look.kind() == file.kind());
        let mut flags = item::LOCAL;
        match old.or(found.map(|found| &found.look)) {
            Some(old) => {
                let path = found.map_or(&here[..], |found| &found.path);
                flags |= self.place.differs(path, file, extra, old) & !(item::SIZE | item::ATIME) | item::CONTENT;
                // A new link has another time, even if it is not to be set.
                if !o.times || file.is_link() && o.omit_link_times || !self.place.same_time(file.time, file.nanos, old) {
                    flags |= item::TIME;
                }
            }
            None => {
                flags |= item::NEW | if file.is_link() { item::CONTENT } else { 0 };
                flags |= if o.xattrs == 0 || extra.attrs.xattrs.is_empty() { 0 } else { item::XATTR };
            }
        }
        if o.dry && o.backup && look.is_some() {
            self.place.tell_backup(&here);
        }
        if !o.dry {
            // The mode of a link says nothing.
            let mode = self.place.mode(&here, file, look.filter(|look| !look.is_folder() && !look.is_link()));
            match self.make_new(&here, look.is_some(), file, extra, mode, None) {
                Ok(true) => {}
                Ok(false) => return Ok(false),
                Err(e) => {
                    if file.is_link() {
                        self.place.lost_link(&here, extra, &e);
                    } else {
                        self.place.lost("mknod", &here, &e);
                    }
                    return Ok(false);
                }
            }
        }
        self.tell(index, name, file, extra, flags, None)?;
        self.success(index, index, name);
        Ok(true)
    }
    fn target(&mut self, here: &[u8]) -> Option<Vec<u8>> {
        if self.o.fake_super {
            let mut target = Vec::new();
            let file = self.place.tree_at(here, |entry| entry.open_read_nofollow()).ok()?;
            file.take(1 << 16).read_to_end(&mut target).ok()?;
            return Some(target);
        }
        self.place.tree_at(here, |entry| entry.read_link(1 << 16)).ok()
    }
    /// Whether a file has the right content, as far as that is looked at.
    pub fn is_same(&mut self, here: &[u8], file: &File, look: &Look, files: &Files) -> bool {
        let o = self.o;
        if !look.is_file() || look.size != file.size {
            return false;
        }
        if o.checksum {
            let data = self.place.tree_at(here, |entry| entry.open_read_nofollow());
            let sum = data.and_then(|data| content_sum(self.a.list_sum, data, file.size.unsigned_abs(), &mut self.bytes));
            return sum.is_ok_and(|sum| Some(&sum[..]) == files.sum(file));
        }
        o.size_only || !o.ignore_times && self.place.same_time(file.time, file.nanos, look)
    }
    /// What --info=skip2 says of a file that is there.
    fn why(&mut self, here: &[u8], file: &File, extra: &Extra, look: &Look, files: &Files) -> &'static str {
        if look.kind() != file.kind() {
            return " (type change)";
        }
        match self.has_content(here, file, extra, look, files) {
            false if self.o.checksum && file.is_file() => " (sum change)",
            false => " (file change)",
            true if self.place.differs(here, file, extra, look) != 0 => " (attr change)",
            true => " (uptodate)",
        }
    }
    /// A file is in its place, and has what FIRST has, of which it is a name, or which is itself. With
    /// --remove-source-files the source can go if that is all that was asked for.
    fn success(&mut self, index: i32, first: i32, name: &[u8]) {
        if !self.o.remove_source || self.o.dry {
            return;
        }
        if index == first && std::mem::take(&mut self.place.lacking) {
            self.lacking.insert(index);
        }
        if self.lacking.contains(&first) {
            return;
        }
        match self.owed.get_mut(&first) {
            Some(waiting) => waiting.push((index, name.to_vec())),
            None => self.tell_success(index, name),
        }
    }
    fn tell_success(&mut self, index: i32, name: &[u8]) {
        let mut told = index.to_le_bytes().to_vec();
        if self.o.local {
            // Here the sender can see that it is one and the same file.
            let here = self.place.here(name);
            match self.place.look(&here) {
                Ok(Some(look)) => told.extend([look.dev.to_le_bytes(), look.inode.to_le_bytes()].concat()),
                // Its source stays then.
                Ok(None) => return self.place.lost("stat", &here, &io::ErrorKind::NotFound.into()),
                Err(e) => return self.place.lost("stat", &here, &e),
            }
        }
        self.out.message(kind::SUCCESS, &told);
    }

    /// Ask the sender for the data of a file. AGAIN means that what came was not right.
    #[allow(clippy::too_many_arguments)]
    fn ask(
        &mut self, index: i32, name: &[u8], file: &File, extra: &Extra, look: Option<&Look>, found: Option<&Found>,
        again: bool,
    ) -> Result<(), Quit> {
        let (o, a) = (self.o, self.a);
        let here = self.place.here(name);
        let mut own = look.filter(|look| look.is_file());
        if o.append > 0 && !again && own.is_some_and(|own| own.size >= file.size) {
            return Ok(());
        }
        if o.backup && o.inplace && own.is_some() && !o.dry && !again && o.read_batch.is_none() && !self.place.copy_backup(&here) {
            // Without a backup nothing is written over.
            return Ok(());
        }
        let old = if o.says_all() { self.old(&here, file, own, found, again) } else { None };
        if o.fuzzy > 0 && own.is_some() && !o.delay {
            let (dir, base) = Tree::split(&here);
            if self.changing.0 != dir {
                self.changing = (dir.to_vec(), HashSet::new());
            }
            self.changing.1.insert(base.to_vec());
        }
        if own.is_some() && old.is_none() && !o.dry && (o.whole != Some(true) || o.append > 0) {
            if let Err(e) = self.place.tree_at(&here, |entry| entry.open_read_nofollow()) {
                let (reason, number) = (bu_sys::errno::reason(&e), e.raw_os_error().unwrap_or(0));
                let name = self.place.tree.full(&here);
                let text = format!("rsync: [{ROLE}] failed to open \"{}\", continuing: {reason} ({number})\n", Shown(&name));
                self.say.error(text.as_bytes());
                own = None;
            }
        }
        let mut flags = item::DATA;
        let like = own.map(|own| (&here[..], own)).or(found.map(|found| (&found.path[..], &found.look)));
        match like {
            Some((path, look)) => {
                flags |= self.place.differs(path, file, extra, look);
                if !o.times {
                    flags |= item::TIME;
                }
                if o.checksum {
                    flags |= item::CONTENT;
                }
            }
            None => flags |= item::NEW,
        }
        if !o.dry && o.is_relative() && own.is_none() && self.place.tree.folder(Tree::split(&here).0).is_err() {
            let _ = self.make_above(&here);
        }
        let base = old.as_ref().and_then(|old| old.base);
        let similar = old.as_ref().map(|old| &old.name[..]).filter(|name| !name.is_empty());
        if base.is_some() {
            flags |= item::BASE;
        }
        if similar.is_some() {
            flags |= item::NAMED;
        }
        if o.xattrs > 0 && !extra.attrs.xattrs.is_empty() {
            match (own, found) {
                (None, Some(found)) if !o.dry => self.place.remember(&found.path, extra),
                (None, None) => flags |= item::XATTR,
                _ => {}
            }
        }
        let bare = similar.is_some() && !a.has(can::LINK_XATTRS);
        let wanted = match flags & item::XATTR != 0 && o.says_all() && !bare {
            true => {
                let lacks = self.place.lacks(like.map(|(path, _)| &path[..]), extra);
                Some(self.place.wanted_values(lacks, extra))
            }
            false => None,
        };
        let similar = similar.map(|name| convert::out(o.convert, name.to_vec()));
        let head = old.as_ref().and_then(|old| self.head(old, again)).unwrap_or_default();
        lock(&self.wishes).push_back(Wish {
            index,
            flags,
            base,
            name: similar.clone(),
            values: wanted.clone().unwrap_or_default(),
            head,
            old: old.as_ref().map(|old| old.path.clone()),
            owes: false,
        });
        let sent = &mut self.sent;
        self.asked_now = Some(index);
        self.out.put(|w| {
            sent.write(w, index);
            if a.protocol < 29 {
                return;
            }
            w.short(flags);
            if let Some(base) = base {
                w.byte(base);
            }
            if let Some(name) = &similar {
                w.string(name);
            }
            if let Some(wanted) = &wanted {
                numbers(w, wanted);
            }
        });
        if o.dry {
            if o.only_batch {
                self.tell_sums(old, head, again)?;
            }
            return if std::mem::take(&mut self.first) { self.out.flush() } else { Ok(()) };
        }
        if let Some(work) = self.lists.iter_mut().find(|work| (work.files.start..work.files.end()).contains(&index)) {
            work.open += usize::from(!again);
        }
        self.asked.insert(index);
        if let Some(old) = &old {
            tell!(o, self.say, DELTASUM 3, "gen mapped {} of size {}", Shown(&old.path), old.size);
            tell!(o, self.say, DELTASUM 2, "generating and sending sums for {index}\ncount={} rem={} blength={} s2length={} flength={}", head.count, head.rest, head.block, head.strong, old.size);
        }
        self.tell_sums(old, head, again)?;
        if std::mem::take(&mut self.first) {
            self.out.flush()?;
        }
        Ok(())
    }
    /// How the old file is cut. Nothing if there is nothing to cut, or if the blocks are too many to be counted.
    fn head(&self, old: &Old, again: bool) -> Option<Head> {
        let block = self.o.block_size.unwrap_or_else(|| sums::block_length(self.a.protocol, old.size));
        let all = self.a.sum.size();
        let strong = if again { all.min(16) } else { sums::strong_length(old.size, block, all) };
        let count = i32::try_from(old.size.div_ceil(block as u64)).ok().filter(|count| *count > 0)?;
        Some(Head { count: count as usize, block, strong, rest: (old.size % block as u64) as usize })
    }
    fn tell_sums(&mut self, old: Option<Old>, head: Head, again: bool) -> Result<(), Quit> {
        self.out.put(|w| head.write(w));
        let block = head.block;
        // A batch does not listen.
        let compares = head.count > 0 && (self.o.append == 0 || again) && self.o.read_batch.is_none();
        let Some(old) = old.filter(|_| compares) else { return Ok(()) };
        let mut left = old.size;
        let mut bytes = vec![0; (block * (1_usize << 18).div_ceil(block)).min(old.size.next_multiple_of(block as u64) as usize)];
        while left > 0 {
            let n = bytes.len().min(left as usize);
            if let Err(e) = (&old.file).read_exact(&mut bytes[..n]) {
                // Its end went away. The sum of the whole file will tell that.
                bytes[..n].fill(0);
                self.say.trouble(ROLE, "read", None, &e);
            }
            if self.o.debug.has(debug::DELTASUM, 3) {
                let start = old.size - left;
                for (n, part) in bytes[..n].chunks(block).enumerate() {
                    let at = start + (n * block) as u64;
                    let (number, len, sum) = (at / block as u64, part.len(), sums::rolling(part));
                    self.say.line(format_args!("chunk[{number}] offset={at} len={len} sum1={sum:08x}"));
                }
            }
            let strong_sum = &self.strong;
            self.out.put(|w| {
                for block in bytes[..n].chunks(block) {
                    w.int(sums::rolling(block).cast_signed());
                    w.bytes(&strong_sum.of(block)[..head.strong]);
                }
            });
            left -= n as u64;
            self.out.bulk()?;
        }
        Ok(())
    }
    /// The file that the sender counts with.
    fn old(&mut self, here: &[u8], file: &File, own: Option<&Look>, found: Option<&Found>, again: bool) -> Option<Old> {
        let o = self.o;
        if o.whole == Some(true) && o.append == 0 {
            return None;
        }
        let open = |place: &mut Place<'_>, name: &[u8], base: Option<u8>| {
            let data = place.tree_at(name, |entry| entry.open_read_nofollow()).ok()?;
            let look = Look::from(data.metadata().ok()?);
            look.is_file().then_some(Old { file: data, path: name.to_vec(), size: look.size.unsigned_abs(), base, name: Vec::new() })
        };
        if !again {
            if let Some(partial) = self.place.partial(here) {
                if let Some(old) = open(&mut self.place, &partial, Some(PARTIAL)) {
                    return Some(old);
                }
            }
        }
        if own.is_some() {
            if o.backup && o.inplace {
                // Where no backup was made now, the file is what it will be. One that is there is an older one.
                let made = !o.dry && o.read_batch.is_none();
                let name = if made { self.place.backup_name(here) } else { here.to_vec() };
                if let Some(old) = open(&mut self.place, &name, Some(BACKUP)) {
                    return Some(old);
                }
            }
            return open(&mut self.place, here, None);
        }
        // Nothing says that another file is the beginning of this one, so --append starts from nothing.
        if o.append > 0 {
            return None;
        }
        if let Some(found) = found {
            return open(&mut self.place, &found.path, u8::try_from(found.n).ok());
        }
        if again || o.fuzzy == 0 {
            return None;
        }
        let (n, name) = self.similar(here, file)?;
        let (path, base) = match n.checked_sub(1) {
            None => (Tree::beside(here, &name), FUZZY),
            // There are at most 20 of them.
            Some(n) => (Tree::beside(&self.place.elsewhere(n, here), &name), FUZZY + 1 + u8::try_from(n).ok()?),
        };
        open(&mut self.place, &path, Some(base)).map(|old| Old { name, ..old })
    }
    /// --fuzzy: a file with a name like this one, and the tree where it is: 0 is the destination.
    fn similar(&mut self, here: &[u8], file: &File) -> Option<(usize, Vec<u8>)> {
        let (dir, base) = Tree::split(here);
        if self.near.as_ref().is_none_or(|(near, _)| near != dir) {
            let trees = if self.o.fuzzy > 1 { self.o.others.len() } else { 0 };
            let names = (0..=trees).map(|n| {
                let there = n.checked_sub(1).map(|n| self.place.elsewhere(n, here));
                let names = self.place.names_in(there.as_ref().map_or(dir, |there| Tree::split(there).0)).unwrap_or_default();
                Names::new(names.into_iter().filter_map(|name| {
                    let look = self.place.tree.status(&name).ok()?;
                    Some((Tree::split(&name).1.to_vec(), look.into()))
                }))
            });
            let names = names.collect();
            self.near = Some((dir.to_vec(), names));
        }
        let (_, all) = self.near.as_ref()?;
        let mut best: Option<(usize, usize, &[u8])> = None;
        for (n, names) in all.iter().enumerate() {
            let takes = |name: &[u8]| n > 0 || self.changing.0 != dir || !self.changing.1.contains(name);
            if let Some((far, name)) = names.like(base, file.size, file.time, takes) {
                if best.is_none_or(|(least, ..)| far < least) {
                    best = Some((far, n, name));
                }
            }
        }
        if let Some((far, _, name)) = best {
            tell!(self.o, self.say, FUZZY 2, "fuzzy distance for {} = {far}", Shown(name));
            tell!(self.o, self.say, FUZZY 1, "fuzzy basis selected for {}: {}", Shown(here), Shown(name));
        }
        best.map(|(_, n, name)| (n, name.to_vec()))
    }
    fn ask_again(&mut self, index: i32) -> Result<(), Quit> {
        let Some(files) = self.lists.iter().map(|work| &work.files).find(|files| (files.start..files.end()).contains(&index)) else {
            return Ok(());
        };
        let files = files.clone();
        let Some(file) = files.place(index).map(|at| &files.items[at]) else { return Ok(()) };
        let extra = files.extra(file).cloned().unwrap_or_default();
        let name = files.name(file);
        let here = self.place.here(&name);
        let look = self.place.look_past(&here);
        let found = if look.is_none() { self.search(&here, file, &extra, &files) } else { None };
        self.ask(index, &name, file, &extra, look.as_ref(), found.as_ref(), true)
    }
    /// Nothing is done for a file. If others wait for it, they have to go on without it.
    fn leave(&mut self, extra: &Extra) -> Result<(), Quit> {
        let Some(group) = extra.link.filter(|_| self.o.hard_links).and_then(|link| self.links.get_mut(&link)) else { return Ok(()) };
        group.left = group.left.saturating_sub(1);
        if group.left == 0 && group.done.is_none() && !group.asked {
            if let Some(next) = group.waiting.pop() {
                return self.next_of_group(next);
            }
        }
        Ok(())
    }

    /// One of several names of a file.
    #[allow(clippy::too_many_arguments)]
    fn linked(
        &mut self, link: (i64, i64), index: i32, name: &[u8], file: &File, extra: &Extra, look: Option<Look>, files: &Files,
    ) -> Result<(), Quit> {
        let group = self.links.entry(link).or_default();
        group.left = group.left.saturating_sub(1);
        if let Some(done) = group.done.clone() {
            let here = self.place.here(name);
            let found = if look.is_none() { self.search(&here, file, extra, files) } else { None };
            return self.link_to((done.0, &done.1), index, name, file, extra, look, found, false);
        }
        let last = group.left == 0;
        let mut asked = group.asked;
        self.absent = false;
        self.asked_now = None;
        if !asked && self.one(index, name, file, extra, look, files, !last && file.is_file())? {
            if !self.absent {
                return self.group_done(link, index, name);
            }
            // --compare-dest has it, so it is not made here, and the others go on without it.
            return if last { self.go_on(link) } else { Ok(()) };
        }
        if !asked && self.asked_now == Some(index) {
            // Its data is on the way. The others wait for it, and those of further lists too.
            if let Some(group) = self.links.get_mut(&link) {
                group.asked = true;
            }
            if self.o.dry {
                return self.group_done(link, index, name);
            }
            return Ok(());
        }
        asked &= !self.o.dry;
        if self.o.dry && last {
            // As if it had come.
            return self.group_done(link, index, name);
        }
        if last && !asked {
            return self.go_on(link);
        }
        if let Some(group) = self.links.get_mut(&link) {
            group.waiting.push(index);
        }
        self.opened(index, 1);
        Ok(())
    }
    fn opened(&mut self, index: i32, by: isize) {
        if let Some(work) = self.lists.iter_mut().find(|work| (work.files.start..work.files.end()).contains(&index)) {
            work.open = work.open.saturating_add_signed(by);
        }
    }
    fn group_done(&mut self, link: (i64, i64), first: i32, name: &[u8]) -> Result<(), Quit> {
        let Some(group) = self.links.get_mut(&link) else { return Ok(()) };
        group.done = Some((first, name.to_vec()));
        // Those that came behind it are first, and then come the ones ahead of it, the last one first.
        let mut waiting = std::mem::take(&mut group.waiting);
        waiting.sort_by_key(|index| if *index > first { (0, *index) } else { (1, -*index) });
        for index in waiting {
            let Some((files, at)) = self.find(index) else { continue };
            let file = &files.items[at];
            let extra = files.extra(file).cloned().unwrap_or_default();
            let other = files.name(file);
            let here = self.place.here(&other);
            let look = self.place.look_past(&here);
            self.link_to((first, name), index, &other, file, &extra, look, None, true)?;
            self.opened(index, -1);
        }
        Ok(())
    }
    fn find(&self, index: i32) -> Option<(Arc<Files>, usize)> {
        let files = self.lists.iter().map(|work| &work.files).find(|files| (files.start..files.end()).contains(&index))?;
        Some((files.clone(), files.place(index)?))
    }
    /// Another name of the group has to bring the data.
    fn next_of_group(&mut self, index: i32) -> Result<(), Quit> {
        let Some((files, at)) = self.find(index) else { return Ok(()) };
        self.opened(index, -1);
        let file = &files.items[at];
        let extra = files.extra(file).cloned().unwrap_or_default();
        let name = files.name(file);
        let here = self.place.here(&name);
        let look = self.place.look_past(&here);
        if let Some(group) = extra.link.and_then(|link| self.links.get_mut(&link)) {
            group.asked = false;
            group.left = 1;
        }
        match extra.link {
            Some(link) => self.linked(link, index, &name, file, &extra, look, &files),
            None => Ok(()),
        }
    }
    /// Make NAME a hard link to DONE.
    #[allow(clippy::too_many_arguments)]
    fn link_to(
        &mut self, (first, done): (i32, &[u8]), index: i32, name: &[u8], file: &File, extra: &Extra, look: Option<Look>, found: Option<Found>,
        waited: bool,
    ) -> Result<(), Quit> {
        let (mut to, here) = (self.place.here(done), self.place.here(name));
        // Where the first one waits, the others wait too.
        let kept = if self.later.contains_key(&first) { self.place.waiting(&to) } else { None };
        if let Some(kept) = &kept {
            to = kept.clone().into();
        }
        let there = self.place.look(&to).ok().flatten();
        if let (Some(old), Some(there)) = (&look, &there) {
            if old.is_same(there) {
                if self.names {
                    self.say.line(format_args!("{} is uptodate", Shown(name)));
                }
                let flags = self.place.differs(&here, file, extra, old);
                self.tell(index, name, file, extra, item::LOCAL | item::NAMED | flags, Some(b""))?;
                self.success(index, first, name);
                return Ok(());
            }
        }
        let mut flags = item::LOCAL | item::NAMED;
        let new = look.is_none();
        let found = found.filter(|found| look.is_none() && file.is_file() && found.same);
        flags |= match &look {
            // What is no file has given way to the one that was to come.
            Some(old) if waited && old.kind() != file.kind() => item::NEW,
            Some(old) => self.place.differs(&here, file, extra, old) & !item::XATTR | if self.o.times { 0 } else { item::TIME },
            _ => match found {
                Some(found) if self.o.other == Some(Other::Link) => {
                    // In a dry run the first one is still in the other folder only.
                    let first = there.or_else(|| self.place.look(&self.place.elsewhere(found.n, &to)).ok().flatten());
                    match found.is_exact() && first.is_some_and(|first| found.look.is_same(&first)) {
                        true => found.flags | if self.o.times { 0 } else { item::TIME },
                        false => item::NEW,
                    }
                }
                Some(found) => found.flags | if self.o.times { 0 } else { item::TIME },
                None => item::NEW,
            },
        };
        if !self.o.dry {
            let made = match look {
                _ if kept.is_some() => self.place.link_kept(&to, &here).map(|()| {
                    self.later.insert(index, first);
                    true
                }),
                look => self.place.put_new(&here, look.is_some(), |place, new| place.link(&to, new)),
            };
            match made {
                Ok(true) => {}
                Ok(false) => return Ok(()),
                Err(e) => {
                    self.place.lost_hard_link(&here, &to, &e);
                    return Ok(());
                }
            }
        }
        if self.all || !new || self.o.other != Some(Other::Link) || flags & item::CHANGE != item::LOCAL {
            self.tell(index, name, file, extra, flags, Some(done))?;
        }
        if kept.is_none() {
            self.success(index, first, name);
        }
        Ok(())
    }
    /// The data of a file came, or, if it is not RIGHT, will not come. It is WHOLE if it has all its attributes too.
    fn arrived(&mut self, index: i32, right: bool, whole: bool) -> Result<(), Quit> {
        self.opened(index, -1);
        let Some((files, at)) = self.find(index) else { return Ok(()) };
        let file = &files.items[at];
        self.place.lacking = !whole;
        if right && self.o.delay {
            if !whole {
                self.lacking.insert(index);
            }
            self.later.insert(index, index);
        } else if right {
            self.success(index, index, &files.name(file));
        }
        if !right {
            self.doubt(&self.place.here(&files.name(file)))?;
        }
        let Some(link) = files.extra(file).and_then(|extra| extra.link).filter(|_| self.o.hard_links) else { return Ok(()) };
        if right {
            return self.group_done(link, index, &files.name(file));
        }
        self.go_on(link)
    }
    /// The sender has passed over a file. Below 30 a daemon says so only in a text, or in its own log.
    fn never_came(&mut self, index: i32) -> Result<(), Quit> {
        if self.o.by_daemon {
            self.say.failed.store(1, Relaxed);
        }
        self.arrived(index, false, false)
    }
    /// Nothing comes for the name that the others waited for, so another one is asked for.
    fn go_on(&mut self, link: (i64, i64)) -> Result<(), Quit> {
        let Some(group) = self.links.get_mut(&link).filter(|group| group.done.is_none()) else { return Ok(()) };
        match group.waiting.pop() {
            Some(next) => self.next_of_group(next),
            None => {
                // Another name can still come in a later list, and asks for itself.
                group.asked = false;
                Ok(())
            }
        }
    }
    /// --delete-missing-args: what was named and is not there goes here too.
    fn missing(&mut self, name: &[u8]) -> Result<(), Quit> {
        let here = self.place.here(name);
        match self.kind_of(&here) {
            Ok(0) => {}
            Ok(list::FOLDER) => drop(self.delete_tree(&here, self.o.force || self.o.delete != Delete::No)?),
            Ok(kind) => drop(self.delete_one(&here, kind)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => self.place.lost("stat", &here, &e),
        }
        Ok(())
    }
    /// --delay-updates: move the files where they belong.
    fn put_in_place(&mut self) -> Result<(), Quit> {
        let Some(files) = self.whole.clone() else { return Ok(()) };
        self.place.lacking = false;
        for (index, first) in std::mem::take(&mut self.later) {
            let Some(name) = files.place(index).map(|at| files.name(&files.items[at])) else { continue };
            let here = self.place.here(&name);
            let Some(kept) = self.place.waiting(&here) else { continue };
            let there = self.place.arrive(&kept, &here);
            if let Some(report) = &mut *lock(self.report) {
                report.settle(self.say, index, there);
            }
            if there {
                self.success(index, first, &name);
            } else {
                self.doubt(&here)?;
            }
            self.place.forget_folder(&kept);
        }
        Ok(())
    }
    pub fn unread(&self) -> bool {
        self.say.io_error.load(Relaxed) & IO_ANY != 0
    }
}
/// Whether one of the folders above NAME is in the set.
fn is_below(folders: &HashSet<Vec<u8>>, name: &[u8]) -> bool {
    !folders.is_empty() && name.iter().enumerate().any(|(at, b)| *b == b'/' && folders.contains(&name[..at]))
}
fn numbers(w: &mut bu_rsync::wire::Writer, wanted: &[usize]) {
    let mut last = 0;
    for n in wanted {
        w.varint(number(n - last));
        last = *n;
    }
    w.varint(0);
}
