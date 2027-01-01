//! A channel: what came from a program or a socket and nobody took yet, what still has to go
//! there, and where one message ends and the next one starts. Vim's reference manual,
//! channel.txt.
//!
//! No descriptor here ever keeps the editor waiting: each is read and written only as far as
//! that goes at once, and only so much is kept that whoever writes has to wait then.
use crate::{builtin::of_line, json, texts::about, value::Value, Result};
use std::{
    cell::RefCell,
    collections::VecDeque,
    fs::File,
    io::{ErrorKind, Read, Write},
    os::fd::OwnedFd,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

/// Local bounds for what one part keeps that nobody took: so many bytes, as they came and in
/// messages that were taken apart, and so many of these, which are larger then.
const MOST_KEPT: (usize, usize) = (64 << 20, 1 << 16);
/// The most that one part reads at a time, so that the others have their turn.
const TURN: usize = 1 << 20;
/// The longest head that a message of the Language Server Protocol has.
const MOST_HEAD: usize = 1 << 16;
/// A word or a number that is the last thing there is whole after so long without another byte.
const PAUSE: Duration = Duration::from_millis(100);
/// A message that is not whole is none after so long without a byte of it.
const LULL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Mode {
    Lines,
    Raw,
    Json,
    Js,
    Lsp,
}
impl Mode {
    pub(crate) fn of(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"nl" => Self::Lines,
            b"raw" => Self::Raw,
            b"json" => Self::Json,
            b"js" => Self::Js,
            b"lsp" => Self::Lsp,
            _ => return None,
        })
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Lines => "NL",
            Self::Raw => "RAW",
            Self::Json => "JSON",
            Self::Js => "JS",
            Self::Lsp => "LSP",
        }
    }
    /// Whether its messages are values.
    pub(crate) fn has_values(self) -> bool {
        matches!(self, Self::Json | Self::Js | Self::Lsp)
    }
}

/// The parts of a channel, in the order of their places.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Which {
    Socket,
    Out,
    Err,
    In,
}
pub(crate) const PARTS: [(Which, &str); 4] = [
    (Which::Socket, "sock"),
    (Which::Out, "out"),
    (Which::Err, "err"),
    (Which::In, "in"),
];

/// Where the lines of a buffer go that a program reads.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Feed {
    pub buffer: usize,
    /// The row that is sent next: each one that has another one below it.
    pub next: usize,
}

/// How far the end of a value was looked for.
#[derive(Clone, Copy, Debug, Default)]
struct Scan {
    /// For the Language Server Protocol, where that end is, once the head says so.
    at: usize,
    depth: usize,
    quote: u8,
    escaped: bool,
    /// The value is too large: its start was dropped, and the rest of it is when it comes.
    lost: bool,
}

#[derive(Debug)]
pub(crate) struct Part {
    /// Whether the channel has it.
    pub used: bool,
    pub mode: Mode,
    /// How long it is waited for a message, in milliseconds.
    pub timeout: i64,
    /// What it is connected with.
    pub io: &'static str,
    pub callback: Option<Value>,
    reads: Option<Rc<File>>,
    writes: Option<Rc<File>>,
    held: Vec<u8>,
    /// So much of it is done with.
    from: usize,
    scan: Scan,
    /// When a byte came last.
    since: Instant,
    /// The messages that were taken apart already, each with how many bytes it came in.
    values: VecDeque<(Value, usize)>,
    /// So many of them, from the first one on, stay only for a script to read. The others came
    /// while one waited for something else, and were not looked at.
    seen: usize,
    /// The bytes of all of these.
    taken: usize,
    /// The bounds of both, in bytes and in messages.
    pub most: (usize, usize),
    /// Nobody reads, and what finds no room is dropped, so that the program goes on.
    pub spills: bool,
    /// A line was dropped up to here, and the rest of it is when it comes.
    cut: bool,
    /// Who waits for the answer to which message.
    pub asked: Vec<(i64, Value)>,
    queue: Vec<u8>,
    sent: usize,
    /// Nothing comes after what is in the queue.
    ends: bool,
    pub buffer: Option<usize>,
    /// Whether the buffer is one that only this changes.
    pub fixed: bool,
    /// Whether something was put into it.
    pub laid: bool,
    pub feed: Option<Feed>,
    /// It is the terminal that a file shows, which has this number.
    pub screen: Option<usize>,
}
impl Part {
    fn new() -> Self {
        Self {
            used: false,
            mode: Mode::Lines,
            timeout: 2000,
            io: "pipe",
            callback: None,
            reads: None,
            writes: None,
            held: Vec::new(),
            from: 0,
            scan: Scan::default(),
            since: Instant::now(),
            values: VecDeque::new(),
            seen: 0,
            taken: 0,
            most: MOST_KEPT,
            spills: false,
            cut: false,
            asked: Vec::new(),
            queue: Vec::new(),
            sent: 0,
            ends: false,
            buffer: None,
            fixed: false,
            laid: false,
            feed: None,
            screen: None,
        }
    }
    pub(crate) fn is_open(&self) -> bool {
        self.reads.is_some() || self.writes.is_some()
    }
    pub(crate) fn reads(&self) -> bool {
        self.reads.is_some()
    }
    pub(crate) fn writes(&self) -> bool {
        self.writes.is_some() && !self.ends
    }
    pub(crate) fn has_more(&self) -> bool {
        self.from < self.held.len() || !self.values.is_empty()
    }
    /// Whether there is room for more bytes as they come.
    pub(crate) fn has_room(&self) -> bool {
        self.held.len() - self.from < self.most.0
    }
    /// Keep a message for whoever reads it later, "seen" where that can only be a script.
    /// Without room it is dropped, but for the first answer to a question.
    pub(crate) fn hold(&mut self, value: Value, size: usize, seen: bool) {
        // One with others behind it that nobody looked at had its room before.
        let had = seen && self.values.len() > self.seen;
        let fits = self.taken < self.most.0 && self.values.len() < self.most.1;
        if !had && !fits && !self.answers(&value) {
            return;
        }
        self.taken += size;
        match seen {
            true => {
                self.values.insert(self.seen, (value, size));
                self.seen += 1;
            }
            false => self.values.push_back((value, size)),
        }
    }
    /// Whether it is the answer to a question that has none among those that are kept.
    fn answers(&self, value: &Value) -> bool {
        let id = |value: &Value| super::split(value, self.mode == Mode::Lsp).map(|(id, _)| id);
        let own = id(value);
        self.asked.iter().any(|(asked, _)| Some(*asked) == own)
            && !self.values.iter().any(|(value, _)| id(value) == own)
    }
    /// Take the next one that nobody looked at.
    pub(crate) fn unseen(&mut self) -> Result<Option<(Value, usize)>> {
        match self.values.remove(self.seen) {
            Some(next) => {
                self.taken -= next.1;
                Ok(Some(next))
            }
            None => self.new_value(),
        }
    }
    /// Take the first message out of those that were kept that fits.
    pub(crate) fn kept(&mut self, fits: impl Fn(&Value) -> bool) -> Option<(Value, usize)> {
        let at = self.values.iter().position(|(value, _)| fits(value))?;
        let kept = self.values.remove(at)?;
        self.taken -= kept.1;
        self.seen -= usize::from(at < self.seen);
        Some(kept)
    }
    /// The same for the next one that comes, while those before it are kept.
    pub(crate) fn next_kept(&mut self, fits: impl Fn(&Value) -> bool) -> Result<Option<Value>> {
        while let Some((value, size)) = self.new_value()? {
            if fits(&value) {
                return Ok(Some(value));
            }
            self.hold(value, size, false);
        }
        Ok(None)
    }
    pub(crate) fn forget_values(&mut self) {
        (self.values, self.seen, self.taken) = (VecDeque::new(), 0, 0);
    }
    fn rest(&self) -> &[u8] {
        &self.held[self.from..]
    }
    pub(crate) fn status(&self) -> &'static str {
        match self.is_open() {
            true => "open",
            false if self.has_more() => "buffered",
            false => "closed",
        }
    }
    fn keep(&mut self, mut data: &[u8]) {
        let lines = self.mode == Mode::Lines;
        if !self.has_room() && self.spills {
            if lines {
                // The line that is cut here ends here.
                if !self.cut && !self.held.ends_with(b"\n") {
                    self.held.push(b'\n');
                }
                self.cut = !data.ends_with(b"\n");
            }
            return;
        }
        if std::mem::take(&mut self.cut) && lines {
            let end = data.iter().position(|&b| b == b'\n');
            self.cut = end.is_none();
            data = end.map_or(b"", |at| &data[at + 1..]);
        }
        if self.from > 0 && self.from * 2 >= self.held.len() {
            self.held.drain(..self.from);
            self.from = 0;
        }
        self.held.extend_from_slice(data);
        self.since = Instant::now();
    }
    fn skip(&mut self, count: usize) -> Vec<u8> {
        let part = self.rest()[..count].to_vec();
        self.from += count;
        self.scan = Scan::default();
        // Somebody reads again.
        self.spills = false;
        if self.from == self.held.len() {
            (self.held, self.from) = (Vec::new(), 0);
        }
        part
    }
    /// Have some text as if it had come.
    pub(crate) fn take(&mut self, data: &[u8]) {
        self.keep(data);
    }
    /// Read what is there. Returns whether something changed.
    fn read(&mut self, block: &mut [u8]) -> bool {
        let Some(file) = self.reads.clone() else {
            return false;
        };
        let (mut file, mut count, mut changed) = (&*file, 0, false);
        while count < TURN && (self.has_room() || self.spills) {
            match file.read(block) {
                Ok(n) if n > 0 => {
                    self.keep(&block[..n]);
                    (count, changed) = (count + n, true);
                    // Less than what fits is all that was there.
                    if n < block.len() {
                        break;
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if self.scan.lost && self.since.elapsed() >= LULL {
                        // What comes later is no part of the value that was dropped.
                        self.scan = Scan::default();
                    }
                    break;
                }
                // A terminal whose program is gone has an error for an end.
                Ok(_) | Err(_) => {
                    self.reads = None;
                    // What a socket or a terminal took is lost once it is closed.
                    if self.io == "socket" {
                        self.writes = None;
                    }
                    return true;
                }
            }
        }
        changed
    }
    /// Write as much of the queue as goes.
    fn write(&mut self) -> bool {
        let Some(file) = self.writes.clone() else {
            return false;
        };
        let (mut file, mut changed) = (&*file, false);
        while self.sent < self.queue.len() {
            match file.write(&self.queue[self.sent..]) {
                Ok(n) if n > 0 => (self.sent, changed) = (self.sent + n, true),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => return changed,
                Ok(_) | Err(_) => {
                    (self.queue, self.sent, self.writes) = (Vec::new(), 0, None);
                    return true;
                }
            }
        }
        (self.queue, self.sent) = (Vec::new(), 0);
        if self.ends {
            self.writes = None;
            changed = true;
        }
        changed
    }
    /// Send something once all before it is gone. False where nobody takes it.
    pub(crate) fn send(&mut self, data: &[u8]) -> bool {
        if !self.writes() {
            return false;
        }
        self.queue.extend_from_slice(data);
        self.write();
        self.writes.is_some()
    }
    /// How much still waits.
    pub(crate) fn waits(&self) -> usize {
        self.queue.len() - self.sent
    }
    /// Say that nothing comes any more after what is in the queue.
    pub(crate) fn end(&mut self) {
        self.ends = true;
        self.feed = None;
        self.write();
    }

    /// The next message of a mode without values, as bytes.
    pub(crate) fn message(&mut self) -> Option<Vec<u8>> {
        let rest = self.rest().len();
        if rest == 0 {
            return None;
        }
        if self.mode != Mode::Lines {
            return Some(self.skip(rest));
        }
        let start = self.from + self.scan.at;
        match self.held[start..].iter().position(|&b| b == b'\n') {
            Some(at) => {
                let mut line = self.skip(self.scan.at + at + 1);
                line.pop();
                line.pop_if(|last| *last == b'\r');
                Some(line)
            }
            // The last line of what has an end does without one.
            None if !self.reads() || !self.has_room() => Some(self.skip(rest)),
            None => {
                self.scan.at = rest;
                None
            }
        }
    }
    /// What is there up to a line break, or all of it.
    pub(crate) fn line_or_all(&mut self) -> Option<Vec<u8>> {
        let rest = self.rest();
        let end = rest
            .iter()
            .position(|&b| b == b'\n')
            .map_or(rest.len(), |at| at + 1);
        if end == 0 {
            return None;
        }
        let mut line = self.skip(end);
        line.pop_if(|last| *last == b'\n');
        Some(line)
    }
    /// All that is there, as it came.
    pub(crate) fn all(&mut self) -> Vec<u8> {
        let count = self.rest().len();
        self.skip(count)
    }
    /// Forget what came.
    pub(crate) fn drop_all(&mut self) {
        self.all();
        self.forget_values();
    }
    /// Take the next value out of what came. An error is one of what is there, which is gone
    /// then.
    pub(crate) fn value(&mut self) -> Result<Option<(Value, usize)>> {
        if let Some(value) = self.kept(|_| true) {
            return Ok(Some(value));
        }
        self.new_value()
    }
    /// The same for one that no one saw before. Both come with how many bytes they had.
    pub(crate) fn new_value(&mut self) -> Result<Option<(Value, usize)>> {
        let blanks = |b: &&u8| b.is_ascii_whitespace();
        let count = self.rest().iter().take_while(blanks).count();
        if count > 0 && self.scan.at == 0 && !self.scan.lost {
            self.skip(count);
        }
        if self.rest().is_empty() {
            return Ok(None);
        }
        let end = match self.mode {
            Mode::Lsp => self.end_of_packet(),
            _ => self.end_of_value(),
        };
        let Some((start, end)) = end else {
            if !self.reads() || self.since.elapsed() >= LULL {
                self.all();
            } else if self.scan.lost || !self.has_room() {
                self.lose();
            }
            return Ok(None);
        };
        if self.scan.lost {
            self.skip(end);
            return self.new_value();
        }
        let data = self.skip(end);
        let decoded = json::decoded(&data[start..], self.mode == Mode::Js);
        if self.mode != Mode::Lsp {
            // The line break after a message is a part of it.
            let count = self
                .rest()
                .iter()
                .take_while(|b| b"\r\n".contains(b))
                .count();
            self.skip(count);
        }
        if decoded.is_err() && self.mode != Mode::Lsp {
            let all = [data, self.all()].concat();
            return Err(about(all, json::WRONG));
        }
        decoded.map(|value| Some((value, data.len())))
    }
    /// Drop what there is of a value that is too large, and know where it ends.
    fn lose(&mut self) {
        let mut scan = self.scan;
        let count = self.all().len();
        scan.at = match self.mode {
            Mode::Lsp => scan.at.saturating_sub(count),
            _ => 0,
        };
        self.scan = Scan { lost: true, ..scan };
    }
    /// Where the value ends that comes first.
    fn end_of_value(&mut self) -> Option<(usize, usize)> {
        let js = self.mode == Mode::Js;
        let mut scan = self.scan;
        let still = !self.reads() || self.since.elapsed() >= PAUSE;
        let rest = self.rest();
        while let Some(&b) = rest.get(scan.at) {
            scan.at += 1;
            if scan.quote != 0 {
                match b {
                    _ if scan.escaped => scan.escaped = false,
                    b'\\' => scan.escaped = true,
                    _ if b == scan.quote => scan.quote = 0,
                    _ => continue,
                }
                if scan.quote != 0 || scan.depth > 0 {
                    continue;
                }
                return Some((0, scan.at));
            }
            match b {
                b'"' => scan.quote = b,
                b'\'' if js => scan.quote = b,
                b'[' | b'{' => scan.depth += 1,
                b']' | b'}' => scan.depth = scan.depth.saturating_sub(1),
                _ if scan.depth > 0 => continue,
                // A word or a number, up to what cannot be a part of it.
                _ => {
                    let part = |b: &u8| b.is_ascii_alphanumeric() || b"+-.".contains(b);
                    let more = rest[scan.at..].iter().take_while(|b| part(b)).count();
                    let end = scan.at + more;
                    return (still || end < rest.len()).then_some((0, end));
                }
            }
            if scan.depth == 0 && scan.quote == 0 {
                return Some((0, scan.at));
            }
        }
        self.scan = scan;
        None
    }
    /// Where the content of a message of the Language Server Protocol is.
    fn end_of_packet(&mut self) -> Option<(usize, usize)> {
        const LENGTH: &[u8] = b"content-length:";
        let rest = self.rest();
        if self.scan.lost {
            return (rest.len() >= self.scan.at).then_some((0, self.scan.at));
        }
        let head = &rest[..rest.len().min(MOST_HEAD)];
        let Some(end) = head.windows(4).position(|part| part == b"\r\n\r\n") else {
            return (rest.len() > MOST_HEAD).then_some((rest.len(), rest.len()));
        };
        let lines = rest[..end].split(|&b| b == b'\n');
        let length = lines.filter_map(|line| {
            let (name, value) = line.split_at_checked(LENGTH.len())?;
            let value = std::str::from_utf8(value.trim_ascii()).ok()?;
            let value = value.parse::<usize>().ok();
            value.filter(|_| name.eq_ignore_ascii_case(LENGTH))
        });
        // Without a length there is nothing to go by, and the head alone is skipped.
        let length = length.last().unwrap_or(0);
        let start = end + 4;
        let end = start.saturating_add(length);
        let whole = rest.len() >= end;
        self.scan.at = end;
        whole.then_some((start, end))
    }
}

#[derive(Debug)]
pub(crate) struct Channel {
    pub id: i64,
    pub state: RefCell<State>,
}
#[derive(Debug)]
pub(crate) struct State {
    pub parts: [Part; 4],
    pub callback: Option<Value>,
    pub close: Option<Value>,
    /// Whether messages stay until someone reads them.
    pub keeps: bool,
    /// Where a socket goes to.
    pub address: Option<(Vec<u8>, u16)>,
    /// Whether that is another machine.
    pub afar: bool,
    pub job: Weak<super::Job>,
    /// The number of the last message that waits for an answer.
    pub last: i64,
    /// Whether all is over, which was said to whoever wants to know.
    pub done: bool,
}
impl Channel {
    /// What string() says of it.
    pub(crate) fn text(&self) -> Vec<u8> {
        format!("channel {} {}", self.id, self.status()).into_bytes()
    }
    pub(crate) fn new(id: i64) -> Rc<Self> {
        Rc::new(Self {
            id,
            state: RefCell::new(State {
                parts: std::array::from_fn(|_| Part::new()),
                callback: None,
                close: None,
                keeps: false,
                address: None,
                afar: false,
                job: Weak::new(),
                last: 0,
                done: false,
            }),
        })
    }
    /// Read and write all that goes at once. Returns whether something changed.
    pub(crate) fn turn(&self, block: &mut [u8]) -> bool {
        let mut state = self.state.borrow_mut();
        let mut changed = false;
        for part in &mut state.parts {
            changed |= part.write();
            changed |= part.read(block);
        }
        changed
    }
    /// The descriptors that something can come from, and those that take something later.
    pub(crate) fn files(&self, reads: &mut Vec<Rc<File>>, writes: &mut Vec<Rc<File>>) {
        for part in &self.state.borrow().parts {
            if part.has_room() || part.spills {
                reads.extend(part.reads.clone());
            }
            writes.extend(part.writes.clone().filter(|_| part.waits() > 0));
        }
    }
    pub(crate) fn status(&self) -> &'static str {
        let state = self.state.borrow();
        match () {
            () if state.parts.iter().any(Part::is_open) => "open",
            () if state.parts.iter().any(Part::has_more) => "buffered",
            () => "closed",
        }
    }
}
impl State {
    pub(crate) fn part(&mut self, which: Which) -> &mut Part {
        &mut self.parts[which as usize]
    }
    /// Whether something still goes to a program that takes it.
    pub(crate) fn feeds(&self) -> bool {
        let input = &self.parts[Which::In as usize];
        let more = input.waits() > 0 || input.feed.is_some();
        input.writes.is_some() && more && self.runs()
    }
    fn runs(&self) -> bool {
        self.job.upgrade().is_some_and(|job| job.status() == "run")
    }
    /// Whether the program could say something here, and said all of it.
    pub(crate) fn is_silent(&self) -> bool {
        self.says() && !self.parts.iter().any(Part::reads)
    }
    fn says(&self) -> bool {
        let says = |part: &Part| part.used && matches!(part.io, "pipe" | "buffer" | "socket");
        let [socket, out, err, _] = &self.parts;
        [socket, out, err].into_iter().any(says)
    }
    /// Whether it goes on: something can still come, or go to a program that runs. One whose
    /// program has nothing to say here is there for as long as that runs.
    pub(crate) fn lives(&self) -> bool {
        let takes = self.parts[Which::In as usize].writes.is_some();
        self.parts.iter().any(Part::reads) || (takes || !self.done && !self.says()) && self.runs()
    }
    /// The part that is read where none is named.
    pub(crate) fn first(&self) -> Which {
        match self.parts[Which::Socket as usize].used {
            true => Which::Socket,
            false => Which::Out,
        }
    }
    /// The part that takes what is sent.
    pub(crate) fn input(&self) -> Which {
        match self.parts[Which::Socket as usize].used {
            true => Which::Socket,
            false => Which::In,
        }
    }
    pub(crate) fn connect(
        &mut self,
        which: Which,
        reads: Option<OwnedFd>,
        writes: Option<OwnedFd>,
    ) {
        let part = self.part(which);
        part.used = true;
        let ready = |fd: OwnedFd| {
            let _ = bu_sys::nonblocking(std::os::fd::AsFd::as_fd(&fd));
            Rc::new(File::from(fd))
        };
        (part.reads, part.writes) = (reads.map(ready), writes.map(ready));
    }
    /// Tell a program in a terminal how large that is.
    pub(crate) fn resize(&self, rows: usize, cols: usize) {
        let ours = |part: &&Part| part.screen.is_some();
        let all = self.parts.iter().filter(ours);
        let mut all = all.filter_map(|part| part.reads.as_ref().or(part.writes.as_ref()));
        if let Some(file) = all.next() {
            let count = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
            let size = bu_sys::terminal::Winsize {
                ws_row: count(rows),
                ws_col: count(cols),
                ..Default::default()
            };
            let _ = bu_sys::terminal::set_window_size(std::os::fd::AsFd::as_fd(&**file), &size);
        }
    }
    pub(crate) fn close(&mut self) {
        for part in &mut self.parts {
            (part.reads, part.writes, part.feed) = (None, None, None);
            (part.queue, part.sent) = (Vec::new(), 0);
        }
    }
    /// Take what others can hold on to: a function can have the channel in it.
    pub(crate) fn release(&mut self) -> Vec<Value> {
        let mut all: Vec<_> = self
            .callback
            .take()
            .into_iter()
            .chain(self.close.take())
            .collect();
        for part in &mut self.parts {
            all.extend(part.callback.take());
            all.extend(part.asked.drain(..).map(|(_, callback)| callback));
        }
        all
    }
    pub(crate) fn has_callbacks(&self) -> bool {
        let used = |part: &Part| {
            part.callback.is_some() || part.buffer.is_some() || !part.asked.is_empty()
        };
        self.callback.is_some() || self.close.is_some() || self.parts.iter().any(used)
    }
}

/// The text of a message for a script, which has no byte 0.
pub(crate) fn text_of(bytes: &[u8]) -> Value {
    Value::Text(of_line(bytes))
}
