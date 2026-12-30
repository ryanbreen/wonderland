//! The sender: it lists what there is, and answers the receiver's questions with data.
use crate::{
    debug::{self, tell},
    attrs,
    convert,
    delta::{self, Hits, Part, Sums, PIECE},
    files::{mark, Files},
    info,
    link::{In, Out},
    options::Options,
    pack::Packer,
    report::{item, Line, Put, Report},
    say::{tame, Full, Quit, Say, Shown, IO_ANY},
    source::{self, Source},
    tree::Tree,
};
use bu_rsync::{
    attrs::MOST_XATTRS,
    data::Head,
    frame::kind,
    plan::{can, Agreed, Sum},
    sums::Running,
    wire::{number, Indexes, Source as _, Writer, DELETED, DONE},
};
use std::{
    collections::HashSet,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    sync::atomic::Ordering::Relaxed,
    time::Instant,
};

/// The system's number for data that is not there, or for a failed read where it has none.
const NO_DATA: i32 = if cfg!(target_os = "macos") { 96 } else if cfg!(target_os = "freebsd") { 5 } else { 61 };

/// What the receiver says of a file.
struct Asked {
    index: i32,
    flags: u16,
    base: u8,
    name: Vec<u8>,
    values: Vec<usize>,
}

/// Send what PATHS name, or NAMES below them. REPORT is there if this side is the client.
#[allow(clippy::too_many_arguments)]
pub fn run(
    o: &Options, a: &Agreed, out: &Out, from: &mut In, say: &Say, mut report: Option<&mut Report>, paths: &[Vec<u8>],
    names: Option<Vec<Vec<u8>>>,
) -> Result<(), Quit> {
    let began = Instant::now();
    let mut stats = crate::report::Stats::default();
    let (parts, told) = (a.has(can::PARTS) && a.options.recursive, o.info[info::FLIST] > 0 && !o.server);
    let told = told && (o.takes_folders() || o.files_from.is_some());
    say.log(b"building file list");
    if told && parts {
        say.show(b"sending incremental file list\n");
    } else if told {
        say.list("building file list ... ", o.info[info::FLIST] > 1 || o.progress);
    }
    // Without a sum nobody could tell a changed file.
    if o.checksum && a.list_sum == bu_rsync::plan::Sum::None {
        return Err(Quit::saying(4, "checksum.c(551)", "Invalid checksum-choice for --checksum: none (0)").of("sender"));
    }
    let counted = std::cell::RefCell::new(&mut stats);
    let mut source = Source::new(o, a, out, say, Box::new(|file| counted.borrow_mut().listed(file)));
    source.first(paths, names)?;
    tell!(o, say, FLIST 3, "file list sent");
    tell!(o, say, SEND 1, "send_files starting");
    if told && !parts {
        say.listed(source.count);
    }
    if o.server && source.lists.front().is_some_and(|list| list.items.is_empty()) {
        // There is nothing to ask for, and the client does not wait for more.
        return out.flush();
    }
    let made = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
    let mut it = Sender {
        o,
        a,
        out,
        say,
        source,
        got: Indexes::new(a.protocol),
        packer: Packer::new(a, o.compress_level),
        sums: Sums::limited(o.most),
        hits: Hits::default(),
        literal: 0,
        matched: 0,
        deleted: [0; 5],
        bytes: vec![0; PIECE],
        report: report.as_deref_mut(),
        kept: None,
        stays: HashSet::new(),
    };
    let (written, read) = it.serve(from, made)?;
    if !o.server {
        it.tell_hits();
    }
    let (literal, matched, deleted) = (it.literal, it.matched, it.deleted);
    drop(it);
    let stats = counted.into_inner();
    if let Some(report) = report {
        let to = &mut report.stats;
        (to.files, to.size) = (stats.files, stats.size);
        (to.literal, to.matched, to.written, to.read) = (literal, matched, written, read);
        to.deleted.0 = deleted;
        to.list_times = Some((made, 0));
    }
    Ok(())
}

struct Sender<'a, 'b> {
    o: &'a Options,
    a: &'a Agreed,
    out: &'a Out,
    say: &'a Say,
    source: Source<'a>,
    got: Indexes,
    packer: Packer,
    sums: Sums,
    hits: Hits,
    literal: u64,
    matched: u64,
    deleted: [u64; 5],
    bytes: Vec<u8>,
    report: Option<&'b mut Report>,
    /// The list that a second round can ask for again.
    kept: Option<Files>,
    /// The files of which something could not be read. They are never removed.
    stays: HashSet<i32>,
}
impl Sender<'_, '_> {
    /// Answer until the receiver has all. Gives the bytes that were written and read, for the statistics.
    fn serve(&mut self, from: &mut In, made: u64) -> Result<(u64, u64), Quit> {
        let p = self.a.protocol;
        // What the receiver says when all lists are done: the last one gets no answer.
        let mut left = match p {
            31.. => 4,
            29.. => 3,
            _ => 2,
        };
        let mut numbers = (0, 0);
        let mut rounds = 0;
        let mut phase = 0;
        loop {
            self.source.more()?;
            let got = &mut self.got;
            let index = from.get(|r| got.read(r))?;
            self.mail(from);
            match index {
                DONE if !self.source.lists.is_empty() => {
                    let list = self.source.lists.pop_front();
                    if let Some(list) = &list {
                        self.round(list.ahead + list.items.len());
                    }
                    if self.source.lists.is_empty() && !self.source.has_more() {
                        self.kept = list;
                    }
                    self.done();
                }
                DONE => {
                    left -= 1;
                    phase += 1;
                    if phase < 3 {
                        tell!(self.o, self.say, SEND 1, "send_files phase={phase}");
                    }
                    if left == 1 && p >= 31 {
                        numbers = (self.out.wrote(), from.read());
                    }
                    if left == 0 {
                        break;
                    }
                    if !self.source.parts && rounds < 2 {
                        rounds += 1;
                        self.round(self.source.count);
                    }
                    if left == 1 && self.o.server {
                        // The client reads no further than this "done".
                        self.tell_hits();
                    }
                    self.done();
                    if left == if p >= 31 { 2 } else { 1 } {
                        numbers = (self.out.wrote(), from.came());
                        if self.o.server || self.o.write_batch.is_some() {
                            // A client knows them itself, but a batch has them whoever the sender was.
                            self.out.only_record(!self.o.server);
                            self.tell_stats(numbers, made);
                            self.out.only_record(false);
                        }
                    }
                }
                DELETED if p >= 31 => {
                    for n in &mut self.deleted {
                        *n = from.get(|r| r.varint())?.max(0).unsigned_abs().into();
                    }
                    let (sent, deleted) = (&mut self.source.sent, self.deleted);
                    self.out.put(|w| {
                        sent.write(w, DELETED);
                        deleted.iter().for_each(|n| w.varint(i32::try_from(*n).unwrap_or(i32::MAX)));
                    });
                }
                index => {
                    let asked = self.asked(index, from)?;
                    self.answer(asked, from)?;
                    self.out.bulk()?;
                }
            }
        }
        tell!(self.o, self.say, SEND 1, "send files finished");
        self.out.flush()?;
        self.mail(from);
        Ok(numbers)
    }
    fn tell_hits(&self) {
        if self.o.debug.has(debug::DELTASUM, 1) {
            let (Hits { matches, hits, alarms }, data) = (&self.hits, self.literal);
            self.say.line(format_args!("total: matches={matches}  hash_hits={hits}  false_alarms={alarms} data={data}"));
        }
    }
    /// The first files, up to number PLACE, need nothing more.
    fn round(&mut self, place: usize) {
        if let Some(report) = &mut self.report {
            report.stats.size = self.source.size;
            report.round(self.say, self.source.count - place, self.source.count, self.source.has_more());
        }
    }
    fn done(&mut self) {
        let sent = &mut self.source.sent;
        self.out.put(|w| sent.write(w, DONE));
    }
    fn tell_stats(&self, (written, read): (u64, u64), made: u64) {
        let p = self.a.protocol;
        let sizes = self.source.size;
        self.out.put(|w| {
            let mut number = |n: u64| {
                let n = i64::try_from(n).unwrap_or(i64::MAX);
                if p >= 30 { w.var(n, 3) } else { w.long(n) }
            };
            number(read);
            number(written);
            number(sizes);
            if p >= 29 {
                number(made);
                number(0);
            }
        });
    }
    /// Messages that are for this side: files that have arrived can go.
    fn mail(&mut self, from: &mut In) {
        for (kind, bytes) in std::mem::take(&mut from.mail) {
            match kind {
                kind::INFO => self.say.info(&tame(&bytes)),
                kind::ERROR | kind::REFUSED | kind::WARNING => self.say.error(&tame(&bytes)),
                _ => {}
            }
            if let (kind::DELETED, Some(report)) = (kind, &mut self.report) {
                let folder = bytes.strip_suffix(&[0]);
                let name = folder.map(|name| [name, b"/"].concat()).unwrap_or(bytes);
                report.deleted(self.say, &name);
                continue;
            }
            if kind != kind::SUCCESS || !self.o.remove_source {
                continue;
            }
            let Some((index, there)) = bytes.split_first_chunk::<4>() else { continue };
            self.remove(i32::from_le_bytes(*index), there);
        }
    }
    /// The file has arrived, and what is THERE has these numbers of a device and an inode, if this is known.
    fn remove(&mut self, index: i32, there: &[u8]) {
        let Some((list, at)) = self.find(index) else { return };
        let (files, roots) = match list {
            Some(list) => (&self.source.lists[list], &mut self.source.roots),
            None => match &self.kept {
                Some(files) => (files, &mut self.source.roots),
                None => return,
            },
        };
        let Some(at) = at else { return };
        let file = &files.items[at];
        let name = files.name(file);
        if file.is_folder() {
            return;
        }
        let listed = files.extra(file).and_then(|extra| extra.source.as_deref());
        let tree = &mut roots[usize::from(file.root)].tree;
        let own = tree.status(&name).map(attrs::Look::from).map(|look| match look.is_link() && !file.is_link() {
            true => crate::trust::look(&tree.full(&name)).unwrap_or(look),
            false => look,
        });
        let is_there = |look: &attrs::Look| *there == [look.dev.to_le_bytes(), look.inode.to_le_bytes()].concat();
        // It goes only if all of it was read, and if it is still what it was in the list.
        let why = match (&own, listed) {
            (_, None) => Some("a file that could not be read as a whole"),
            _ if self.stays.contains(&index) => Some("a file that could not be read as a whole"),
            (Ok(look), Some(listed)) if !look.is_unchanged(listed) => Some("changed file"),
            (Ok(look), _) if is_there(look) => Some("destination file"),
            _ => None,
        };
        if let Some(why) = why {
            self.say.failed.store(1, Relaxed);
            return self.say.error(format!("ERROR: Skipping sender remove for {why}: {}\n", Shown(&name)).as_bytes());
        }
        if let Err(e) = own.and_then(|_| tree.at(&name, |entry| entry.remove(false))) {
            let (reason, number) = (bu_sys::errno::reason(&e), e.raw_os_error().unwrap_or(0));
            self.say.failed.store(1, Relaxed);
            let text = format!("rsync: [sender] sender failed to remove {}: {reason} ({number})\n", Shown(&name));
            return self.say.error(text.as_bytes());
        }
        if self.o.info[info::REMOVE] > 0 {
            self.say.line(format_args!("sender removed {}", Shown(&name)));
        }
    }
    /// The list that has INDEX, or `None` for the one that is kept, and the place in it. Nothing stands
    /// there for the folder of the list itself.
    fn find(&self, index: i32) -> Option<(Option<usize>, Option<usize>)> {
        let place = |files: &Files| {
            match i64::from(index) - i64::from(files.start) {
                -1 => Some(None),
                0.. => Some(Some(files.place(index)?)),
                _ => None,
            }
        };
        for (n, files) in self.source.lists.iter().enumerate() {
            if let Some(at) = place(files) {
                return Some((Some(n), at));
            }
        }
        self.kept.as_ref().and_then(place).map(|at| (None, at))
    }
    fn asked(&self, index: i32, from: &mut In) -> Result<Asked, Quit> {
        let (o, a) = (self.o, self.a);
        from.get(|r| {
            let mut asked =
                Asked { index, flags: item::DATA, base: 0, name: Vec::new(), values: Vec::new() };
            if a.protocol < 29 {
                return Ok(asked);
            }
            asked.flags = r.short()?;
            if asked.flags & item::BASE != 0 {
                asked.base = r.byte()?;
            }
            if asked.flags & item::NAMED != 0 {
                asked.name = r.string()?.to_vec();
            }
            let bare = asked.flags & item::NAMED != 0 && !a.has(can::LINK_XATTRS);
            if asked.flags & item::XATTR != 0 && o.xattrs > 0 && !o.dry && !bare {
                while let Some(n) = r.step(asked.values.last().copied().unwrap_or(0), MOST_XATTRS)? {
                    asked.values.push(n);
                }
            }
            Ok(asked)
        })
    }
    /// Say of a file what the receiver has said of it.
    fn echo(sent: &mut Indexes, w: &mut Writer, a: &Agreed, asked: &Asked, values: Option<&[Vec<u8>]>) {
        sent.write(w, asked.index);
        if a.protocol < 29 {
            return;
        }
        w.short(asked.flags);
        if asked.flags & item::BASE != 0 {
            w.byte(asked.base);
        }
        if asked.flags & item::NAMED != 0 {
            w.string(&asked.name);
        }
        let Some(values) = values else { return };
        let mut last = 0;
        for (n, value) in std::iter::zip(&asked.values, values) {
            w.varint(number(n - last));
            w.varint(number(value.len()));
            w.bytes(value);
            last = *n;
        }
        w.varint(0);
    }
    fn answer(&mut self, asked: Asked, from: &mut In) -> Result<(), Quit> {
        let (o, a) = (self.o, self.a);
        let Some((list, at)) = self.find(asked.index) else {
            let text = format!("rsync: the receiver asks for file {}, which it was not told of", asked.index);
            return Err(Quit::saying(2, "rsync.c(406)", text));
        };
        list.iter().for_each(|n| self.source.reached(*n));
        let start = (self.out.put_so_far(), from.read());
        let files = match (list, &self.kept) {
            (Some(list), _) => &mut self.source.lists[list],
            (None, _) => match &mut self.kept {
                Some(files) => files,
                None => return Ok(()),
            },
        };
        let (name, file, extra, place) = match (at, &files.own) {
            (Some(at), _) => {
                let file = &mut files.items[at];
                let before = file.clone();
                if asked.flags & item::DATA != 0 {
                    file.marks |= mark::SENT;
                }
                let place = files.ahead + at + 1;
                (files.name(&before), before.clone(), files.extra(&before).cloned().unwrap_or_default(), place)
            }
            (None, Some((name, file))) => (name.clone(), file.clone(), files.own_extra.clone().unwrap_or_default(), files.ahead),
            (None, None) => match files.items.first() {
                Some(file) => (files.name(file), file.clone(), files.extra(file).cloned().unwrap_or_default(), 1),
                None => {
                    let text = format!("rsync: the receiver asks for file {} of a list with nothing in it", asked.index);
                    return Err(Quit::saying(2, "rsync.c(406)", text));
                }
            },
        };
        let bare = asked.flags & item::NAMED != 0 && !a.has(can::LINK_XATTRS);
        let mut values = None;
        if asked.flags & item::XATTR != 0 && o.xattrs > 0 && !o.dry && !bare && a.protocol >= 29 {
            let root = &mut self.source.roots[usize::from(file.root)];
            let (dir, base) = Tree::split(&name);
            let full = root.tree.full(&name);
            let path = root.tree.folder(dir).and_then(|dir| attrs::reach(dir, base, || full)).ok();
            let value = |n: &usize| {
                let set = extra.attrs.xattrs.get(n.wrapping_sub(1))?;
                attrs::xattr(path.as_ref()?, &set.name).ok().filter(|value| value.len() == set.size)
            };
            let all: Vec<Option<Vec<u8>>> = asked.values.iter().map(value).collect();
            if all.contains(&None) {
                self.stays.insert(asked.index);
            }
            values = Some(all.into_iter().map(Option::unwrap_or_default).collect::<Vec<_>>());
        }
        let debugs = o.debug.has(debug::SEND, 1) || o.debug.has(debug::DELTASUM, 2);
        let shown = (self.report.is_some() || debugs).then(|| {
            // With --files-from the folder of the source is left out.
            let prefix = &self.source.roots[usize::from(file.root)].shown;
            let prefix = prefix.strip_prefix(&self.source.base[..]).unwrap_or(prefix);
            shown_source(prefix, &name)
        });
        let called = shown.as_deref().unwrap_or_default();
        tell!(o, self.say, SEND 1, "send_files({}, {})", asked.index, Shown(called));
        // The sender says a path from the root as the user wrote it.
        let mut line_name = if file.has(mark::ROOTED) { [b"/", &name[..]].concat() } else { name.clone() };
        if file.is_folder() {
            line_name.push(b'/');
        }
        let linked = convert::here(o.convert, asked.name.clone());
        let mut line = Line {
            file: Some(&file),
            flags: asked.flags,
            name: &line_name,
            source: shown.as_deref().unwrap_or_default(),
            target: &extra.target,
            linked: (asked.flags & item::LOCAL != 0 && asked.flags & item::NAMED != 0).then_some(&linked[..]),
            sum: b"",
            crossed: 0,
            sums: 0,
        };
        if asked.flags & item::DATA == 0 || o.dry {
            if let Some(report) = &mut self.report {
                report.before(self.say, &line);
            }
            let sent = &mut self.source.sent;
            self.out.put(|w| Self::echo(sent, w, a, &asked, values.as_deref()));
            if let Some(report) = &mut self.report {
                report.after(self.say, &line, Put::There);
            }
            return Ok(());
        }
        let head = from.get(|r| Head::read(r, a))?;
        tell!(o, self.say, DELTASUM 3, "count={} n={} rem={}", head.count, head.block, head.rest);
        // What is only added to an old file is not compared, but for a second time.
        let adds = o.append > 0 && !file.has(mark::SENT);
        if adds {
            self.sums.head = head;
        } else {
            self.sums.read(from, head)?;
            if o.debug.has(debug::DELTASUM, 3) {
                for (n, sum) in self.sums.rolling().iter().enumerate() {
                    let (len, at) = (head.length(n), n as u64 * head.block as u64);
                    self.say.line(format_args!("chunk[{n}] len={len} offset={at} sum1={sum:08x}"));
                }
            }
        }
        let sums_size = from.read() - start.1;
        let root = &mut self.source.roots[usize::from(file.root)];
        let opened = source::open(&mut root.tree, &name, o).and_then(|file| {
            let size = file.metadata().map(attrs::Look::from);
            size.map(|look| (file, look))
        });
        let (mut data, look) = match opened {
            Ok((data, look)) if look.is_file() || o.copy_devices && look.is_device() => (data, look),
            result => {
                let full = root.tree.full(&name);
                match result {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => self.source.lost("open", &full, &e),
                    Err(e) => {
                        self.say.io_error.fetch_or(IO_ANY, Relaxed);
                        self.say.failed.store(1, Relaxed);
                        let (reason, number) = (bu_sys::errno::reason(&e), e.raw_os_error().unwrap_or(0));
                        let text = format!("rsync: [sender] send_files failed to open {}: {reason} ({number})\n", Full(&full));
                        self.say.error(text.as_bytes());
                    }
                    Ok(_) => {
                        self.say.failed.store(1, Relaxed);
                        self.say.error(format!("skipping non-regular file \"{}\"\n", Shown(&name)).as_bytes());
                    }
                }
                if a.protocol >= 30 {
                    self.out.message(kind::NOT_SENT, &asked.index.to_le_bytes());
                }
                self.source.tell_error();
                return Ok(());
            }
        };
        if let Some(report) = &mut self.report {
            report.stats.size = self.source.size;
            report.before(self.say, &line);
        }
        let sent = &mut self.source.sent;
        self.out.put(|w| Self::echo(sent, w, a, &asked, values.as_deref()));
        self.out.only_record(o.only_batch);
        self.out.put(|w| head.write(w));
        let size = if look.is_file() { look.size } else { file.size }.unsigned_abs();
        tell!(o, self.say, DELTASUM 2, "send_files mapped {0} of size {size}\ncalling match_sums {0}", Shown(called));
        let before = self.hits;
        let packed = |e: io::Error| Quit::saying(12, "token.c(677)", format!("rsync: cannot pack data: {e}"));
        self.packer.start().map_err(packed)?;
        let mut sum = Running::whole(a);
        let result = if head.count == 0 || adds {
            self.whole(&mut data, size, adds, &mut sum)?
        } else {
            self.compared(&mut data, size, asked.flags & item::BASE != 0, &mut sum)?
        };
        // A file that ends ahead of its size is no whole one.
        let result = result.and_then(|done| if done < size { Err(io::Error::from_raw_os_error(NO_DATA)) } else { Ok(()) });
        let mut sum = sum.finish();
        if let Err(e) = result {
            // The receiver must not take this for the file.
            sum.iter_mut().for_each(|b| *b = !*b);
            self.stays.insert(asked.index);
            let full = self.source.roots[usize::from(file.root)].tree.full(&name);
            self.say.io_error.fetch_or(IO_ANY, Relaxed);
            self.say.failed.store(1, Relaxed);
            let (reason, number) = (bu_sys::errno::reason(&e), e.raw_os_error().unwrap_or(0));
            let text = format!("rsync: [sender] read errors mapping {}: {reason} ({number})\n", Full(&full));
            self.say.error(text.as_bytes());
        }
        if o.debug.has(debug::DELTASUM, 2) {
            let Hits { matches, hits, alarms } = self.hits;
            let (matches, hits, alarms) = (matches - before.matches, hits - before.hits, alarms - before.alarms);
            self.say.line(format_args!("sending file_sum\nfalse_alarms={alarms} hash_hits={hits} matches={matches}"));
        }
        tell!(o, self.say, SEND 1, "sender finished {}", Shown(called));
        let packer = &mut self.packer;
        self.out.put(|w| {
            packer.end(w);
            w.bytes(&sum);
        });
        self.out.only_record(false);
        self.source.tell_error();
        if let Some(report) = &mut self.report {
            line.crossed = self.out.put_so_far() - start.0;
            line.sums = sums_size;
            let more = self.source.has_more();
            let all = self.source.count;
            if !matches!(a.sum, Sum::None | Sum::OldMd4) {
                line.sum = &sum;
            }
            report.copied(self.say, line.name, file.size.unsigned_abs(), all - place, all, more);
            report.after(self.say, &line, Put::There);
        }
        Ok(())
    }
    /// Send all of a file, or what is behind the old one's size. Gives how far it came.
    fn whole(&mut self, data: &mut File, size: u64, adds: bool, sum: &mut Running) -> Result<io::Result<u64>, Quit> {
        let mut done = 0;
        if adds && self.sums.head.count > 0 {
            let old = self.sums.head.size();
            if self.a.protocol < 30 || self.o.append > 1 {
                let mut start = (&*data).take(old);
                loop {
                    self.out.bulk()?;
                    match start.read(&mut self.bytes) {
                        Ok(0) => break,
                        Ok(n) => sum.add(&self.bytes[..n]),
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(e) => return Ok(Err(e)),
                    }
                }
            } else if let Err(e) = data.seek(SeekFrom::Start(old)) {
                return Ok(Err(e));
            }
            done = old;
        }
        let plain = self.packer.is_plain();
        while done < size {
            let part = (size - done).min(PIECE as u64);
            let n = if plain {
                // Straight from the file to where it is sent from.
                let result = self.out.put(|w| {
                    let head = w.0.len();
                    w.int(0);
                    w.0.reserve(PIECE);
                    let result = (&*data).take(part).read_to_end(&mut w.0);
                    let at = head + 4;
                    let n = w.0.len() - at;
                    if n == 0 {
                        w.0.truncate(head);
                    } else {
                        w.0[head..at].copy_from_slice(&number(n).to_le_bytes());
                        sum.add(&w.0[at..]);
                    }
                    result.map(|_| n)
                });
                match result {
                    Ok(n) => n,
                    Err(e) => return Ok(Err(e)),
                }
            } else {
                let n = match (&*data).take(part).read(&mut self.bytes) {
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Ok(Err(e)),
                };
                let bytes = &self.bytes[..n];
                sum.add(bytes);
                let packer = &mut self.packer;
                self.out
                    .put(|w| packer.bytes(w, bytes))
                    .map_err(|e| Quit::saying(12, "token.c(677)", format!("rsync: cannot pack data: {e}")))?;
                n
            };
            if n == 0 {
                break;
            }
            done += n as u64;
            self.literal += n as u64;
            self.out.bulk()?;
            if done <= size {
                if let Some(report) = &mut self.report {
                    report.progress(self.say, done, size);
                }
            }
        }
        Ok(Ok(done))
    }
    /// Send what differs from the old file, which is an OTHER one than the one that is written.
    fn compared(
        &mut self, data: &mut File, size: u64, other: bool, sum: &mut Running,
    ) -> Result<io::Result<u64>, Quit> {
        let (out, packer) = (self.out, &mut self.packer);
        let (mut literal, mut matched) = (0, 0);
        let mut report = self.report.as_deref_mut();
        let say = self.say;
        let aloud = self.o.debug.has(debug::DELTASUM, 2);
        if aloud {
            let block = self.sums.head.block;
            say.line(format_args!("built hash table\nhash search b={block} len={size}"));
        }
        let mut last = 0;
        let mut tell = |part: Part<'_>| -> Result<(), Quit> {
            let result = match part {
                Part::Bytes(bytes) => {
                    literal += bytes.len() as u64;
                    out.put(|w| packer.bytes(w, bytes))
                }
                Part::Block(n, bytes) => {
                    if aloud {
                        let (at, len) = (literal + matched, bytes.len());
                        say.line(format_args!("match at {at} last_match={last} j={n} len={len} n={}", at - last));
                        last = at + len as u64;
                    }
                    matched += bytes.len() as u64;
                    out.put(|w| packer.block(w, n, bytes))
                }
            };
            result.map_err(|e| Quit::saying(12, "token.c(677)", format!("rsync: cannot pack data: {e}")))?;
            if let Some(report) = &mut report {
                if literal + matched <= size {
                    report.progress(say, literal + matched, size);
                }
            }
            out.bulk()
        };
        // In place, a block can only be used as long as it was not written over.
        let in_place = self.o.inplace && !other;
        let result = delta::compare(data, &self.sums, self.a, in_place, sum, &mut self.hits, &mut tell)?;
        if aloud {
            say.line("done hash search");
        }
        self.literal += literal;
        self.matched += matched;
        Ok(result.map(|()| literal + matched))
    }
}
/// The name of a source as `%f` shows it.
fn shown_source(prefix: &[u8], name: &[u8]) -> Vec<u8> {
    let parts = prefix.split(|b| *b == b'/').filter(|part| !matches!(*part, b"" | b"."));
    parts.chain([name]).collect::<Vec<_>>().join(&b'/')
}
