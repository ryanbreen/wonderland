//! Reads both directions of a conversation to the last byte, and says what each part is.
use crate::data::{self, Head, Piece};
use crate::frame::{kind, Frames, Message};
use crate::list::{order, Entry, Lists, FILE, FOLDER};
use crate::plan::{self, can, Agreed, Options, Squeeze, Start, Sum};
use crate::record::Recording;
use crate::sums;
use crate::wire::{Fault, Indexes, Reader, Result, Source, DELETED, DONE, LIST_OF, NO_MORE_LISTS};
use std::borrow::Cow;

/// The bits of an item's flags (protocol 29 and up).
pub mod item {
    /// The access time differs.
    pub const ATIME: u16 = 0x0001;
    /// The content differs, as --checksum or a link's target or a device number shows.
    pub const CHANGED: u16 = 0x0002;
    pub const SIZE: u16 = 0x0004;
    pub const TIME: u16 = 0x0008;
    pub const PERMS: u16 = 0x0010;
    pub const OWNER: u16 = 0x0020;
    pub const GROUP: u16 = 0x0040;
    pub const ACL: u16 = 0x0080;
    pub const XATTR: u16 = 0x0100;
    /// A byte that tells which file is the old one follows.
    pub const BASIS: u16 = 0x0800;
    /// A name follows.
    pub const NAME: u16 = 0x1000;
    pub const NEW: u16 = 0x2000;
    /// Changed on the receiver's side, without data.
    pub const LOCAL: u16 = 0x4000;
    /// The data follows, or the sums of the old file.
    pub const TRANSFER: u16 = 0x8000;
}

/// One thing that one side said.
#[derive(Debug, Clone)]
pub struct Line {
    pub client: bool,
    /// Its first byte in all that the side wrote.
    pub at: usize,
    pub what: String,
}
/// One list of files, in the order of its indexes.
#[derive(Debug, Clone, Default)]
pub struct List {
    pub start: i32,
    /// The folder that it is the list of. The first list has none.
    pub folder: Option<Vec<u8>>,
    pub entries: Vec<Entry>,
}
#[derive(Debug, Clone)]
pub struct Sent {
    pub index: i32,
    pub head: Head,
    pub pieces: Vec<Piece>,
    pub sum: Vec<u8>,
    /// The bytes that the receiver has already, with --append.
    pub had: usize,
    /// Whether the sum is right, where this can be told: without blocks of the old file.
    pub proven: Option<bool>,
}

#[derive(Default)]
pub struct Explained {
    pub lines: Vec<Line>,
    pub lists: Vec<List>,
    pub sent: Vec<Sent>,
    pub agreed: Option<Agreed>,
    /// Where it could not go on: whether in what the client wrote, and why.
    pub fault: Option<(bool, Fault)>,
}

pub fn text(bytes: &[u8]) -> Cow<'_, str> {
    String::from_utf8_lossy(bytes)
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn explain(recording: &Recording) -> Explained {
    let mut it = Explained::default();
    let mut options = Options::parse(recording.args.iter().map(Vec::as_slice));
    let (client, server) = (recording.side(true), recording.side(false));
    let (mut c, mut s) = (Reader::new(&client), Reader::new(&server));
    let (mut versions, mut args) = (None, recording.args.clone());
    if recording.args.iter().any(|arg| arg == b"--daemon") {
        match greeting(&mut it, &mut c, &mut s) {
            Ok(Some((both, said))) => {
                (versions, args) = (Some(both), said);
                options = Options::parse(args.iter().map(Vec::as_slice));
            }
            Ok(None) => return it,
            Err((side, fault)) => {
                it.fault = Some((side, fault));
                return it;
            }
        }
    }
    if options.secluded {
        // -s: the rest of the arguments come first, each with a NUL, and an empty one ends them.
        let first = c.at();
        loop {
            let at = c.at();
            let Some(n) = c.rest().iter().position(|b| *b == 0) else {
                it.fault = Some((true, Fault { at, what: "an argument that no NUL ends".into() }));
                return it;
            };
            let word = c.rest()[..n].to_vec();
            let _ = c.take(n + 1);
            if word.is_empty() {
                it.say(true, at, "end of the arguments".into());
                break;
            }
            it.say(true, at, format!("argument {:?}", text(&word)));
            if at > first {
                args.push(word);
            }
        }
        options = Options::parse(args.iter().map(Vec::as_slice));
    }
    let (after, before) = (c.at(), s.at());
    let (first, second, agreed) = match plan::start(&options, &mut c, &mut s, versions) {
        Ok(start) => start,
        Err(fault) => {
            it.fault = Some((true, fault));
            return it;
        }
    };
    it.say(true, after, told(&first));
    it.say(false, before, told(&second));
    let Some(agreed) = agreed else {
        it.say(true, c.at(), "the conversation ends before anything is agreed on".into());
        it.fault = [(true, &c), (false, &s)].into_iter().find(|(_, r)| r.left() > 0)
            .map(|(side, r)| (side, Fault { at: r.at(), what: "bytes after the end".into() }));
        return it;
    };
    let framed = agreed.protocol >= 30 || options.server_sends && options.remove_source;
    let early = agreed.protocol < 31;
    let sides = [
        (true, c.rest(), c.at(), framed, early && framed && options.names_in),
        (false, s.rest(), s.at(), true, early && options.names_out),
    ];
    let mut frames = Vec::new();
    for (side, bytes, at, framed, names) in sides {
        let read = if names { with_names(bytes, at, side) } else { Frames::read(bytes, at, framed) };
        match read {
            Ok(read) => frames.push(read),
            Err(fault) => {
                it.fault = Some((side, fault));
                return it;
            }
        }
    }
    it.agreed = Some(agreed.clone());
    // The sender's side comes first: the other one speaks of the files in its list.
    let from_server = options.server_sends;
    for sender in [true, false] {
        let client = sender != from_server;
        let frames = &frames[usize::from(!client)];
        let mut side = Side { it: &mut it, frames, client, a: &agreed, r: Reader::new(&frames.data) };
        let result = if sender { side.sender() } else { side.receiver() };
        if let Err(fault) = result {
            let at = frames.place(fault.at);
            it.fault.get_or_insert((client, Fault { at, ..fault }));
        }
        for message in &frames.messages {
            if message.kind == kind::DATA {
                it.say(client, message.at, "keep-alive".into());
            } else if let Err(what) = it.message(client, message) {
                it.fault.get_or_insert((client, Fault { at: message.at, what }));
            }
        }
    }
    it.lines.sort_by_key(|line| (!line.client, line.at));
    it
}

/// Read a batch file: what a sender would have said, without frames.
pub fn batch(bytes: &[u8]) -> Explained {
    let mut it = Explained::default();
    let mut r = Reader::new(bytes);
    let result = plan::batch(&mut r).and_then(|agreed| {
        it.say(false, 0, format!("batch of protocol {}, flags {:03x}, seed {}", agreed.protocol, agreed.can, agreed.seed));
        it.agreed = Some(agreed.clone());
        let frames = Frames::read(r.rest(), r.at(), false)?;
        let mut side = Side { it: &mut it, frames: &frames, client: false, a: &agreed, r: Reader::new(&frames.data) };
        side.sender().map_err(|fault| Fault { at: frames.place(fault.at), ..fault })
    });
    it.fault = result.err().map(|fault| (false, fault));
    it
}

/// Frames up to protocol 30, with the names of --files-from outside of them: behind the end of the
/// filter rules of a client, and ahead of all that a server says.
fn with_names(bytes: &[u8], from: usize, client: bool) -> Result<Frames> {
    let mut frames = Frames::default();
    let mut at = 0;
    if client {
        let mut enough = 0;
        loop {
            enough += 4;
            at += frames.more(&bytes[at..], from + at, enough)?;
            let Some(n) = frames.data.get(enough - 4..enough) else { break };
            match u32::from_le_bytes([n[0], n[1], n[2], n[3]]) {
                0 => break,
                n => enough = enough.saturating_add(usize::try_from(n).unwrap_or(0)),
            }
        }
    }
    let rest = &bytes[at..];
    let end = if rest.first() == Some(&0) { 1 } else {
        rest.windows(2).position(|two| two == [0, 0]).map_or(rest.len(), |n| n + 2)
    };
    frames.raw(&rest[..end], from + at);
    frames.more(&rest[end..], from + at + end, usize::MAX)?;
    Ok(frames)
}

/// The next line, without its end.
fn line(r: &mut Reader<'_>) -> Result<Vec<u8>> {
    match r.rest().iter().position(|b| *b == b'\n') {
        Some(n) => r.take(n + 1).map(|line| line[..n].to_vec()),
        None => r.fault("a line that does not end"),
    }
}
/// The version in a line "@RSYNCD: 32.0 md5".
fn version(line: &[u8]) -> Option<i32> {
    let word = text(line).strip_prefix("@RSYNCD: ")?.split([' ', '.']).next()?.to_string();
    word.parse().ok()
}

/// What is said to a daemon ahead of the rest: lines of text. Gives both versions and the arguments that
/// follow, or `None` if the conversation ends with the lines.
#[expect(clippy::type_complexity, reason = "one caller")]
fn greeting(
    it: &mut Explained, c: &mut Reader<'_>, s: &mut Reader<'_>,
) -> std::result::Result<Option<((i32, i32), Vec<Vec<u8>>)>, (bool, Fault)> {
    let (mine, theirs) = (|fault| (true, fault), |fault| (false, fault));
    let first = s.at();
    let greeting = line(s).map_err(theirs)?;
    it.say(false, first, format!("greeting {:?}", text(&greeting)));
    let (mut ok, mut asked) = (false, false);
    while s.left() > 0 && !ok {
        let at = s.at();
        let line = line(s).map_err(theirs)?;
        ok = line == b"@RSYNCD: OK";
        asked |= line.starts_with(b"@RSYNCD: AUTHREQD ");
        it.say(false, at, format!("line {:?}", text(&line)));
    }
    let hello = c.at();
    let Ok(own) = line(c) else {
        return if c.left() == 0 { Ok(None) } else { c.fault("no greeting").map_err(mine) };
    };
    it.say(true, hello, format!("greeting {:?}", text(&own)));
    for left in (0..=usize::from(asked)).rev() {
        let mut at = c.at();
        if c.left() == 0 {
            break;
        }
        let mut word = line(c).map_err(mine)?;
        if let Some(n) = word.strip_prefix(b"#early_input=").and_then(|n| text(n).parse().ok()) {
            c.take(n).map_err(mine)?;
            it.say(true, at, format!("early input of {n} bytes"));
            at = c.at();
            word = line(c).map_err(mine)?;
        }
        let what = if asked && left == 0 { "answer" } else { "module" };
        it.say(true, at, format!("{what} {:?}", text(&word)));
    }
    // A client that finds that it cannot go on ends here.
    if !ok || c.left() == 0 && s.left() == 0 {
        return if c.left() == 0 { Ok(None) } else { c.fault("bytes after the end").map_err(mine) };
    }
    let (Some(client), Some(server)) = (version(&own), version(&greeting)) else {
        return c.fault("a greeting without a version").map_err(mine);
    };
    let end = if client.min(server) >= 30 { 0 } else { b'\n' };
    let mut args = Vec::new();
    loop {
        let at = c.at();
        let Some(n) = c.rest().iter().position(|b| *b == end) else {
            return c.fault("an argument that does not end").map_err(mine);
        };
        let word = c.take(n + 1).map_err(mine)?[..n].to_vec();
        if word.is_empty() {
            it.say(true, at, "end of the arguments".into());
            return Ok(Some(((client, server), args)));
        }
        it.say(true, at, format!("argument {:?}", text(&word)));
        args.push(word);
    }
}

fn told(start: &Start) -> String {
    let mut out = format!("version {}", start.version);
    if let Some(can) = start.can {
        out += &format!(", flags {can:03x}");
    }
    for (what, names) in [("sums", &start.sums), ("compression", &start.squeezes)] {
        if let Some(names) = names {
            out += &format!(", {what} \"{names}\"");
        }
    }
    if let Some(seed) = start.seed {
        out += &format!(", seed {seed}");
    }
    out
}

impl Explained {
    fn say(&mut self, client: bool, at: usize, what: String) {
        self.lines.push(Line { client, at, what });
    }
    pub fn entry(&self, index: i32) -> Option<&Entry> {
        let i = self.lists.partition_point(|list| list.start <= index).checked_sub(1)?;
        let list = &self.lists[i];
        list.entries.get(usize::try_from(i64::from(index) - i64::from(list.start)).ok()?)
    }
    /// The name of a file. The index before a list is that of its folder.
    pub fn name(&self, index: i32) -> Option<String> {
        if let Some(entry) = self.entry(index) {
            return Some(text(&entry.name).into_owned());
        }
        let list = self.lists.iter().find(|list| list.start == index + 1)?;
        // The first list of several has no folder of its own: it is for the one that was named.
        Some(list.folder.as_ref().map_or("./".into(), |name| format!("{}/", text(name))))
    }
    /// Every folder of the lists by its number, which is what a further list is announced with.
    fn folders(&self) -> Vec<Vec<u8>> {
        let all = self.lists.iter().flat_map(|list| &list.entries);
        all.filter(|e| e.is_folder()).map(|e| e.name.clone()).collect()
    }
    fn message(&mut self, client: bool, m: &Message) -> std::result::Result<(), String> {
        let number = <[u8; 4]>::try_from(&m.bytes[..]).ok().map(i32::from_le_bytes);
        let named = |n: i32| self.name(n).unwrap_or_default();
        let what = match (m.kind, number) {
            (kind::ERROR, _) => format!("error text {:?}", text(&m.bytes)),
            (kind::INFO, _) => format!("text {:?}", text(&m.bytes)),
            (kind::REFUSED, _) => format!("refused {:?}", text(&m.bytes)),
            (kind::WARNING, _) => format!("warning {:?}", text(&m.bytes)),
            (kind::DELETED, _) => format!("deleted {:?}", text(&m.bytes)),
            (kind::IO_ERROR, Some(n)) => format!("the error number {n}"),
            (kind::TIMEOUT, Some(n)) => format!("the timeout is {n} seconds"),
            (kind::EXIT, Some(n)) => format!("the exit status {n}"),
            (kind::SUCCESS, Some(n)) => format!("file {n} {:?} is there", named(n)),
            (kind::NOT_SENT, Some(n)) => format!("file {n} {:?} is not sent", named(n)),
            _ => return Err(format!("a message of kind {} with {}", m.kind, hex(&m.bytes))),
        };
        self.say(client, m.at, what);
        Ok(())
    }
}

/// One side after the start, as it is read.
struct Side<'a, 'b> {
    it: &'b mut Explained,
    frames: &'a Frames,
    client: bool,
    a: &'a Agreed,
    r: Reader<'a>,
}
impl Side<'_, '_> {
    fn say(&mut self, at: usize, what: String) {
        self.it.say(self.client, self.frames.place(at), what);
    }
    fn filters(&mut self) -> Result<()> {
        if !self.client || !self.a.options.filters(self.a.protocol) {
            return Ok(());
        }
        loop {
            let at = self.r.at();
            let n = self.r.count()?;
            if n == 0 {
                self.say(at, "end of the filter rules".into());
                return Ok(());
            }
            let rule = text(self.r.take(n)?).into_owned();
            self.say(at, format!("filter rule {rule:?}"));
        }
    }
    /// The names of --files-from.
    fn names(&mut self) -> Result<()> {
        let o = &self.a.options;
        if !if self.client { o.names_in } else { o.names_out } {
            return Ok(());
        }
        loop {
            let at = self.r.at();
            let Some(n) = self.r.rest().iter().position(|b| *b == 0) else {
                return self.r.fault("a name that no NUL ends");
            };
            let name = text(&self.r.take(n + 1)?[..n]).into_owned();
            if name.is_empty() {
                self.say(at, "end of the names".into());
                return Ok(());
            }
            self.say(at, format!("name {name:?}"));
        }
    }
    /// One list, up to its end.
    fn list(&mut self, lists: &mut Lists, start: i32, folder: Option<Vec<u8>>) -> Result<()> {
        let mut entries: Vec<Entry> = Vec::new();
        loop {
            let at = self.r.at();
            let mut e = Entry::default();
            match lists.read(&mut self.r, self.a, start, |n| entries.get(n).cloned(), &mut e)? {
                None => {
                    let what = describe(&e, self.a);
                    self.say(at, what);
                    entries.push(e);
                }
                Some(error) => {
                    let error = if error == 0 { String::new() } else { format!(", with error {error}") };
                    self.say(at, format!("end of the list at {start} of {} entries{error}", entries.len()));
                    break;
                }
            }
        }
        if !self.a.options.iconv {
            entries.sort_by(|a, b| order(self.a.protocol, (&a.name, a.is_folder()), (&b.name, b.is_folder())));
        }
        self.it.lists.push(List { start, folder, entries });
        Ok(())
    }
    fn ids(&mut self) -> Result<()> {
        let (a, o) = (self.a, &self.a.options);
        for (wanted, what) in [(o.owner || o.acls, "user"), (o.group || o.acls, "group")] {
            if !wanted {
                continue;
            }
            loop {
                let at = self.r.at();
                let id = if a.protocol >= 30 { self.r.varint()? } else { self.r.int()? }.cast_unsigned();
                if id != 0 || a.has(can::ID0) {
                    let n = usize::from(self.r.byte()?);
                    let name = text(self.r.take(n)?).into_owned();
                    self.say(at, format!("{what} {id} is {name:?}"));
                }
                if id == 0 {
                    self.say(at, format!("end of the {what}s"));
                    break;
                }
            }
        }
        Ok(())
    }
    /// The flags of an item and what follows them. Gives whether data, or sums, come next.
    fn item(&mut self, index: i32, at: usize, from_sender: bool) -> Result<bool> {
        let a = self.a;
        let Some(name) = self.it.name(index) else {
            return self.r.fault(format!("no file has the index {index}"));
        };
        if a.protocol < 29 {
            self.say(at, format!("file {index} {name:?}"));
            return Ok(!a.options.dry);
        }
        let flags = self.r.short()?;
        if flags & 0x0600 != 0 {
            return self.r.fault(format!("the flags {flags:04x}"));
        }
        let mut what = format!("file {index} {name:?}: {}", letters(flags));
        if flags & item::BASIS != 0 {
            what += &format!(", old file of kind {:02x}", self.r.byte()?);
        }
        if flags & item::NAME != 0 {
            what += &format!(", named {:?}", text(self.r.string()?));
        }
        if flags & item::XATTR != 0 && a.options.xattrs && !a.options.dry && (flags & item::NAME == 0 || a.has(can::LINK_XATTRS)) {
            let mut number = 0;
            while let Some(next) = self.r.step(number, crate::attrs::MOST_XATTRS)? {
                number = next;
                what += &format!(", attribute {number}");
                if from_sender {
                    let n = self.r.var_count()?;
                    self.r.take(n)?;
                    what += &format!(" of {n} bytes");
                }
            }
        }
        self.say(at, what);
        Ok(flags & item::TRANSFER != 0 && !a.options.dry && !(from_sender && a.options.only_batch))
    }
    fn deleted(&mut self, at: usize) -> Result<()> {
        let mut counts = [0; 5];
        for n in &mut counts {
            *n = self.r.varint()?;
        }
        let [files, folders, links, devices, specials] = counts;
        self.say(at, format!(
            "deleted: {files} files, {folders} folders, {links} links, {devices} devices, {specials} specials"
        ));
        Ok(())
    }
    /// What the generator says: which files it wants, and the sums of the blocks that it has.
    fn receiver(&mut self) -> Result<()> {
        let a = self.a;
        if self.r.left() == 0 {
            return Ok(());
        }
        self.filters()?;
        self.names()?;
        let mut indexes = Indexes::new(a.protocol);
        let mut asked = std::collections::HashSet::new();
        while self.r.left() > 0 {
            let at = self.r.at();
            match indexes.read(&mut self.r)? {
                DONE => self.say(at, "done".into()),
                DELETED => self.deleted(at)?,
                index => {
                    if !self.item(index, at, false)? {
                        continue;
                    }
                    let at = self.r.at();
                    let head = Head::read(&mut self.r, a)?;
                    // What --append asks for a second time is not appended.
                    if !asked.insert(index) || !a.options.append {
                        self.r.take(head.count.saturating_mul(head.strong + 4))?;
                    }
                    self.say(at, format!("{} blocks of {}, sums of {}, rest {}",
                        head.count, head.block, head.strong, head.rest));
                }
            }
        }
        Ok(())
    }
    /// What the sender says: the lists, and the files.
    fn sender(&mut self) -> Result<()> {
        let a = self.a;
        if self.r.left() == 0 {
            return Ok(());
        }
        self.filters()?;
        let parts = a.has(can::PARTS) && a.options.recursive;
        let mut lists = Lists::new();
        let start = i32::from(parts);
        self.list(&mut lists, start, None)?;
        if !parts && !a.options.numeric {
            self.ids()?;
        }
        if a.protocol < 30 {
            let at = self.r.at();
            let error = self.r.int()?;
            self.say(at, format!("the error number {error}"));
        }
        let mut indexes = Indexes::new(a.protocol);
        let (mut done, mut whole) = (0, false);
        while self.r.left() > 0 {
            let at = self.r.at();
            match indexes.read(&mut self.r)? {
                DONE => {
                    self.say(at, "done".into());
                    done += 1;
                    let end = if a.protocol < 29 { 2 } else { self.it.lists.len() + 2 };
                    if done == end && (whole || !parts) && !self.client && self.r.left() > 0 {
                        self.statistics()?;
                    }
                }
                NO_MORE_LISTS => {
                    whole = true;
                    self.say(at, "no more lists".into());
                }
                DELETED => self.deleted(at)?,
                index if index <= LIST_OF => {
                    let number = usize::try_from(i64::from(LIST_OF) - i64::from(index)).unwrap_or(usize::MAX);
                    let Some(name) = self.it.folders().get(number).cloned() else {
                        return self.r.fault(format!("a list of folder {number}, which is not known"));
                    };
                    self.say(at, format!("the list of folder {number} {:?}", text(&name)));
                    let last = self.it.lists.last().map_or(0, |list| list.start + list.entries.len() as i32);
                    self.list(&mut lists, last + 1, Some(name))?;
                }
                index => {
                    if !self.item(index, at, true)? {
                        continue;
                    }
                    let sent = self.file(index)?;
                    self.it.sent.push(sent);
                }
            }
        }
        if a.squeeze == Squeeze::Zstd {
            self.zstd()?;
        }
        Ok(())
    }
    fn file(&mut self, index: i32) -> Result<Sent> {
        let a = self.a;
        let at = self.r.at();
        let head = Head::read(&mut self.r, self.a)?;
        let pieces = data::read(&mut self.r, a, &head)?;
        let sum = self.r.take(a.sum.size())?.to_vec();
        let (mut bytes, mut blocks) = (0, 0);
        for piece in &pieces {
            match piece {
                Piece::Bytes(b) => bytes += b.len(),
                Piece::Blocks(_, n) => blocks += n,
            }
        }
        self.say(at, format!("{bytes} bytes and {blocks} blocks of {}, sum {}", head.block, hex(&sum)));
        let again = self.it.sent.iter().any(|sent| sent.index == index);
        let had = if a.options.append && !again { (0..head.count).map(|n| head.length(n)).sum() } else { 0 };
        let mut sent = Sent { index, head, pieces, sum, had, proven: None };
        if a.squeeze != Squeeze::Zstd {
            sent.pieces = data::unpack(a, &head, &sent.pieces, |n| vec![0; head.length(n)])
                .map_err(|fault| Fault { at, ..fault })?;
            self.prove(&mut sent)?;
        }
        Ok(sent)
    }
    /// Compare the sum with the bytes, where all of them were sent.
    fn prove(&mut self, sent: &mut Sent) -> Result<()> {
        let mut all = Vec::new();
        for piece in &sent.pieces {
            match piece {
                Piece::Bytes(bytes) => all.extend_from_slice(bytes),
                Piece::Blocks(..) => return Ok(()),
            }
        }
        let whole = self.a.protocol < 30 || self.a.options.verify;
        if self.a.sum == Sum::None || sent.had > 0 && whole {
            return Ok(());
        }
        let size = self.it.entry(sent.index).map(|e| e.size);
        sent.proven = Some(sums::whole(self.a, &all) == sent.sum && size == Some((all.len() + sent.had) as i64));
        Ok(())
    }
    /// All pieces of a conversation are one frame of zstd, which has no end.
    fn zstd(&mut self) -> Result<()> {
        let mut all: Vec<u8> = Vec::new();
        for sent in &self.it.sent {
            for piece in &sent.pieces {
                if let Piece::Bytes(bytes) = piece {
                    all.extend_from_slice(bytes);
                }
            }
        }
        if all.is_empty() {
            return Ok(());
        }
        // RFC 8878 section 3.1.1.2: an empty raw block that is the last one.
        all.extend([1, 0, 0]);
        let mut plain = Vec::new();
        if let Err(e) = bu_zstd::decode(&all[..], &mut plain) {
            return self.r.fault(format!("zstd: {e}"));
        }
        let mut rest = &plain[..];
        let mut done = std::mem::take(&mut self.it.sent);
        for (i, sent) in done.iter_mut().enumerate() {
            let known: usize = sent.had + sent.pieces.iter().map(|piece| match piece {
                Piece::Blocks(first, n) => (*first..first + n).map(|n| sent.head.length(n)).sum(),
                Piece::Bytes(_) => 0,
            }).sum::<usize>();
            let size = self.it.entry(sent.index).map_or(0, |e| e.size as usize);
            let Some((mine, more)) = size.checked_sub(known).and_then(|n| rest.split_at_checked(n)) else {
                return self.r.fault(format!("the packed bytes of file {i} are not as many as its size"));
            };
            rest = more;
            if known == sent.had {
                sent.pieces = vec![Piece::Bytes(mine.to_vec())];
                self.prove(sent)?;
            }
        }
        self.it.sent = done;
        if !rest.is_empty() {
            return self.r.fault(format!("{} packed bytes too many", rest.len()));
        }
        Ok(())
    }
    /// The numbers that a server that sends has at the end.
    fn statistics(&mut self) -> Result<()> {
        let a = self.a;
        let at = self.r.at();
        let mut numbers = Vec::new();
        for _ in 0..if a.protocol >= 29 { 5 } else { 3 } {
            numbers.push(if a.protocol >= 30 { self.r.var(3)? } else { self.r.long()? });
        }
        self.say(at, format!("statistics: {} bytes read, {} written, {} in all files, times {:?}",
            numbers[0], numbers[1], numbers[2], &numbers[3..]));
        Ok(())
    }
}

fn describe(e: &Entry, a: &Agreed) -> String {
    let mut out = format!("entry {:?}: flags {:04x}, mode {:o}, size {}, time {}",
        text(&e.name), e.flags, e.mode, e.size, e.time);
    if e.nanos != 0 {
        out += &format!(".{:09}", e.nanos);
    }
    if a.options.atimes && e.kind() != FOLDER {
        out += &format!(", read at {}", e.atime);
    }
    for (wanted, what, id, name) in
        [(a.options.owner, "user", e.uid, &e.user), (a.options.group, "group", e.gid, &e.group)]
    {
        if wanted {
            out += &format!(", {what} {id}");
            if let Some(name) = name {
                out += &format!(" {:?}", text(name));
            }
        }
    }
    if !matches!(e.kind(), FILE | FOLDER) && e.target.is_empty() {
        out += &format!(", device {}:{}", e.device.0, e.device.1);
    }
    if !e.target.is_empty() {
        out += &format!(", to {:?}", text(&e.target));
    }
    if let Some((dev, first)) = e.link {
        out += &format!(", link {dev}:{first}");
    }
    if !e.sum.is_empty() {
        out += &format!(", sum {}", hex(&e.sum));
    }
    if let Some(acl) = &e.attrs.access {
        out += &format!(", access {acl:?}");
    }
    if let Some(acl) = &e.attrs.default {
        out += &format!(", default {acl:?}");
    }
    for x in e.attrs.xattrs.iter() {
        out += &format!(", {} of {} bytes", text(&x.name), x.size);
    }
    out
}

fn letters(flags: u16) -> String {
    let names = [
        (item::TRANSFER, "data"),
        (item::LOCAL, "local"),
        (item::NEW, "new"),
        (item::CHANGED, "changed"),
        (item::SIZE, "size"),
        (item::TIME, "time"),
        (item::PERMS, "mode"),
        (item::OWNER, "user"),
        (item::GROUP, "group"),
        (item::ACL, "acl"),
        (item::XATTR, "xattrs"),
        (item::ATIME, "read"),
    ];
    let set: Vec<&str> = names.iter().filter(|(bit, _)| flags & bit != 0).map(|(_, name)| *name).collect();
    format!("flags {flags:04x} {}", set.join(" "))
}
