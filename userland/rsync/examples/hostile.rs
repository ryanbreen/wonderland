//! The other end of a copy, which does what a script says: it speaks the protocol of docs/rsync-protocol.md, and sends
//! wrong names, lengths, modes, indexes, and sums. tests/hostile.rs, and hostile_copies.py and hostile_guests.py in the
//! folder reference of bu-rsync, start it.
//!
//!     rsync -e 'hostile SCRIPT' ... h:from/ to/       it is the server that rsync starts
//!     hostile SCRIPT --client rsync --server ...      it is the client, and starts the server
//!     RSYNC_CONNECT_PROG='hostile seed:NUMBER --daemon' rsync ... h::m/from/ to/      it is a daemon
//!     hostile seed:NUMBER --guest PORT MODULE --server ...      it is the client of a daemon at a port of this computer
//!
//! SCRIPT is a file with one step in each line, or `seed:NUMBER` for steps by chance. A word is `name=value`, and in a
//! value `%XX` is a byte, and `%{N}X` is the byte X so many times.
use bu_rsync::{
    attrs::Xattr,
    frame::{self, kind},
    list::{flag, order, Entry, Lists, FILE, FOLDER, LINK},
    plan::{can, Agreed, Options, Squeeze, Sum},
    sums,
    wire::{Indexes, Reader, Result as Read, Source, Writer, DELETED, DONE, LIST_OF, NO_MORE_LISTS},
};
use std::{
    collections::HashMap,
    io::{Read as _, Write},
    process::{Command, Stdio},
    sync::mpsc::{channel, Receiver},
    time::Duration,
};

const DATA: u16 = 0x8000;
const NEW: u16 = 0x2000;
const BASE: u16 = 0x0800;
const NAMED: u16 = 0x1000;
const XATTR: u16 = 0x0100;

/// Numbers by chance, the same for the same seed.
struct Chance(u64);
impl Chance {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn one<T: Clone>(&mut self, all: &[T]) -> T {
        all[self.below(all.len() as u64) as usize].clone()
    }
    fn is(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

struct Peer {
    out: Option<Box<dyn Write>>,
    input: Receiver<Vec<u8>>,
    raw: Vec<u8>,
    data: Vec<u8>,
    framed: (bool, bool),
    a: Agreed,
    said: Indexes,
    heard: Indexes,
}
/// A line that means harm to a client of a daemon.
fn noise(chance: &mut Chance) -> Vec<u8> {
    let size = chance.one(&[1, 80, 1000, 5117, 5118, 5119, 70_000]);
    let mut line = match chance.below(9) {
        0 => b"@RSYNCD: 32.0 md5".to_vec(),
        1 => b"@RSYNCD: AUTHREQD ".to_vec(),
        2 => b"@RSYNCD: EXIT".to_vec(),
        3 => b"@RSYNCD: OK\0@RSYNCD: OK".to_vec(),
        4 => b"@ERROR: \x1b[2J\x1b]0;x\x07 no\r\x08".to_vec(),
        5 => vec![b'x'; size as usize],
        6 => (0..size).map(|_| chance.below(256) as u8).collect(),
        _ => b"\x1b]0;x\x07 hello\r\x1b[31m \xc2\x9b2J".to_vec(),
    };
    line.push(b'\n');
    line
}
/// The other side is gone, which is how most of these runs end.
fn gone() -> ! {
    std::process::exit(0)
}
impl Peer {
    fn raw(&mut self, bytes: &[u8]) {
        let result = self.out.as_mut().map(|out| out.write_all(bytes).and_then(|()| out.flush()));
        if !matches!(result, Some(Ok(()))) {
            gone();
        }
    }
    fn send(&mut self, write: impl FnOnce(&mut Writer)) {
        let mut w = Writer::default();
        write(&mut w);
        if !self.framed.0 {
            return self.raw(&w.0);
        }
        let mut out = Writer::default();
        frame::write(&mut out, kind::DATA, &w.0);
        self.raw(&out.0);
    }
    fn message(&mut self, kind: u8, bytes: &[u8]) {
        let mut out = Writer::default();
        frame::write(&mut out, kind, bytes);
        self.raw(&out.0);
    }
    fn index(&mut self, n: i32) {
        let mut said = self.said.clone();
        self.send(|w| said.write(w, n));
        self.said = said;
    }
    fn unframe(&mut self) {
        if !self.framed.1 {
            return self.data.append(&mut self.raw);
        }
        let mut at = 0;
        while let Some(head) = self.raw[at..].first_chunk::<4>() {
            let head = u32::from_le_bytes(*head);
            let Some(payload) = self.raw[at + 4..].get(..head as usize & 0xff_ffff) else { break };
            if head >> 24 == u32::from(kind::DATA) + 7 {
                self.data.extend_from_slice(payload);
            }
            at += 4 + payload.len();
        }
        self.raw.drain(..at);
    }
    fn read<T>(&mut self, mut one: impl FnMut(&mut Reader<'_>) -> Read<T>) -> T {
        loop {
            let mut r = Reader::new(&self.data);
            if let Ok(value) = one(&mut r) {
                let used = r.at();
                self.data.drain(..used);
                return value;
            }
            match self.input.recv_timeout(Duration::from_secs(20)) {
                Ok(more) => self.raw.extend(more),
                Err(_) => gone(),
            }
            self.unframe();
        }
    }
    fn hear(&mut self) -> i32 {
        let heard = self.heard.clone();
        let (n, heard) = self.read(|r| {
            let mut next = heard.clone();
            let n = next.read(r)?;
            Ok((n, next))
        });
        self.heard = heard;
        n
    }
    fn line(&mut self, end: u8) -> Vec<u8> {
        let mut line = Vec::new();
        loop {
            match self.read(|r| r.byte()) {
                b if b == end => return line,
                b => line.push(b),
            }
        }
    }
    /// What a daemon says, with lines among it that it should not say. The arguments that the client sends come back.
    fn greet(&mut self, chance: &mut Chance, own: i32) -> i32 {
        if chance.is(5) {
            self.raw(&noise(chance));
        }
        let sums = if own < 30 { "" } else { chance.one(&[" sha512 sha256 sha1 md5 md4", " md5", " fish md4", " fish", ""]) };
        self.raw(format!("@RSYNCD: {own}.0{sums}\n").as_bytes());
        let line = String::from_utf8_lossy(&self.line(b'\n')).into_owned();
        let other = line.trim_start_matches("@RSYNCD: ").split('.').next().and_then(|n| n.parse().ok()).unwrap_or(own);
        while chance.is(40) {
            self.raw(&noise(chance));
        }
        while let Some(size) = self.line(b'\n').strip_prefix(b"#early_input=") {
            for _ in 0..String::from_utf8_lossy(size).parse().unwrap_or(0) {
                self.read(|r| r.byte());
            }
        }
        while chance.is(20) {
            let challenge = noise(chance);
            self.raw(&[b"@RSYNCD: AUTHREQD ", &challenge[..]].concat());
            self.line(b'\n');
        }
        while chance.is(30) {
            self.raw(&noise(chance));
        }
        self.raw(b"@RSYNCD: OK\n");
        let mut args = Vec::new();
        loop {
            let arg = self.line(if own.min(other) < 30 { b'\n' } else { 0 });
            if arg.is_empty() {
                break;
            }
            args.push(arg);
        }
        self.a.options = Options::parse(args.iter().map(|arg| &arg[..]));
        other
    }
    /// What a client says to a daemon until the module is open, with what it should not say among it. Gives the
    /// daemon's version.
    fn visit(&mut self, chance: &mut Chance, own: i32, module: &str, args: &[String]) -> i32 {
        if chance.is(5) {
            self.raw(&noise(chance));
        }
        let sums = if own < 30 { "" } else { chance.one(&[" sha512 sha256 sha1 md5 md4", " sha512 sha256 sha1 md5 md4", " md5", " fish"]) };
        self.raw(format!("@RSYNCD: {own}.0{sums}\n").as_bytes());
        if chance.is(5) {
            let size = chance.one(&["3", "-1", "5120", "5121", "99999999999999999999", "x"]);
            self.raw(format!("#early_input={size}\nabc").as_bytes());
        }
        match chance.below(20) {
            0 => self.raw(&noise(chance)),
            1 => self.raw(chance.one(&[&b"../m\n"[..], b"/\n", b"\n", b"#list\n", b"\0\n", b"m/\n", b"global\n", b"%n\x1b[2J\n"])),
            _ => self.raw(format!("{module}\n").as_bytes()),
        }
        let mut other = own;
        loop {
            let line = String::from_utf8_lossy(&self.line(b'\n')).into_owned();
            match line.strip_prefix("@RSYNCD: ") {
                Some("OK") => break,
                Some("EXIT") => gone(),
                Some(asks) if asks.starts_with("AUTHREQD") => {
                    let answer = chance.one(&[&b"me \n"[..], b"\n", b"me AAAA\n", b"\0 \0\n", b"me\tx x x\n"]);
                    self.raw(answer);
                }
                Some(version) => other = version.split('.').next().and_then(|n| n.parse().ok()).unwrap_or(own),
                None if line.starts_with("@ERROR") => gone(),
                None => {}
            }
        }
        let end = if own.min(other) < 30 { b'\n' } else { 0 };
        let mut args: Vec<Vec<u8>> = args.iter().map(|arg| arg.clone().into_bytes()).collect();
        if chance.is(10) {
            let extra = match chance.below(5) {
                0 => vec![b"-r".to_vec(); 100_000],
                1 => vec![vec![b'a'; 5_000_000]],
                2 => vec![noise(chance)],
                3 => vec![b"--server".to_vec(), b"--daemon".to_vec(), b"--config=/etc/passwd".to_vec()],
                _ => vec![b"--no-such".to_vec(), b"--rsh=x".to_vec()],
            };
            let at = chance.below(args.len() as u64) as usize;
            args.splice(at..at, extra);
        }
        let mut all: Vec<u8> = args.iter().flat_map(|arg| [&arg[..], &[end]].concat()).collect();
        if chance.is(97) {
            all.push(end);
        }
        self.raw(&all);
        self.a.options = Options::parse(args.iter().skip(1).map(|arg| &arg[..]));
        other
    }
    /// What the two sides say ahead of the list. TOLD is the client's version if a daemon knows it.
    fn agree(&mut self, client: bool, wanted: i32, told: Option<i32>) {
        let other = told.unwrap_or_else(|| {
            self.send(|w| w.int(wanted));
            self.read(|r| r.int())
        });
        let protocol = wanted.min(other);
        self.a.protocol = protocol;
        (self.said, self.heard) = (Indexes::new(protocol), Indexes::new(protocol));
        let letters = self.a.options.letters.clone().unwrap_or_default();
        if protocol >= 30 {
            if client {
                self.a.can = self.read(|r| r.varint()) as u32;
            } else {
                let mut all = can::LINK_TIMES | can::FOUR;
                for (letter, bit) in [('f', can::SAFE_LIST), ('x', can::LINK_XATTRS), ('C', can::SEED_FIRST), ('I', can::FORTY), ('v', can::NAMES), ('u', can::ID0)] {
                    all |= if letters.contains(letter) { bit } else { 0 };
                }
                if letters.contains('i') && self.a.options.recursive && !self.a.options.prune {
                    all |= can::PARTS;
                }
                self.a.can = all;
                self.send(|w| w.varint(all as i32));
            }
            (self.a.sum, self.a.list_sum) = (Sum::Md5, Sum::Md5);
            if self.a.has(can::NAMES) {
                let squeezes = self.a.options.compress && self.a.options.compress_choice.is_none();
                self.send(|w| {
                    w.string(b"md5");
                    if squeezes {
                        w.string(b"zlibx");
                    }
                });
                self.read(|r| r.string().map(drop));
                if squeezes {
                    self.read(|r| r.string().map(drop));
                }
            }
        }
        if self.a.options.compress {
            let choice = self.a.options.compress_choice.as_deref().and_then(Squeeze::named);
            self.a.squeeze = choice.unwrap_or(if self.a.has(can::NAMES) { Squeeze::Zlibx } else { Squeeze::Zlib });
        }
        if client {
            self.a.seed = self.read(|r| r.int());
        } else {
            self.a.seed = 7;
            self.send(|w| w.int(7));
        }
        self.framed = (!client || protocol >= 30, client || protocol >= 30);
        self.raw = std::mem::take(&mut self.data);
        self.unframe();
    }
}

fn bytes(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = text.as_bytes();
    let hex = |part: &[u8]| std::str::from_utf8(part).ok().and_then(|part| u8::from_str_radix(part, 16).ok());
    while let Some((b, more)) = rest.split_first() {
        rest = more;
        if *b != b'%' {
            out.push(*b);
        } else if let Some(end) = more.first().filter(|b| **b == b'{').and_then(|_| more.iter().position(|b| *b == b'}')) {
            let n = std::str::from_utf8(&more[1..end]).ok().and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
            out.resize(out.len() + n, more[end + 1]);
            rest = &more[end + 2..];
        } else {
            out.push(more.get(..2).and_then(hex).unwrap_or(b'%'));
            rest = more.get(2..).unwrap_or_default();
        }
    }
    out
}
struct Step(String, HashMap<String, String>);
impl Step {
    fn read(line: &str) -> Self {
        let mut words = line.split(' ').filter(|word| !word.is_empty());
        let what = words.next().unwrap_or_default().to_owned();
        Self(what, words.filter_map(|word| word.split_once('=')).map(|(a, b)| (a.to_owned(), b.to_owned())).collect())
    }
    fn text(&self, name: &str) -> Vec<u8> {
        self.1.get(name).map_or_else(Vec::new, |text| bytes(text))
    }
    fn number(&self, name: &str) -> Option<i64> {
        let text = self.1.get(name)?;
        text.strip_prefix('0').filter(|rest| !rest.is_empty()).map_or_else(|| text.parse().ok(), |rest| i64::from_str_radix(rest, 8).ok())
    }
    fn numbers(&self, name: &str) -> Vec<i64> {
        self.1.get(name).map_or_else(Vec::new, |text| text.split(',').filter_map(|n| n.parse().ok()).collect())
    }
    fn entry(&self) -> (Entry, Vec<u8>) {
        let data = self.text("data");
        let mode = self.number("mode").unwrap_or(0o100644) as u32;
        let mut e = Entry {
            name: self.text("name"),
            size: self.number("size").unwrap_or(data.len() as i64),
            time: self.number("time").unwrap_or(1_000_000_000),
            nanos: self.number("nanos").unwrap_or(0) as i32,
            mode,
            target: self.text("target").into(),
            ..Entry::default()
        };
        if e.is_folder() {
            e.flags = if self.number("way").is_some() { flag::SAME_MAJOR } else { flag::TOP };
        }
        if let Some(first) = self.number("link") {
            e.flags |= flag::LINKED | if first < 0 { flag::FIRST_LINK } else { 0 };
            e.link = Some((0, first));
        }
        // Many long values, each another one.
        let many = self.number("xattrs").unwrap_or(0);
        if many > 0 {
            e.attrs.xattrs = long_values(many as usize, self.number("each").unwrap_or(0) as usize).into();
        }
        if self.1.contains_key("xattr") {
            e.attrs.xattrs = vec![Xattr { name: self.text("xattr"), size: self.text("value").len(), value: self.text("value") }].into();
        }
        (e, data)
    }
}

/// Attributes whose values do not fit into the list. What it has instead is a sum of each.
fn long_values(count: usize, each: usize) -> Vec<Xattr> {
    (0..count).map(|n| Xattr { name: format!("user.{n}").into(), size: each, value: [(n as u64).to_le_bytes(); 2].concat() }).collect()
}

/// What this side has, by the index.
type Known = Vec<(i32, Vec<(Entry, Vec<u8>)>)>;
fn known(lists: &Known, index: i32) -> Option<&(Entry, Vec<u8>)> {
    let (start, entries) = lists.iter().rev().find(|(start, _)| *start <= index)?;
    entries.get(usize::try_from(index - start).ok()?)
}
/// What one side says of a file.
#[derive(Clone, Debug, Default)]
struct Item {
    index: i32,
    flags: u16,
    base: u8,
    name: Vec<u8>,
    values: Vec<(i32, Vec<u8>)>,
    /// Each value is as long as this, whatever `values` has.
    long: usize,
}
impl Item {
    /// Read a question.
    fn read(peer: &mut Peer, index: i32) -> Self {
        let a = peer.a.clone();
        if a.protocol < 29 {
            return Self { index, flags: DATA, ..Self::default() };
        }
        peer.read(|r| {
            let mut it = Self { index, flags: r.short()?, ..Self::default() };
            if it.flags & BASE != 0 {
                it.base = r.byte()?;
            }
            if it.flags & NAMED != 0 {
                it.name = r.string()?.to_vec();
            }
            if it.flags & XATTR != 0 && a.options.xattrs && !a.options.dry && (it.flags & NAMED == 0 || a.has(can::LINK_XATTRS)) {
                loop {
                    match r.varint()? {
                        0 => break,
                        n => it.values.push((n, b"value".to_vec())),
                    }
                }
            }
            Ok(it)
        })
    }
    fn write(&self, peer: &mut Peer) {
        peer.index(self.index);
        let a = peer.a.clone();
        if a.protocol < 29 {
            return;
        }
        peer.send(|w| {
            w.short(self.flags);
            if self.flags & BASE != 0 {
                w.byte(self.base);
            }
            if self.flags & NAMED != 0 {
                w.string(&self.name);
            }
            if self.flags & XATTR != 0 && a.options.xattrs && !a.options.dry && (self.flags & NAMED == 0 || a.has(can::LINK_XATTRS)) {
                for (n, value) in self.values.iter().filter(|_| self.long == 0) {
                    w.varint(*n);
                    w.varint(value.len() as i32);
                    w.bytes(value);
                }
                if self.long == 0 {
                    w.varint(0);
                }
            }
        });
        if self.long > 0 {
            for (n, _) in &self.values {
                peer.send(|w| {
                    w.varint(*n);
                    w.varint(self.long as i32);
                    w.bytes(&vec![*n as u8; self.long]);
                });
            }
            peer.send(|w| w.varint(0));
        }
    }
}
fn literal(w: &mut Writer, a: &Agreed, data: &[u8]) {
    if a.squeeze == Squeeze::None {
        for part in data.chunks(1 << 15) {
            w.int(part.len() as i32);
            w.bytes(part);
        }
        return w.int(0);
    }
    // A block of deflate that is not packed, as zlib writes it, without the end that is left off.
    for part in data.chunks(8000) {
        let size = part.len() as u16;
        let packed = [&[0][..], &size.to_le_bytes(), &(!size).to_le_bytes(), part, &[0]].concat();
        w.byte(0x40 | (packed.len() >> 8) as u8);
        w.byte(packed.len() as u8);
        w.bytes(&packed);
    }
    w.byte(0);
}

/// A stream of zstd in one piece, in which each block of four bytes stands for 128 KiB of the same one.
fn blown_up(w: &mut Writer, blocks: usize) {
    let mut packed = vec![0x28, 0xb5, 0x2f, 0xfd, 0, 0x38];
    (0..blocks.min(4000)).for_each(|_| packed.extend([2, 0, 0x10, b'z']));
    w.byte(0x40 | (packed.len() >> 8) as u8);
    w.byte(packed.len() as u8);
    w.bytes(&packed);
}

struct Sender {
    peer: Peer,
    lists: Known,
    writer: Lists,
    fresh: Vec<(Entry, Vec<u8>)>,
    /// How many "done" came.
    dones: usize,
    more: bool,
    client: bool,
}
impl Sender {
    fn end(&mut self, error: i32) {
        let a = self.peer.a.clone();
        let start = self.lists.last().map_or(i32::from(a.has(can::PARTS)), |(start, all)| start + all.len() as i32 + 1);
        let mut entries = std::mem::take(&mut self.fresh);
        for (at, (e, _)) in entries.iter_mut().enumerate() {
            if e.flags & flag::FIRST_LINK != 0 {
                e.link = Some((0, i64::from(start) + at as i64));
            }
        }
        let writer = &mut self.writer;
        self.peer.send(|w| {
            entries.iter().for_each(|(e, _)| writer.write(w, &a, start, e));
            Lists::end(w, &a, error);
            if !a.has(can::PARTS) && !a.options.numeric {
                for _ in [a.options.owner, a.options.group].iter().filter(|yes| **yes) {
                    if a.protocol >= 30 { w.varint(0) } else { w.int(0) }
                    if a.has(can::ID0) {
                        w.byte(0);
                    }
                }
            }
            if a.protocol < 30 {
                w.int(0);
            }
        });
        entries.sort_by(|a, b| order(32, (&a.0.name, a.0.is_folder()), (&b.0.name, b.0.is_folder())));
        self.lists.push((start, entries));
    }
    fn no_more(&mut self) {
        if self.peer.a.has(can::PARTS) && std::mem::take(&mut self.more) {
            self.peer.index(NO_MORE_LISTS);
        }
    }
    /// Answer COUNT questions as they should be, or all. CHANGE can change an answer.
    fn serve(&mut self, count: usize, chance: &mut Option<Chance>) {
        let a = self.peer.a.clone();
        let mut served = 0;
        while served < count {
            if let Some(chance) = chance {
                self.surprise(chance);
            }
            let index = self.peer.hear();
            match index {
                DONE => {
                    self.dones += 1;
                    let lists = if a.protocol >= 30 { self.lists.len() } else { 0 };
                    let last = lists + if a.protocol >= 31 { 3 } else if a.protocol >= 29 { 2 } else { 1 };
                    if self.dones > last {
                        gone();
                    }
                    self.peer.index(DONE);
                    if self.dones == lists + if a.protocol >= 29 { 2 } else { 1 } && !self.client {
                        self.peer.send(|w| (0..if a.protocol >= 29 { 5 } else { 3 }).for_each(|_| if a.protocol >= 30 { w.var(77, 3) } else { w.long(77) }));
                    }
                }
                DELETED => self.peer.read(|r| (0..5).try_for_each(|_| r.varint().map(drop))),
                index => {
                    served += 1;
                    let mut item = Item::read(&mut self.peer, index);
                    if item.flags & DATA == 0 || a.options.dry {
                        if let Some(chance) = chance {
                            twist(&mut item, chance);
                        }
                        item.write(&mut self.peer);
                        continue;
                    }
                    item.long = known(&self.lists, index).map_or(0, |(e, _)| e.attrs.xattrs.iter().map(|one| one.size).find(|size| *size > 1000).unwrap_or(0));
                    let mut head = self.head();
                    let data = known(&self.lists, index).map(|(_, data)| data.clone()).unwrap_or_default();
                    let blown = data.strip_prefix(b"blow up ").and_then(|n| std::str::from_utf8(n).ok()?.parse().ok());
                    let mut sum = sums::whole(&a, &data);
                    if let Some(chance) = chance {
                        if chance.is(20) {
                            twist(&mut item, chance);
                        }
                        if chance.is(10) {
                            twist_head(&mut head, chance);
                        }
                        if chance.is(20) {
                            sum[0] ^= 1;
                        }
                        if chance.is(30) {
                            item.write(&mut self.peer);
                            self.peer.send(|w| write_head(w, head));
                            self.garbage(chance);
                            continue;
                        }
                    }
                    item.write(&mut self.peer);
                    self.peer.send(|w| {
                        write_head(w, head);
                        match blown {
                            Some(blocks) => {
                                blown_up(w, blocks);
                                w.byte(0);
                            }
                            None => literal(w, &a, &data),
                        }
                        w.bytes(&sum);
                    });
                }
            }
        }
    }
    fn head(&mut self) -> [i32; 4] {
        let appends = self.peer.a.options.append;
        let head = self.peer.read(|r| Ok([r.int()?, r.int()?, r.int()?, r.int()?]));
        if !appends {
            for _ in 0..head[0] {
                self.peer.read(|r| r.take(4 + head[2] as usize).map(drop));
            }
        }
        head
    }
    /// Data of a file by chance.
    fn garbage(&mut self, chance: &mut Chance) {
        let a = self.peer.a.clone();
        self.peer.send(|w| {
            if a.squeeze == Squeeze::Zstd && chance.is(50) {
                blown_up(w, chance.one(&[1, 100, 400]));
            }
            for _ in 0..chance.below(6) {
                match chance.below(6) {
                    0 => w.int(chance.one(&[-1, -2, -100, i32::MIN, i32::MAX, 1 << 20])),
                    1 | 2 => {
                        let n = chance.one(&[1, 700, 40_000]);
                        w.int(n);
                        w.bytes(&vec![0x5a; n as usize]);
                    }
                    3 => (0..chance.below(40)).for_each(|_| w.byte(chance.next() as u8)),
                    4 => w.byte(chance.one(&[0x20, 0x21, 0x40, 0x7f, 0x80, 0xbf, 0xc0, 0xff])),
                    _ => w.int(-1 - chance.below(5) as i32),
                }
            }
            if a.squeeze == Squeeze::None { w.int(0) } else { w.byte(0) }
            w.bytes(&vec![chance.next() as u8; a.sum.size()]);
        });
    }
    /// Something that nobody asked for.
    fn surprise(&mut self, chance: &mut Chance) {
        let a = self.peer.a.clone();
        if chance.is(75) {
            return;
        }
        let indexes = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 100, i32::MAX, -5, LIST_OF, LIST_OF - 1, LIST_OF - 3, DELETED];
        match chance.below(8) {
            0 => {
                let kind = chance.one(&[kind::ERROR, kind::INFO, kind::REFUSED, kind::WARNING, kind::DELETED, kind::SUCCESS, kind::NOT_SENT, kind::IO_ERROR, kind::EXIT, kind::TIMEOUT, 77]);
                let text = chance.one(&[&b"\x1b[2J\x07text\n"[..], b"", &[0; 4], &[0, 1, 0, 0], &[3, 0, 0, 0], &[255; 4], &[7; 9]]);
                self.peer.message(kind, text);
            }
            1..=4 => {
                let mut item = Item { index: chance.one(&indexes), flags: chance.next() as u16, base: chance.next() as u8, name: chance.one(&["a", "../a", "..", "", "/etc/passwd"]).into(), ..Item::default() };
                if chance.is(70) {
                    item.flags |= DATA;
                }
                item.write(&mut self.peer);
                if item.index >= 0 && item.flags & DATA != 0 {
                    let mut head = [1, 1, 2, 0];
                    twist_head(&mut head, chance);
                    self.peer.send(|w| write_head(w, head));
                    self.garbage(chance);
                }
            }
            5 if a.has(can::PARTS) => {
                self.peer.index(LIST_OF - chance.below(6) as i32);
                self.fresh = wild_list(chance);
                self.end(0);
            }
            6 => self.peer.index(chance.one(&indexes)),
            _ => self.peer.send(|w| (0..chance.below(30)).for_each(|_| w.byte(chance.next() as u8))),
        }
    }
}
fn write_head(w: &mut Writer, head: [i32; 4]) {
    head.into_iter().for_each(|n| w.int(n));
}
fn twist(item: &mut Item, chance: &mut Chance) {
    match chance.below(5) {
        0 => item.flags = chance.next() as u16,
        1 => item.base = chance.next() as u8,
        2 => item.name = chance.one(&["../../outside/secret", "a", "", "/etc/passwd", ".."]).into(),
        3 => item.index = chance.below(12) as i32,
        _ => item.values = vec![(chance.one(&[1, 2, 1000, i32::MAX, -1]), vec![b'v'; chance.one(&[0, 5, 33, 100_000])])],
    }
}
fn twist_head(head: &mut [i32; 4], chance: &mut Chance) {
    let at = chance.below(4) as usize;
    head[at] = chance.one(&[0, 1, 2, 16, 17, 64, 700, 1 << 17, 1 << 29, i32::MAX, -1, i32::MIN]);
}
/// Names, modes, and the rest that a sender could try.
fn wild_list(chance: &mut Chance) -> Vec<(Entry, Vec<u8>)> {
    let mut out = Vec::new();
    let long = "x".repeat(300);
    let longer = format!("..{}", "y".repeat(65_536));
    let deep = "d/".repeat(3000) + "f";
    let names = [
        ".", "a", "b", "c", "d", "d/a", "d/b", "d/d", "d/d/a", ".old", ".old/a", ".old/d", ".old/d/a", ".part", ".part/a", "d/.part", "d/.part/a", "tmp", "tmp/a", "other", "other/a", "other/d",
        "other/d/a", "a~", "out", "out/secret", "d/out/new", "e", "e/f", "e/f/g", "l", "l/x",
    ];
    let bad = ["..", "../outside/secret", "/etc/passwd", "a/../../outside/x", "", "a//b", "./a", "d/", "d/.", &long, &longer, &deep, "a\nb", "a\x1b[2Jb", "...", "a/..", "\\#141"];
    if chance.is(80) {
        out.push((Entry { name: b".".to_vec(), mode: 0o40755, time: 1_000_000_000, flags: flag::TOP, ..Entry::default() }, Vec::new()));
    }
    for _ in 0..chance.below(24) {
        let name = if chance.is(4) { chance.one(&bad) } else { chance.one(&names) };
        let mode = match chance.below(100) {
            0..55 => FILE | 0o644,
            55..75 => FOLDER | 0o755,
            75..92 => LINK | 0o777,
            92..94 => 0,
            94 => 0o010644,
            95 => 0o020666,
            96 => 0o140777,
            97 => chance.next() as u32,
            98 => FILE | 0o7777,
            _ => 0o644,
        };
        let data = vec![b'n'; chance.one(&[0, 1, 5, 700, 3000, 70_000])];
        let size = if chance.is(5) { chance.one(&[-1, 0, i64::MAX, i64::MIN, 1 << 40]) } else { data.len() as i64 };
        let mut e = Entry { name: name.into(), mode, size, time: chance.one(&[1_000_000_000, 1_000_000_000, 0, -1, i64::MAX, i64::MIN, 1 << 33]), ..Entry::default() };
        if e.is_folder() {
            e.flags = chance.one(&[flag::TOP, 0, flag::SAME_MAJOR]);
        }
        if e.kind() == LINK {
            e.target = chance.one(&["../outside", "../outside/secret", "/etc", "d", "a", "..", ".", "", &longer]).as_bytes().into();
        }
        if chance.is(3) {
            e.nanos = chance.one(&[-1, i32::MAX, 999_999_999]);
        }
        if chance.is(8) {
            e.flags |= flag::LINKED | if chance.is(50) { flag::FIRST_LINK } else { 0 };
            e.link = Some((0, chance.one(&[0, 1, 2, 3, 5, 1000, -1, i64::from(i32::MAX)])));
        }
        if chance.is(20) {
            let names = ["user.a", "user.rsync.%stat", "system.posix_acl_access", "", "security.x", &long, "trusted.t"];
            e.attrs.xattrs = vec![Xattr { name: chance.one(&names).into(), size: chance.one(&[5, 5, 0, 32, 33, 1000]), value: b"value".to_vec() }].into();
            let xattrs = &e.attrs.xattrs[0];
            let value = if xattrs.size > 32 { vec![7; 16] } else { vec![7; xattrs.size] };
            e.attrs.xattrs = vec![Xattr { name: xattrs.name.clone(), size: xattrs.size, value }].into();
        }
        if chance.is(2) {
            e.attrs.xattrs = long_values(chance.one(&[1, 3, 9]), chance.one(&[40_000, 2_000_000])).into();
        }
        out.push((e, data));
    }
    out
}

/// This side sends.
fn sends(mut it: Sender, script: Result<Vec<Step>, Chance>) {
    let a = it.peer.a.clone();
    if !it.client {
        // The rules, and the names of --files-from.
        if a.options.filters(a.protocol) {
            loop {
                let n = it.peer.read(|r| r.count());
                if n == 0 {
                    break;
                }
                it.peer.read(|r| r.take(n).map(drop));
            }
        }
        if a.options.names_in {
            let mut last = 0;
            loop {
                let b = it.peer.read(|r| r.byte());
                if b == 0 && last == 0 {
                    break;
                }
                last = b;
            }
        }
    } else if a.options.filters(a.protocol) {
        it.peer.send(|w| w.int(0));
    }
    let steps = match script {
        Ok(steps) => steps,
        Err(mut chance) => {
            it.fresh = wild_list(&mut chance);
            it.end(chance.one(&[0, 0, 0, 0, 1, -1]));
            for _ in 0..chance.below(3) {
                if a.has(can::PARTS) {
                    let number = it.lists.len() as i32 - i32::from(chance.is(10));
                    it.peer.index(LIST_OF - number);
                    it.fresh = wild_list(&mut chance);
                    if let Some((_, last)) = it.lists.first() {
                        // Most of the lists are of the folder that they say.
                        let folder = last.iter().filter(|(e, _)| e.is_folder()).nth(number as usize).map(|(e, _)| e.name.clone());
                        if let Some(folder) = folder.filter(|_| chance.is(85)) {
                            it.fresh.retain(|(e, _)| e.name != b".");
                            for (e, _) in &mut it.fresh {
                                let last = e.name.rsplit(|b| *b == b'/').next().unwrap_or_default().to_vec();
                                e.name = [&folder[..], b"/", &last].concat();
                            }
                        }
                    }
                    it.end(0);
                }
            }
            if chance.is(95) {
                it.no_more();
            }
            let mut chance = Some(chance);
            it.serve(usize::MAX, &mut chance);
            return;
        }
    };
    for step in steps {
        match &*step.0 {
            "entry" => it.fresh.push(step.entry()),
            // Many entries with one name in front of a number.
            "entries" => {
                let (e, _) = step.entry();
                for n in 0..step.number("count").unwrap_or(1) {
                    let name = [&e.name[..], n.to_string().as_bytes()].concat();
                    it.fresh.push((Entry { name, ..e.clone() }, Vec::new()));
                }
            }
            "end" => it.end(step.number("error").unwrap_or(0) as i32),
            "list" => it.peer.index(LIST_OF - step.number("of").unwrap_or(0) as i32),
            "whole" => it.no_more(),
            "serve" => it.serve(step.number("count").map_or(usize::MAX, |n| n as usize), &mut None),
            "item" => {
                let item = Item {
                    index: step.number("index").unwrap_or(0) as i32,
                    flags: step.number("flags").map_or(DATA, |n| n as u16),
                    base: step.number("base").unwrap_or(0) as u8,
                    name: step.text("name"),
                    ..Item::default()
                };
                item.write(&mut it.peer);
                if item.flags & DATA != 0 {
                    let head = step.numbers("head");
                    let mut data = step.text("data");
                    let sum = sums::whole(&a, if step.1.contains_key("guess") { data = step.text("guess"); &data } else { &data });
                    it.peer.send(|w| {
                        write_head(w, std::array::from_fn(|n| head.get(n).copied().unwrap_or(0) as i32));
                        match step.number("blocks") {
                            Some(n) => {
                                (0..n).for_each(|n| w.int(-1 - n as i32));
                                w.int(0);
                            }
                            None => literal(w, &a, &data),
                        }
                        w.bytes(&sum);
                    });
                }
            }
            // The next question for data, answered with the base, the name, and the head of the script.
            "answer" => {
                let mut item = loop {
                    let index = it.peer.hear();
                    if index >= 0 {
                        let item = Item::read(&mut it.peer, index);
                        if item.flags & DATA != 0 {
                            break item;
                        }
                        item.write(&mut it.peer);
                        continue;
                    }
                    if index == DONE {
                        gone();
                    }
                };
                let asked = it.head();
                let head = step.numbers("head");
                if let Some(base) = step.number("base") {
                    (item.base, item.flags) = (base as u8, item.flags | BASE);
                }
                if step.1.contains_key("name") {
                    (item.name, item.flags) = (step.text("name"), item.flags | NAMED);
                }
                let data = step.text("guess");
                let sum = sums::whole(&a, &data);
                item.write(&mut it.peer);
                it.peer.send(|w| {
                    write_head(w, std::array::from_fn(|n| head.get(n).map_or(asked[n], |n| *n as i32)));
                    (0..step.number("blocks").unwrap_or(0)).for_each(|n| w.int(-1 - n as i32));
                    literal(w, &a, &step.text("data"));
                    w.bytes(&sum);
                });
            }
            "message" => {
                let bytes = step.number("int").map_or_else(|| step.text("text"), |n| (n as i32).to_le_bytes().to_vec());
                it.peer.message(step.number("kind").unwrap_or(2) as u8, &bytes);
            }
            "bytes" => {
                let bytes = step.text("raw");
                it.peer.send(|w| w.bytes(&bytes));
            }
            _ => {}
        }
    }
    it.serve(usize::MAX, &mut None);
}

/// This side receives, and asks for nothing. As rsync 3.5.0 it ends a list when it knows what comes behind it.
fn waits(mut peer: Peer) {
    let a = peer.a.clone();
    let (mut lists, mut start) = (Lists::new(), 1);
    loop {
        let mut entries: Vec<Entry> = Vec::new();
        loop {
            let (state, e, end) = peer.read(|r| {
                let (mut state, mut e) = (lists.clone(), Entry::default());
                let end = state.read(r, &a, start, |n| entries.get(n).cloned(), &mut e)?;
                Ok((state, e, end))
            });
            lists = state;
            if end.is_some() {
                break;
            }
            entries.push(e);
        }
        start += entries.len() as i32 + 1;
        // The answers to the lists that ended stand in between.
        let next = std::iter::repeat_with(|| peer.hear()).find(|n| *n != DONE);
        peer.index(DONE);
        if next == Some(NO_MORE_LISTS) {
            break;
        }
    }
    (0..4).for_each(|_| peer.index(DONE));
    while peer.input.recv_timeout(Duration::from_secs(1)).is_ok() {}
}
/// This side receives. Its rules come first, and then the questions.
fn receives(mut peer: Peer, client: bool, script: Result<Vec<Step>, Chance>) {
    let a = peer.a.clone();
    if client && a.options.filters(a.protocol) {
        peer.send(|w| w.int(0));
    }
    let mut chance = script.err();
    let steps = match &mut chance {
        None => return waits(peer),
        Some(chance) => chance.below(40),
    };
    let chance = chance.as_mut().unwrap_or_else(|| gone());
    for _ in 0..steps {
        let indexes = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 100, i32::MAX, -5, LIST_OF, DELETED, DONE];
        match chance.below(12) {
            0 => {
                let kind = chance.one(&[kind::ERROR, kind::INFO, kind::SUCCESS, kind::SUCCESS, kind::SUCCESS, kind::DELETED, kind::EXIT, kind::IO_ERROR, kind::NOT_SENT, 99]);
                let index = chance.one(&indexes);
                if peer.framed.0 {
                    peer.message(kind, &index.to_le_bytes());
                }
            }
            1 => peer.send(|w| (0..chance.below(20)).for_each(|_| w.byte(chance.next() as u8))),
            _ => {
                let mut item = Item { index: chance.one(&indexes), flags: chance.one(&[DATA, DATA | NEW, DATA | BASE, DATA | NAMED, NAMED, XATTR]), base: chance.next() as u8, name: b"../x".to_vec(), ..Item::default() };
                if chance.is(10) {
                    twist(&mut item, chance);
                }
                peer.index(item.index);
                if item.index < 0 {
                    continue;
                }
                if a.protocol >= 29 {
                    peer.send(|w| {
                        w.short(item.flags);
                        if item.flags & BASE != 0 {
                            w.byte(item.base);
                        }
                        if item.flags & NAMED != 0 {
                            w.string(&item.name);
                        }
                        if item.flags & XATTR != 0 && a.options.xattrs {
                            w.varint(chance.one(&[1, 2, 100, i32::MAX, -1]));
                            w.varint(0);
                        }
                    });
                }
                if item.flags & DATA != 0 && !a.options.dry {
                    let count = chance.one(&[0, 0, 1, 3, 100]);
                    let mut head = [count, chance.one(&[1, 700, 1 << 17]), chance.one(&[2, 16]), 0];
                    if chance.is(25) {
                        twist_head(&mut head, chance);
                    }
                    peer.send(|w| {
                        write_head(w, head);
                        for _ in 0..count {
                            w.int(chance.one(&[0, 1, -1, 0x5a5a]));
                            w.bytes(&vec![0; head[2].clamp(0, 64) as usize]);
                        }
                    });
                }
            }
        }
    }
    let dones = chance.below(12);
    for _ in 0..dones {
        peer.index(DONE);
    }
    // Read what comes until the other side ends, or for a second.
    drop(peer.out.take());
    while peer.input.recv_timeout(Duration::from_secs(1)).is_ok() {}
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let script = args.remove(0);
    let guest = args.first().is_some_and(|arg| arg == "--guest");
    let client = guest || args.first().is_some_and(|arg| arg == "--client");
    let daemon = args.first().is_some_and(|arg| arg == "--daemon");
    let at = args.iter().position(|arg| arg == "--server").unwrap_or(0);
    let options = Options::parse(args[at + 1..].iter().map(String::as_bytes));
    let (mut from, out): (Box<dyn std::io::Read + Send>, Box<dyn Write>) = match client {
        true if guest => {
            let port = args[1].parse::<u16>().expect("a port");
            let line = std::net::TcpStream::connect(("127.0.0.1", port)).expect("a daemon");
            (Box::new(line.try_clone().expect("a line")), Box::new(line))
        }
        true => {
            let mut child = Command::new(&args[1]).args(&args[2..]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("a server");
            let ends = (child.stdout.take().expect("a pipe"), child.stdin.take().expect("a pipe"));
            // The status of the server is that of this program.
            std::thread::spawn(move || {
                let status = child.wait().expect("a status");
                let signal = std::os::unix::process::ExitStatusExt::signal(&status).map_or(0, |n| 128 + n);
                std::thread::sleep(Duration::from_millis(20));
                std::process::exit(status.code().unwrap_or(signal));
            });
            (Box::new(ends.0), Box::new(ends.1))
        }
        false => (Box::new(std::io::stdin()), Box::new(std::io::stdout())),
    };
    let (send, input) = channel();
    std::thread::spawn(move || {
        let mut bytes = vec![0; 1 << 16];
        while let Ok(n @ 1..) = from.read(&mut bytes) {
            if send.send(bytes[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let mut chance = None;
    let mut steps = Vec::new();
    let mut protocol = 32;
    match script.strip_prefix("seed:") {
        Some(seed) => {
            let mut it = Chance(seed.parse::<u64>().expect("a number").wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
            protocol = it.one(&[32, 32, 32, 31, 30, 29, 28, 27]);
            if options.acls || options.xattrs {
                protocol = protocol.max(30);
            }
            chance = Some(it);
        }
        None => steps = std::fs::read_to_string(&script).expect("a script").lines().map(Step::read).collect(),
    }
    if let Some(step) = steps.iter().find(|step| step.0 == "protocol") {
        protocol = step.number("of").unwrap_or(32) as i32;
    }
    let a = Agreed { protocol, can: 0, seed: 0, sum: Sum::OldMd4, list_sum: Sum::OldMd4, seed_last: false, squeeze: Squeeze::None, options };
    let mut peer = Peer { out: Some(out), input, raw: Vec::new(), data: Vec::new(), framed: (false, false), a, said: Indexes::new(protocol), heard: Indexes::new(protocol) };
    let told = match &mut chance {
        Some(chance) if daemon => Some(peer.greet(chance, protocol)),
        Some(chance) if guest => Some(peer.visit(chance, protocol, &args[2], &args[at..])),
        _ => None,
    };
    peer.agree(client, protocol, told);
    let script = chance.map_or(Ok(steps), Err);
    if client != peer.a.options.server_sends {
        sends(Sender { peer, lists: Vec::new(), writer: Lists::new(), fresh: Vec::new(), dones: 0, more: true, client }, script);
    } else {
        receives(peer, client, script);
    }
    if client && !guest {
        // The thread that waits for the server ends the run.
        std::thread::sleep(Duration::from_secs(30));
        std::process::exit(99);
    }
}
