//! What the client prints: a line for each change, how far a copy is, and the numbers at the end.
use crate::{
    files::File,
    human::{human, human_part},
    info,
    options::Options,
    say::Say,
    time,
};
use bu_rsync::{list, plan::{Agreed, Sum}};
use std::{collections::HashMap, time::Instant};

/// The bits of an item's flags.
pub mod item {
    pub const ATIME: u16 = 0x0001;
    /// The content, by --checksum, or the target of a link, or a device number.
    pub const CONTENT: u16 = 0x0002;
    pub const SIZE: u16 = 0x0004;
    pub const TIME: u16 = 0x0008;
    pub const MODE: u16 = 0x0010;
    pub const USER: u16 = 0x0020;
    pub const GROUP: u16 = 0x0040;
    pub const ACL: u16 = 0x0080;
    pub const XATTR: u16 = 0x0100;
    /// A byte says which file is the old one.
    pub const BASE: u16 = 0x0800;
    pub const NAMED: u16 = 0x1000;
    pub const NEW: u16 = 0x2000;
    pub const LOCAL: u16 = 0x4000;
    pub const DATA: u16 = 0x8000;
    /// Those that say that something is not as it was.
    pub const CHANGE: u16 = 0x01ff | NEW | LOCAL | DATA;
}

/// Whether FORMAT has the escape LETTER.
pub fn has(format: Option<&[u8]>, letter: u8) -> bool {
    let mut rest = format.unwrap_or_default().iter();
    while rest.any(|b| *b == b'%') {
        if rest.find(|b| !matches!(b, b'-' | b'\'' | b'0'..=b'9')) == Some(&letter) {
            return true;
        }
    }
    false
}

/// One line of what changed.
pub struct Line<'a> {
    /// `None` for something that was deleted.
    pub file: Option<&'a File>,
    pub flags: u16,
    pub name: &'a [u8],
    /// The name of the source, from where the program was started.
    pub source: &'a [u8],
    pub target: &'a [u8],
    /// The file that this one is a hard link to.
    pub linked: Option<&'a [u8]>,
    pub sum: &'a [u8],
    /// The bytes that crossed for this file, and those that were its sums.
    pub crossed: u64,
    pub sums: u64,
}

/// The signals that ask for a line about the progress.
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
pub const ASKING: &[i32] = &[bu_sys::signal::SIGVTALRM, bu_sys::signal::SIGINFO];
#[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
pub const ASKING: &[i32] = &[bu_sys::signal::SIGVTALRM];

/// Where a file is that got its data, or a link to it.
#[derive(Clone, Copy)]
pub enum Put {
    There,
    /// It waits for the end, with --delay-updates. This is its index.
    Waits(i32),
    Nowhere,
}
/// A line for the log about a file that waits.
struct Held {
    file: Option<File>,
    flags: u16,
    name: Vec<u8>,
    source: Vec<u8>,
    target: Vec<u8>,
    linked: Option<Vec<u8>>,
    sum: Vec<u8>,
    crossed: u64,
    sums: u64,
}
impl Held {
    fn new(line: &Line<'_>) -> Self {
        Self {
            file: line.file.cloned(),
            flags: line.flags,
            name: line.name.to_vec(),
            source: line.source.to_vec(),
            target: line.target.to_vec(),
            linked: line.linked.map(<[u8]>::to_vec),
            sum: line.sum.to_vec(),
            crossed: line.crossed,
            sums: line.sums,
        }
    }
    fn line(&self) -> Line<'_> {
        Line {
            file: self.file.as_ref(),
            flags: self.flags,
            name: &self.name,
            source: &self.source,
            target: &self.target,
            linked: self.linked.as_deref(),
            sum: &self.sum,
            crossed: self.crossed,
            sums: self.sums,
        }
    }
}

pub struct Report {
    /// The client sends to another computer.
    push: bool,
    sends: bool,
    times: bool,
    link_times: bool,
    /// Whether the list has owners and groups.
    owners: (bool, bool),
    format: Option<Vec<u8>>,
    /// The format has numbers that are only known behind the copy.
    late: bool,
    log: Option<Vec<u8>>,
    itemize: u8,
    names: u8,
    deletions: u8,
    progress: u8,
    pub stats: Stats,
    /// The bytes of the sum of a file.
    sum_size: usize,
    /// The sum is a number, whose lowest byte comes first.
    number: bool,
    level: u8,
    began: Instant,
    /// When the current file, or all of them, began, and when a line was last printed.
    since: Instant,
    shown: Option<(Instant, u64)>,
    /// How many files were behind the last one that was told of.
    left: usize,
    copied: u64,
    /// The length of the open line.
    wide: usize,
    /// How many signals asked for the progress until now.
    asked: u32,
    /// The other side does not say what changes.
    old: bool,
    /// The folder in a daemon's module that the names of a receiver are in, with a slash behind it.
    under: Vec<u8>,
    held: HashMap<i32, Held>,
    /// Whether a file that waited came to its place, by its index, if that was ahead of its line.
    settled: HashMap<i32, bool>,
}
impl Report {
    /// One that knows names alone, for a server in 27 and 28.
    pub fn plain(o: &Options) -> Self {
        Self { itemize: 0, format: None, ..Self::new(o, false, true, false) }
    }
    pub fn new(o: &Options, sends: bool, remote: bool, log: bool) -> Self {
        let named = o.info[info::NAME] > 0;
        let format = match &o.out_format {
            Some(format) => Some(format.clone()),
            None if o.itemize > 0 => Some(b"%i %n%L".to_vec()),
            None => named.then(|| b"%n%L".to_vec()),
        };
        let log = log.then(|| o.log_format.clone().unwrap_or_else(|| b"%i %n%L".to_vec()));
        let itemize = if has(format.as_deref(), b'i') { o.itemize.max(1) } else { 0 };
        // What is known when a file was copied. A receiver may not give it the mode that it came with, but with
        // the progress of a file there is something to say ahead of it.
        let by_mode = !sends && o.info[info::PROGRESS] == 0;
        let late = [b'b', b'c', b'C'].iter().chain(by_mode.then_some(&b'B')).any(|letter| has(format.as_deref(), *letter));
        Self {
            push: sends && remote,
            sends,
            times: o.times,
            link_times: true,
            owners: (o.owner, o.group),
            format,
            late,
            log: log.filter(|format| !format.is_empty()),
            itemize,
            names: o.info[info::NAME],
            deletions: o.info[info::DEL],
            progress: o.info[info::PROGRESS],
            stats: Stats::default(),
            sum_size: 16,
            number: false,
            level: o.human.unwrap_or(1),
            began: Instant::now(),
            since: Instant::now(),
            shown: None,
            wide: 0,
            asked: 0,
            old: false,
            under: Vec::new(),
            held: HashMap::new(),
            settled: HashMap::new(),
            left: usize::MAX,
            copied: 0,
        }
    }
    /// What a server puts in its own log file. It shows nothing itself, but the names that a receiver tells in 27 and 28.
    pub fn of_server(o: &Options, a: &Agreed, sends: bool) -> Self {
        let mut it = Self::new(o, sends, true, !o.dry);
        (it.format, it.names, it.deletions, it.progress, it.late) = (None, 0, 0, 0, false);
        it.agreed(a.protocol);
        it.sums_are(a.sum);
        if it.old && !sends {
            (it.itemize, it.names) = (0, o.info[info::NAME]);
        }
        it
    }
    pub fn sums_are(&mut self, sum: Sum) {
        (self.sum_size, self.number) = (sum.size(), matches!(sum, Sum::Xxh64 | Sum::Xxh3 | Sum::Xxh128));
    }
    /// The names in the log begin at the module, and the destination is the folder PATH in it.
    pub fn under(&mut self, path: &[u8]) {
        let way = crate::source::absolute(path);
        self.under = way.strip_prefix(b"/").filter(|way| !way.is_empty()).map_or_else(Vec::new, |way| [way, b"/"].concat());
    }
    /// What there is to tell of depends on the PROTOCOL.
    pub fn agreed(&mut self, protocol: i32) {
        self.old = protocol < 29;
        self.link_times &= protocol >= if self.sends { 30 } else { 29 };
    }
    /// Say what was deleted.
    pub fn deleted(&mut self, say: &Say, name: &[u8]) {
        let line = Line {
            file: None, flags: 0, name, source: name.strip_suffix(b"/").unwrap_or(name), target: b"", linked: None, sum: b"", crossed: 0, sums: 0,
        };
        let shown = say.name(name);
        self.close(say);
        match &self.format {
            Some(format) if has(Some(format), b'i') || has(Some(format), b'o') => {
                say.show(&self.text(format, &line, &|name| say.name(name).into_owned()));
            }
            None if self.deletions == 0 => {}
            _ => say.show(&[b"deleting ", &shown[..], b"\n"].concat()),
        }
        if let Some(format) = &self.log {
            self.log(format, &line, say);
        }
    }
    /// Whether an item with FLAGS is worth a line for the user.
    fn tells(&self, file: &File, line: &Line<'_>) -> bool {
        let flags = line.flags;
        if flags & item::CHANGE & !item::LOCAL == 0 && line.linked.is_none_or(<[u8]>::is_empty) {
            return self.itemize > 1 || self.names > 1 && self.itemize > 0;
        }
        // The receiver itself says the name of another file whose attributes changed, with -vv.
        self.itemize > 0
            || file.is_folder()
            || flags & (item::DATA | item::LOCAL | item::NEW) != 0
    }
    /// A file, or another thing, is about to be done.
    pub fn before(&mut self, say: &Say, line: &Line<'_>) {
        let Some(file) = line.file else { return };
        self.count(file, line.flags);
        if self.progress == 1 {
            self.since = Instant::now();
        }
        if !self.tells(file, line) {
            return;
        }
        if self.format.is_some() {
            self.close(say);
        }
        match &self.format {
            Some(format) if !self.late => say.show(&self.text(format, line, &|name| say.name(name).into_owned())),
            Some(_) if self.progress == 1 && line.flags & item::DATA != 0 => {
                say.show(&[&say.name(line.name)[..], b"\n"].concat());
            }
            _ => {}
        }
    }
    /// The same for the receiving side below 29, whose sender hears only of files with data.
    pub fn by_receiver(&mut self, say: &Say, line: &Line<'_>, put: Put) {
        let Some(file) = line.file else { return };
        self.count(file, line.flags);
        if self.tells(file, line) {
            self.close(say);
            let format = self.format.as_deref().filter(|format| has(Some(format), b'i'));
            if let Some(format) = format.or((self.names > 0).then_some(b"%n%L")) {
                say.show(&self.text(format, line, &|name| say.name(name).into_owned()));
            }
        }
        if self.log.as_ref().is_some_and(|format| has(Some(format), b'i') && self.tells(file, line)) {
            self.log_put(say, line, put);
        }
    }
    /// It was done, and the file is PUT somewhere.
    pub fn after(&mut self, say: &Say, line: &Line<'_>, put: Put) {
        let Some(file) = line.file else { return };
        if self.late && self.tells(file, line) {
            self.close(say);
            if let Some(format) = &self.format {
                say.show(&self.text(format, line, &|name| say.name(name).into_owned()));
            }
        }
        if self.log.as_ref().is_some_and(|format| line.flags & item::DATA != 0 || has(Some(format), b'i') && self.tells(file, line)) {
            self.log_put(say, line, put);
        }
    }
    /// The log names a file only once it is in its place.
    fn log_put(&mut self, say: &Say, line: &Line<'_>, put: Put) {
        let there = match put {
            Put::There => true,
            Put::Nowhere => false,
            Put::Waits(index) => match self.settled.remove(&index) {
                Some(there) => there,
                None => return drop(self.held.insert(index, Held::new(line))),
            },
        };
        if let Some(format) = self.log.as_ref().filter(|_| there) {
            self.log(format, line, say);
        }
    }
    /// The file with INDEX does not wait any more, and is THERE or not. The sender's word of it can still be on its way.
    pub fn settle(&mut self, say: &Say, index: i32, there: bool) {
        let Some(format) = &self.log else { return };
        match self.held.remove(&index) {
            Some(held) if there => self.log(format, &held.line(), say),
            Some(_) => {}
            None => drop(self.settled.insert(index, there)),
        }
    }
    /// In the log file bytes that are no text stay as they are.
    fn log(&self, format: &[u8], line: &Line<'_>, say: &Say) {
        say.log(&self.text(format, line, &|name| crate::say::shown(name, true).into_owned()));
    }
    fn count(&mut self, file: &File, flags: u16) {
        let stats = &mut self.stats;
        if flags & item::NEW != 0 {
            stats.created.add(file.kind());
        }
        if flags & item::DATA != 0 {
            stats.sent += 1;
            stats.sent_size = stats.sent_size.saturating_add(file.size.unsigned_abs());
        }
    }
    /// The eleven characters of `%i`.
    fn changes(&self, file: &File, flags: u16) -> [u8; 11] {
        let mut out = *b".f.........";
        if self.old && flags & item::DATA != 0 {
            return if self.push { *b"<f?????????" } else { *b">f?????????" };
        }
        out[0] = match () {
            () if flags & item::DATA != 0 => if self.push { b'<' } else { b'>' },
            () if flags & item::LOCAL == 0 => b'.',
            () if flags & item::NAMED != 0 => b'h',
            () => b'c',
        };
        out[1] = match file.kind() {
            list::FOLDER => b'd',
            list::LINK => b'L',
            list::CHAR | list::BLOCK => b'D',
            list::PIPE | list::SOCKET => b'S',
            _ => b'f',
        };
        if flags & item::NEW != 0 {
            out[2..].fill(b'+');
            return out;
        }
        let kept = self.times && (self.link_times || !file.is_link());
        let marks = [
            (item::CONTENT, b'c'), (item::SIZE, b's'), (item::TIME, if kept { b't' } else { b'T' }), (item::MODE, b'p'),
            (item::USER, b'o'), (item::GROUP, b'g'), (item::ATIME, b'u'), (item::ACL, b'a'), (item::XATTR, b'x'),
        ];
        for (at, (bit, letter)) in marks.into_iter().enumerate() {
            if flags & bit != 0 {
                out[at + 2] = letter;
            }
        }
        if matches!(out[0], b'.' | b'h' | b'c') && out[2..].iter().all(|b| *b == b'.') {
            out[2..].fill(b' ');
        }
        out
    }
    fn text(&self, format: &[u8], line: &Line<'_>, shown: &dyn Fn(&[u8]) -> Vec<u8>) -> Vec<u8> {
        let mut out = Vec::new();
        let mut at = 0;
        while at < format.len() {
            if format[at] != b'%' {
                out.push(format[at]);
                at += 1;
                continue;
            }
            let start = at;
            at += 1;
            let mut level = 0;
            while format.get(at) == Some(&b'\'') {
                (level, at) = (level + 1, at + 1);
            }
            let left = format.get(at) == Some(&b'-');
            at += usize::from(left);
            let mut width = 0_usize;
            while let Some(digit) = format.get(at).filter(|b| b.is_ascii_digit()) {
                width = (width * 10 + usize::from(digit - b'0')).min(1000);
                at += 1;
            }
            let value = format.get(at).and_then(|letter| self.escape(*letter, line, shown, level));
            let Some(value) = value else {
                // It stands there as it was written.
                out.extend_from_slice(&format[start..at]);
                continue;
            };
            at += 1;
            let room = width.saturating_sub(value.len());
            if !left {
                out.resize(out.len() + room, b' ');
            }
            out.extend_from_slice(&value);
            if left {
                out.resize(out.len() + room, b' ');
            }
        }
        out.push(b'\n');
        out
    }
    fn escape(&self, letter: u8, line: &Line<'_>, shown: &dyn Fn(&[u8]) -> Vec<u8>, level: u8) -> Option<Vec<u8>> {
        let number = |n: i64| human(n, level).into_bytes();
        let file = line.file;
        Some(match letter {
            b'i' => match file {
                Some(file) => self.changes(file, line.flags).to_vec(),
                None => b"*deleting  ".to_vec(),
            },
            b'n' => shown(line.name),
            b'f' => shown(&[&self.under, line.source].concat()),
            b'L' => match (line.linked.filter(|name| !name.is_empty()), file) {
                (Some(name), _) => [b" => ", &shown(name)[..]].concat(),
                (None, Some(file)) if file.is_link() && !line.target.is_empty() => {
                    [b" -> ", &shown(line.target)[..]].concat()
                }
                _ => Vec::new(),
            },
            b'l' => number(file.map_or(0, |file| file.size)),
            b'b' => number(line.crossed as i64),
            b'c' => number(line.sums as i64),
            b'C' => {
                let hex = |b: &u8| format!("{b:02x}").into_bytes();
                // A sum that is a number begins with its highest digit.
                let mut text: Vec<u8> = if self.number { line.sum.iter().rev().flat_map(hex).collect() } else { line.sum.iter().flat_map(hex).collect() };
                text.resize(text.len().max(self.sum_size * 2), b' ');
                text
            }
            b'o' => match (file, self.sends) {
                (None, _) => b"del.".to_vec(),
                (_, true) => b"send".to_vec(),
                (_, false) => b"recv".to_vec(),
            },
            b'M' => time::local(file.map_or(0, |file| file.time), '-').into_bytes(),
            b't' => time::local(time::now(), ' ').into_bytes(),
            b'p' => std::process::id().to_string().into_bytes(),
            b'B' => permissions(file.map_or(0, |file| file.mode)).as_bytes()[1..].to_vec(),
            b'U' => file.filter(|_| self.owners.0).map_or(0, |file| file.uid).to_string().into_bytes(),
            b'G' if !self.owners.1 => b"DEFAULT".to_vec(),
            b'G' => file.map_or(0, |file| file.gid).to_string().into_bytes(),
            b'%' => b"%".to_vec(),
            b'a' | b'h' | b'm' | b'P' | b'u' => {
                let guest = crate::guest::get()?;
                shown(match letter {
                    b'a' => &guest.address,
                    b'h' => &guest.host,
                    b'm' => &guest.module,
                    b'P' => &guest.path,
                    _ => &guest.user,
                })
            }
            _ => return None,
        })
    }

    /// DONE bytes of a file of SIZE bytes are copied.
    pub fn progress(&mut self, say: &Say, done: u64, size: u64) {
        if self.progress == 0 {
            return;
        }
        let (done, size) = match self.progress {
            1 => (done, size),
            _ => (self.stats.before.saturating_add(done), self.stats.size),
        };
        let now = Instant::now();
        match self.shown {
            Some((last, _)) if now.duration_since(last).as_millis() < 1000 => return,
            _ => {}
        }
        // The rate is that of the last second, or of all if there was no line before.
        let (since, from) = self.shown.unwrap_or((self.since, 0));
        let seconds = now.duration_since(since).as_millis() as f64 / 1000.0;
        let rate = if seconds > 0.0 { done.saturating_sub(from) as f64 / seconds } else { 0.0 };
        let left = if rate > 0.0 { size.saturating_sub(done) as f64 / rate } else { 0.0 };
        self.shown = Some((now, done));
        let line = self.bar(done, size, rate, left);
        say.show(format!("{line}  ").as_bytes());
        say.flush_if_seen();
    }
    /// A line about all files stays open. End it before another one.
    fn close(&mut self, say: &Say) {
        if self.progress > 1 {
            say.close();
        }
    }
    fn bar(&self, done: u64, size: u64, rate: f64, seconds: f64) -> String {
        let percent = if done >= size { 100 } else { done.saturating_mul(100) / size.max(1) };
        let rate = rate / 1024.0;
        let (rate, unit) = match rate {
            _ if rate > 1024.0 * 1024.0 => (rate / 1024.0 / 1024.0, "GB/s"),
            _ if rate > 1024.0 => (rate / 1024.0, "MB/s"),
            _ => (rate, "kB/s"),
        };
        let time = if seconds < 9999.0 * 3600.0 {
            let n = seconds as u64;
            format!("{:4}:{:02}:{:02}", n / 3600, n / 60 % 60, n % 60)
        } else {
            "  ??:??:??".to_owned()
        };
        format!("\r{:>15} {percent:3}% {rate:7.2}{unit} {time}", human(done as i64, self.level))
    }
    /// The file NAME of SIZE bytes is copied. LEFT of ALL files are still to look at, and MORE lists may come.
    pub fn copied(&mut self, say: &Say, name: &[u8], size: u64, left: usize, all: usize, more: bool) {
        self.stats.before = self.stats.before.saturating_add(size);
        self.copied += 1;
        if self.progress > 0 {
            self.line(say, size, left, all, more);
            return;
        }
        let asked = ASKING.iter().map(|signal| bu_sys::handlers::caught(*signal)).fold(0, u32::wrapping_add);
        if asked != std::mem::replace(&mut self.asked, asked) {
            if self.format.is_none() {
                say.show(&[&say.name(name)[..], b"\n"].concat());
            }
            self.progress = 2;
            self.line(say, size, left, all, more);
            self.close(say);
            (self.progress, self.shown, self.wide) = (0, None, 0);
        }
    }
    /// A list is done, or a round of files.
    pub fn round(&mut self, say: &Say, left: usize, all: usize, more: bool) {
        if self.progress > 1 {
            self.line(say, 0, left.min(self.left), all, more);
        }
    }
    fn line(&mut self, say: &Say, size: u64, left: usize, all: usize, more: bool) {
        self.left = left;
        let (done, whole) = match self.progress {
            1 => (size, size),
            _ => (self.stats.before, self.stats.size),
        };
        let seconds = self.since.elapsed().as_millis() as f64 / 1000.0;
        let line = self.bar(done, whole, if seconds > 0.0 { done as f64 / seconds } else { 0.0 }, seconds);
        let word = if more { "ir" } else { "to" };
        let end = if self.progress == 1 { "\n" } else { "" };
        let mut line = format!("{line} (xfr#{}, {word}-chk={left}/{all})", self.copied);
        if self.progress > 1 {
            let length = line.len();
            // What is left of a longer line has to go.
            line.extend(std::iter::repeat_n(' ', self.wide.saturating_sub(length)));
            self.wide = length;
        }
        line += end;
        say.show(line.as_bytes());
        say.flush_if_seen();
        self.shown = if self.progress > 1 { Some((Instant::now(), done)) } else { None };
    }

    /// The end of all output.
    pub fn end(&mut self, say: &Say, o: &Options, protocol: i32) {
        self.close(say);
        let level = o.info[info::STATS];
        let s = &self.stats;
        let number = |n: u64| human(n as i64, self.level);
        if level > 1 {
            let mut text = format!("\nNumber of files: {}\n", s.files.text(self.level));
            if protocol >= 29 {
                text += &format!("Number of created files: {}\n", s.created.text(self.level));
            }
            if protocol >= 31 {
                text += &format!("Number of deleted files: {}\n", s.deleted.text(self.level));
            }
            text += &format!("Number of regular files transferred: {}\n", number(s.sent));
            text += &format!("Total file size: {} bytes\n", number(s.size));
            text += &format!("Total transferred file size: {} bytes\n", number(s.sent_size));
            text += &format!("Literal data: {} bytes\nMatched data: {} bytes\n", number(s.literal), number(s.matched));
            text += &format!("File list size: {}\n", number(s.list_size));
            if let Some((made, told)) = s.list_times {
                let part = |ms: u64| format!("{}.{:03}", human((ms / 1000) as i64, self.level), ms % 1000);
                text += &format!("File list generation time: {} seconds\n", part(made));
                text += &format!("File list transfer time: {} seconds\n", part(told));
            }
            text += &format!("Total bytes sent: {}\nTotal bytes received: {}\n", number(s.written), number(s.read));
            say.info(text.as_bytes());
        }
        if level > 0 {
            let all = s.written + s.read;
            let rate = human_part(all as f64 / (self.began.elapsed().as_secs() as f64 + 0.5), self.level);
            let (written, read) = (number(s.written), number(s.read));
            say.show(b"\n");
            say.line(format!("sent {written} bytes  received {read} bytes  {rate} bytes/sec"));
            let speedup = human_part(s.size as f64 / all.max(1) as f64, self.level);
            let dry = if o.only_batch { " (BATCH ONLY)" } else if o.dry { " (DRY RUN)" } else { "" };
            say.line(format!("total size is {}  speedup is {speedup}{dry}", number(s.size)));
        } else {
            self.log_end(say);
        }
    }
    /// The last line of a log file.
    pub fn log_end(&self, say: &Say) {
        let s = &self.stats;
        say.log(format!("sent {} bytes  received {} bytes  total size {}", s.written, s.read, s.size).as_bytes());
    }
}

/// How many of each kind.
#[derive(Clone, Copy, Debug, Default)]
pub struct Kinds(pub [u64; 5]);
impl Kinds {
    /// Regular files, folders, links, devices, and others.
    fn at(kind: u32) -> usize {
        match kind {
            list::FILE => 0,
            list::FOLDER => 1,
            list::LINK => 2,
            list::CHAR | list::BLOCK => 3,
            _ => 4,
        }
    }
    pub fn add(&mut self, kind: u32) {
        self.0[Self::at(kind)] += 1;
    }
    pub fn all(&self) -> u64 {
        self.0.iter().sum()
    }
    fn text(&self, level: u8) -> String {
        let parts: Vec<String> = std::iter::zip(["reg", "dir", "link", "dev", "special"], self.0)
            .filter(|(_, n)| *n > 0)
            .map(|(name, n)| format!("{name}: {}", human(n as i64, level)))
            .collect();
        let all = human(self.all() as i64, level);
        if parts.is_empty() { all } else { format!("{all} ({})", parts.join(", ")) }
    }
}
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub files: Kinds,
    pub created: Kinds,
    pub deleted: Kinds,
    /// Regular files whose data was sent, and their size.
    pub sent: u64,
    pub sent_size: u64,
    pub size: u64,
    pub literal: u64,
    pub matched: u64,
    pub list_size: u64,
    /// The milliseconds that making the list and sending it took.
    pub list_times: Option<(u64, u64)>,
    pub written: u64,
    pub read: u64,
    /// The size of the files that are done.
    before: u64,
}
impl Stats {
    /// Count an entry of the list.
    pub fn listed(&mut self, file: &File) {
        self.files.add(file.kind());
        if file.is_file() || file.is_link() {
            // Files with holes can say that they are larger than all disks.
            self.size = self.size.saturating_add(file.size.unsigned_abs());
        }
    }
}
/// The type and the permissions, as ls(1) writes them.
pub fn permissions(mode: u32) -> String {
    let kind = match mode & list::KIND {
        list::FOLDER => 'd',
        list::LINK => 'l',
        list::CHAR => 'c',
        list::BLOCK => 'b',
        list::PIPE => 'p',
        list::SOCKET => 's',
        _ => '-',
    };
    let mut out = String::from(kind);
    for (shift, special, set, unset) in [(6, 0o4000, 's', 'S'), (3, 0o2000, 's', 'S'), (0, 0o1000, 't', 'T')] {
        let bits = mode >> shift & 7;
        out.push(if bits & 4 != 0 { 'r' } else { '-' });
        out.push(if bits & 2 != 0 { 'w' } else { '-' });
        out.push(match (mode & special != 0, bits & 1 != 0) {
            (true, true) => set,
            (true, false) => unset,
            (false, true) => 'x',
            (false, false) => '-',
        });
    }
    out
}
