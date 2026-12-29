//! A small sender and a small receiver, written from docs/rsync-protocol.md, copy a folder with a real
//! `rsync --server` in both directions. Where there is no rsync (or this one was not asked for), the test
//! says so and ends: set BU_RSYNC_REFERENCE to the program to run it.
use bu_rsync::data::Head;
use bu_rsync::explain::item;
use bu_rsync::frame::kind;
use bu_rsync::list::{flag, order, Entry, Lists, FILE, FOLDER, LINK};
use bu_rsync::plan::{can, Agreed, Options, Squeeze, Sum};
use bu_rsync::sums;
use bu_rsync::wire::{Indexes, Reader, Result, Source, Writer, DELETED, DONE, LIST_OF, NO_MORE_LISTS};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, SystemTime};

/// The conversation with a server.
struct Peer {
    server: Child,
    out: Option<ChildStdin>,
    input: Receiver<Vec<u8>>,
    /// What came and is not read yet: with its frames, and without them.
    raw: Vec<u8>,
    data: Vec<u8>,
    framed: bool,
    agreed: Agreed,
    /// The errors that the server told.
    said: Vec<String>,
}

impl Peer {
    fn new(program: &str, protocol: i32, server: &[String]) -> Self {
        let mut child = Command::new(program)
            .args(server)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("rsync starts");
        let mut from = child.stdout.take().expect("a pipe");
        let (send, input) = channel();
        std::thread::spawn(move || {
            let mut bytes = [0; 1 << 16];
            while let Ok(n @ 1..) = from.read(&mut bytes) {
                if send.send(bytes[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let options = Options::parse(server.iter().map(|arg| arg.as_bytes()));
        let agreed = Agreed {
            protocol, can: 0, seed: 0, sum: Sum::OldMd4, list_sum: Sum::OldMd4, seed_last: false,
            squeeze: Squeeze::None, options,
        };
        let out = child.stdin.take();
        let mut it = Self { server: child, out, input, raw: Vec::new(), data: Vec::new(), framed: false, agreed, said: Vec::new() };
        it.start();
        it
    }
    /// The versions, the flags, the names of the sums, and the seed.
    fn start(&mut self) {
        let protocol = self.agreed.protocol;
        self.raw_send(|w| w.int(protocol));
        assert!(self.read(|r| r.int()) >= protocol, "the server's version");
        if protocol >= 30 {
            self.agreed.can = self.read(|r| r.varint()) as u32;
            assert!(self.agreed.has(can::NAMES));
            self.raw_send(|w| w.string(b"md5"));
            let names = self.read(|r| r.string().map(<[u8]>::to_vec));
            assert!(names.split(|b| *b == b' ').any(|name| name == b"md5"));
            (self.agreed.sum, self.agreed.list_sum) = (Sum::Md5, Sum::Md5);
        }
        self.agreed.seed = self.read(|r| r.int());
        // From here on what the server says comes in frames.
        self.framed = true;
        self.raw = std::mem::take(&mut self.data);
        self.unframe();
    }
    fn raw_send(&mut self, write: impl FnOnce(&mut Writer)) {
        let mut w = Writer::default();
        write(&mut w);
        self.out.as_mut().expect("open").write_all(&w.0).expect("the server reads");
    }
    /// From protocol 30 on in frames.
    fn send(&mut self, write: impl FnOnce(&mut Writer)) {
        let framed = self.agreed.protocol >= 30;
        let mut w = Writer::default();
        write(&mut w);
        self.raw_send(|out| match framed {
            true => bu_rsync::frame::write(out, kind::DATA, &w.0),
            false => out.bytes(&w.0),
        });
    }
    fn unframe(&mut self) {
        if !self.framed {
            return self.data.append(&mut self.raw);
        }
        let mut at = 0;
        while let Some(head) = self.raw[at..].first_chunk::<4>() {
            let head = u32::from_le_bytes(*head);
            let Some(payload) = self.raw[at + 4..].get(..head as usize & 0xff_ffff) else { break };
            match (head >> 24) as u8 - 7 {
                kind::DATA => self.data.extend_from_slice(payload),
                kind::INFO | kind::ERROR => self.said.push(String::from_utf8_lossy(payload).into_owned()),
                _ => {}
            }
            at += 4 + payload.len();
        }
        self.raw.drain(..at);
    }
    /// Read one thing, waiting for as much of it as it takes.
    fn read<T>(&mut self, mut one: impl FnMut(&mut Reader<'_>) -> Result<T>) -> T {
        loop {
            let mut r = Reader::new(&self.data);
            let fault = match one(&mut r) {
                Ok(value) => {
                    let used = r.at();
                    self.data.drain(..used);
                    return value;
                }
                Err(fault) => fault,
            };
            match self.input.recv_timeout(Duration::from_secs(30)) {
                Ok(more) => self.raw.extend(more),
                Err(_) => panic!("{fault:?}, and nothing more came: {:02x?}, {:?}", self.data, self.said),
            }
            self.unframe();
        }
    }
    fn index(&mut self, indexes: &mut Indexes) -> i32 {
        self.read(|r| {
            let mut next = indexes.clone();
            let index = next.read(r)?;
            *indexes = next;
            Ok(index)
        })
    }
    fn say(&mut self, indexes: &mut Indexes, index: i32) {
        self.send(|w| indexes.write(w, index));
    }
    /// The flags of an item, and what goes with them.
    fn item(&mut self) -> u16 {
        if self.agreed.protocol < 29 {
            return item::TRANSFER;
        }
        self.read(|r| {
            let flags = r.short()?;
            if flags & item::BASIS != 0 {
                r.byte()?;
            }
            if flags & item::NAME != 0 {
                r.string()?;
            }
            Ok(flags)
        })
    }
    fn deleted(&mut self) -> [i32; 5] {
        self.read(|r| {
            let mut counts = [0; 5];
            for n in &mut counts {
                *n = r.varint()?;
            }
            Ok(counts)
        })
    }
    /// Nothing is left to say, and the server ends well.
    fn end(mut self) {
        drop(self.out.take());
        while let Ok(more) = self.input.recv_timeout(Duration::from_secs(30)) {
            self.raw.extend(more);
        }
        self.unframe();
        assert_eq!((self.raw.len(), &self.data[..]), (0, &[][..]), "bytes behind the end: {:?}", self.said);
        assert!(self.server.wait().expect("a status").success(), "{:?}", self.said);
    }
}

/// Where the data of a file differs from blocks that the receiver has, and which blocks they are.
fn differences(a: &Agreed, data: &[u8], head: &Head, blocks: &HashMap<u32, Vec<(usize, Vec<u8>)>>, w: &mut Writer) {
    let literal = |w: &mut Writer, bytes: &[u8]| {
        for part in bytes.chunks(1 << 15) {
            w.int(part.len() as i32);
            w.bytes(part);
        }
    };
    let (mut from, mut at) = (0, 0);
    while at < data.len() {
        let found = [head.block, head.rest].into_iter().filter(|n| *n > 0 && at + n <= data.len()).find_map(|n| {
            let here = &data[at..at + n];
            let candidates = blocks.get(&sums::rolling(here))?;
            let strong = sums::Strong::new(a).of(here);
            candidates.iter().find(|(i, sum)| head.length(*i) == n && strong.starts_with(sum)).map(|(i, _)| (*i, n))
        });
        match found {
            Some((i, n)) => {
                literal(w, &data[from..at]);
                w.int(!(i as i32));
                at += n;
                from = at;
            }
            None => at += 1,
        }
    }
    literal(w, &data[from..]);
    w.int(0);
}

/// What is in a folder, as entries, each list in the order in which it is sent.
fn scan(root: &Path, folder: &Path, out: &mut Vec<Entry>) {
    let mut names: Vec<PathBuf> = fs::read_dir(root.join(folder)).expect("a folder").map(|e| folder.join(e.expect("an entry").file_name())).collect();
    names.sort();
    out.extend(names.iter().map(|name| entry(root, name)));
}
fn entry(root: &Path, name: &Path) -> Entry {
    let path = root.join(name);
    let info = fs::symlink_metadata(&path).expect("it is there");
    let target = if info.is_symlink() { fs::read_link(&path).expect("a link").into_os_string().into_vec() } else { Vec::new() };
    let name = if name.as_os_str().is_empty() { b".".to_vec() } else { name.as_os_str().as_bytes().to_vec() };
    Entry { name, size: info.size() as i64, time: info.mtime(), mode: info.mode(), target: target.into(), ..Entry::default() }
}
fn path(root: &Path, e: &Entry) -> PathBuf {
    root.join(std::ffi::OsStr::from_bytes(&e.name))
}

/// The lists with the index of the first entry of each.
type Known = Vec<(i32, Vec<Entry>)>;
fn known(lists: &Known, index: i32) -> Option<&Entry> {
    let (start, entries) = lists.iter().rev().find(|(start, _)| *start <= index)?;
    entries.get((index - start) as usize)
}

/// Send the folder FROM to rsync, which puts it at TO. Gives how many bytes were sent as they are.
fn send(program: &str, protocol: i32, from: &Path, to: &Path) -> usize {
    let letters = if protocol >= 30 { "-rlpte.iLsfxCIvu" } else { "-rlpt" };
    let args = ["--server", letters, "--delete", ".", &format!("{}/", to.display())].map(String::from);
    let mut peer = Peer::new(program, protocol, &args);
    let a = peer.agreed.clone();
    let parts = a.has(can::PARTS);
    assert_eq!(parts, protocol >= 30);
    // No filter rules.
    if a.options.filters(protocol) {
        peer.send(|w| w.int(0));
    }
    let (mut lists, mut writer, mut announced) = (Known::new(), Lists::new(), Indexes::new(protocol));
    let mut first = vec![entry(from, Path::new(""))];
    first[0].flags = flag::TOP;
    scan(from, Path::new(""), &mut first);
    let mut i = 0;
    while !parts && i < first.len() {
        if i > 0 && first[i].is_folder() {
            let name = PathBuf::from(std::ffi::OsString::from_vec(first[i].name.clone()));
            scan(from, &name, &mut first);
        }
        i += 1;
    }
    let mut start = i32::from(parts);
    let mut next = Some((None, first));
    let mut folders: Vec<Vec<u8>> = Vec::new();
    let mut asked = 0;
    while let Some((number, mut entries)) = next.take() {
        peer.send(|w| {
            if let Some(number) = number {
                announced.write(w, LIST_OF - number);
            }
            for e in &entries {
                writer.write(w, &a, start, e);
            }
            Lists::end(w, &a, 0);
            if protocol < 30 {
                w.int(0);
            }
        });
        entries.sort_by(|a, b| order(protocol, (&a.name, a.is_folder()), (&b.name, b.is_folder())));
        folders.extend(entries.iter().filter(|e| e.is_folder()).map(|e| e.name.clone()));
        let after = start + entries.len() as i32 + 1;
        lists.push((start, entries));
        start = after;
        // Folder 0 is the one whose content the first list has.
        asked += 1;
        if let Some(name) = folders.get(asked).filter(|_| parts) {
            let mut entries = Vec::new();
            scan(from, &PathBuf::from(std::ffi::OsString::from_vec(name.clone())), &mut entries);
            next = Some((Some(asked as i32), entries));
        }
    }
    if parts {
        peer.send(|w| announced.write(w, NO_MORE_LISTS));
    }
    let mut asks = Indexes::new(protocol);
    let (mut done, mut literal) = (0, 0);
    let last = if protocol < 29 { 2 } else { lists.len() + 2 };
    loop {
        match peer.index(&mut asks) {
            DONE => {
                done += 1;
                if done <= last {
                    peer.say(&mut announced, DONE);
                } else if protocol < 31 || done > last + 1 {
                    break;
                } else {
                    peer.say(&mut announced, DONE);
                }
            }
            DELETED => assert_eq!(peer.deleted(), [1, 0, 0, 0, 0], "what --delete removed"),
            index => {
                let flags = peer.item();
                if flags & item::TRANSFER == 0 {
                    // What the receiver did itself is said back to it.
                    peer.send(|w| {
                        announced.write(w, index);
                        w.short(flags);
                    });
                    continue;
                }
                let head = peer.read(|r| Head::read(r, &a));
                let mut blocks: HashMap<u32, Vec<(usize, Vec<u8>)>> = HashMap::new();
                for i in 0..head.count {
                    let (sum, strong) = peer.read(|r| Ok((r.int()? as u32, r.take(head.strong)?.to_vec())));
                    blocks.entry(sum).or_default().push((i, strong));
                }
                let e = known(&lists, index).expect("an index of ours");
                let data = fs::read(path(from, e)).expect("a file of ours");
                let mut w = Writer::default();
                differences(&a, &data, &head, &blocks, &mut w);
                literal += w.0.len();
                w.bytes(&sums::whole(&a, &data));
                peer.send(|out| {
                    announced.write(out, index);
                    if protocol >= 29 {
                        out.short(flags);
                    }
                    head.write(out);
                    out.bytes(&w.0);
                });
            }
        }
    }
    peer.end();
    literal
}

/// Get the folder FROM from rsync, and put it at TO. Gives how many bytes came as they are.
fn receive(program: &str, protocol: i32, from: &Path, to: &Path) -> usize {
    let letters = if protocol >= 30 { "-rlpte.iLsfxCIvu" } else { "-rlpt" };
    let args = ["--server", "--sender", letters, ".", &format!("{}/", from.display())].map(String::from);
    let mut peer = Peer::new(program, protocol, &args);
    let a = peer.agreed.clone();
    let parts = a.has(can::PARTS);
    peer.send(|w| w.int(0));
    let (mut lists, mut reader, mut said) = (Known::new(), Lists::new(), Indexes::new(protocol));
    let mut start = i32::from(parts);
    // A folder with more than about 1,000 files would need questions between the lists.
    loop {
        let mut entries: Vec<Entry> = Vec::new();
        loop {
            let next = peer.read(|r| {
                let mut state = reader.clone();
                let mut e = Entry::default();
                let end = state.read(r, &a, start, |n| entries.get(n).cloned(), &mut e)?;
                reader = state;
                Ok((e, end))
            });
            match next {
                (e, None) => entries.push(e),
                (_, Some(error)) => {
                    assert_eq!(error, 0);
                    break;
                }
            }
        }
        entries.sort_by(|a, b| order(protocol, (&a.name, a.is_folder()), (&b.name, b.is_folder())));
        let after = start + entries.len() as i32 + 1;
        lists.push((start, entries));
        start = after;
        if !parts {
            break;
        }
        match peer.index(&mut said) {
            NO_MORE_LISTS => break,
            index => assert!(index <= LIST_OF),
        }
    }
    if protocol < 30 {
        assert_eq!(peer.read(|r| r.int()), 0, "the error number");
    }
    let mut asks = Indexes::new(protocol);
    let mut wanted = HashMap::new();
    let mut again = Vec::new();
    for (start, entries) in &lists {
        for (i, e) in entries.iter().enumerate() {
            let path = path(to, e);
            match e.kind() {
                FOLDER => fs::create_dir_all(&path).expect("a folder"),
                LINK => {
                    let _ = fs::remove_file(&path);
                    symlink(std::ffi::OsStr::from_bytes(&e.target), &path).expect("a link");
                }
                FILE => {
                    let had = fs::symlink_metadata(&path).ok();
                    if had.as_ref().is_some_and(|had| (had.size() as i64, had.mtime()) == (e.size, e.time)) {
                        again.push(e.clone());
                        continue;
                    }
                    let old = had.map_or_else(Vec::new, |_| fs::read(&path).expect("the old file"));
                    let index = start + i as i32;
                    let head = ask(&mut peer, &mut asks, index, &old);
                    wanted.insert(index, (e.clone(), old, head));
                }
                kind => panic!("kind {kind:o}"),
            }
        }
    }
    let mut literal = 0;
    // One "done" for each list, one for each of two rounds, and the end.
    let rounds = if protocol < 29 { 2 } else { lists.len() + 2 };
    let mut done = 0;
    peer.say(&mut asks, DONE);
    while done < rounds {
        match peer.index(&mut said) {
            DONE => {
                done += 1;
                if done < rounds || protocol >= 31 {
                    peer.say(&mut asks, DONE);
                }
            }
            index => {
                assert_ne!(peer.item() & item::TRANSFER, 0);
                let (e, old, asked) = wanted.remove(&index).expect("a file that we asked for");
                let head = peer.read(|r| Head::read(r, &a));
                assert_eq!(head, asked);
                let mut new = Vec::new();
                loop {
                    match peer.read(|r| r.int()) {
                        0 => break,
                        n if n > 0 => {
                            new.extend(peer.read(|r| r.take(n as usize).map(<[u8]>::to_vec)));
                            literal += n as usize;
                        }
                        n => {
                            let i = !n as usize;
                            new.extend_from_slice(&old[i * head.block..][..head.length(i)]);
                        }
                    }
                }
                let sum = peer.read(|r| r.take(a.sum.size()).map(<[u8]>::to_vec));
                assert_eq!(sum, sums::whole(&a, &new), "{}", String::from_utf8_lossy(&e.name));
                assert_eq!(new.len() as i64, e.size);
                fs::write(path(to, &e), new).expect("the new file");
                again.push(e);
            }
        }
    }
    assert!(wanted.is_empty());
    let mut numbers = [0; 5];
    let count = if protocol >= 29 { 5 } else { 3 };
    for n in &mut numbers[..count] {
        *n = peer.read(|r| if protocol >= 30 { r.var(3) } else { r.long() });
    }
    let all: i64 = lists.iter().flat_map(|(_, entries)| entries).filter(|e| matches!(e.kind(), FILE | LINK)).map(|e| e.size).sum();
    assert_eq!(numbers[2], all, "the size of all files");
    if protocol >= 31 {
        assert_eq!(peer.index(&mut said), DONE);
    }
    peer.say(&mut asks, DONE);
    peer.end();
    again.extend(lists.into_iter().flat_map(|(_, entries)| entries).filter(Entry::is_folder));
    // A folder's time changes with what is put into it: the deepest folders come first, and "." last.
    again.sort_by_key(|e| (e.is_folder(), e.name != b".", std::cmp::Reverse(e.name.len())));
    again.sort_by_key(|e| e.name == b".");
    for e in again {
        let path = path(to, &e);
        fs::set_permissions(&path, fs::Permissions::from_mode(e.mode & 0o7777)).expect("the mode");
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(e.time as u64);
        fs::File::open(&path).and_then(|file| file.set_modified(time)).expect("the time");
    }
    literal
}
/// Ask for a file, with the sums of the blocks of the old one.
fn ask(peer: &mut Peer, asks: &mut Indexes, index: i32, old: &[u8]) -> Head {
    let a = peer.agreed.clone();
    let head = if old.is_empty() {
        Head::default()
    } else {
        let block = sums::block_length(a.protocol, old.len() as u64);
        let strong = sums::strong_length(old.len() as u64, block, a.sum.size());
        Head { count: old.len().div_ceil(block), block, strong, rest: old.len() % block }
    };
    peer.send(|w| {
        asks.write(w, index);
        if a.protocol >= 29 {
            w.short(item::TRANSFER | if old.is_empty() { item::NEW } else { item::SIZE | item::TIME });
        }
        head.write(w);
        for block in old.chunks(head.block.max(1)) {
            w.int(sums::rolling(block) as i32);
            w.bytes(&sums::Strong::new(&a).of(block)[..head.strong]);
        }
    });
    head
}

/// Everything in a folder: name, mode, time, and content.
fn all(root: &Path) -> Vec<(String, u32, i64, Vec<u8>)> {
    let mut entries = vec![entry(root, Path::new(""))];
    let mut i = 0;
    while i < entries.len() {
        if entries[i].is_folder() {
            let name = if i == 0 { PathBuf::new() } else { PathBuf::from(std::ffi::OsString::from_vec(entries[i].name.clone())) };
            scan(root, &name, &mut entries);
        }
        i += 1;
    }
    let mut out: Vec<_> = entries.into_iter().map(|e| {
        let content = match e.kind() {
            FILE => fs::read(path(root, &e)).expect("a file"),
            _ => e.target.to_vec(),
        };
        // The time of a link is not what the small receiver sets.
        (String::from_utf8_lossy(&e.name).into_owned(), e.mode, if e.kind() == LINK { 0 } else { e.time }, content)
    }).collect();
    out.sort();
    out
}

fn noise(size: usize, mut n: u32) -> Vec<u8> {
    (0..size).map(|_| {
        n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (n >> 24) as u8
    }).collect()
}
fn put(root: &Path, name: &str, data: &[u8], mode: u32, time: u64) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().expect("a folder")).expect("the folder");
    fs::write(&path, data).expect("a file");
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).expect("its mode");
    let file = fs::File::open(&path).expect("the file");
    file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(time)).expect("its time");
}

#[test]
fn copies_with_a_real_rsync() {
    let Ok(program) = std::env::var("BU_RSYNC_REFERENCE") else {
        eprintln!("BU_RSYNC_REFERENCE is not set: nothing to talk with");
        return;
    };
    for protocol in [27, 29, 30, 32] {
        for ours_sends in [true, false] {
            let root = std::env::temp_dir().join(format!("bu-rsync-peer-{}-{protocol}-{ours_sends}", std::process::id()));
            let (from, to) = (root.join("from"), root.join("to"));
            fs::create_dir_all(&to).expect("a folder to work in");
            let big = noise(900_000, 7);
            put(&from, "big", &big, 0o644, 1_000_000_000);
            put(&from, "empty", b"", 0o600, 1_000_000_001);
            put(&from, "text", &b"the same line\n".repeat(3000), 0o644, 1_000_000_002);
            put(&from, "folder/run", b"#!/bin/true\n", 0o755, 1_000_000_003);
            put(&from, "folder/deep/er/small", b"x", 0o444, 1_000_000_004);
            put(&from, "folder/a", b"a", 0o644, 1_000_000_005);
            put(&from, "folder.b/c", b"c", 0o644, 1_000_000_006);
            symlink("../big", from.join("folder/link")).expect("a link");
            let copy = |delta: &str| {
                let sent = if ours_sends { send(&program, protocol, &from, &to) } else { receive(&program, protocol, &from, &to) };
                assert_eq!(all(&from), all(&to), "protocol {protocol}, ours sends: {ours_sends}, {delta}");
                sent
            };
            if ours_sends {
                put(&to, "too much", b"--delete removes this", 0o644, 1);
            }
            let first = copy("the first copy");
            assert!(first > 942_000, "{first} bytes for new files");
            // Some bytes more at the beginning, some others in the middle, and fewer at the end.
            let mut big = [&b"put in"[..], &big[..880_000]].concat();
            big[400_000..400_010].fill(b'!');
            put(&from, "big", &big, 0o644, 1_100_000_000);
            put(&from, "empty", b"not empty", 0o600, 1_100_000_001);
            put(&from, "folder/deep/new", b"new", 0o644, 1_100_000_002);
            if ours_sends {
                put(&to, "too much", b"--delete removes this", 0o644, 1);
            }
            let second = copy("the changed copy");
            assert!((1000..8000).contains(&second), "{second} bytes for the changes");
            println!("protocol {protocol}, ours {}: {first} bytes, then {second}", if ours_sends { "sends" } else { "receives" });
            fs::remove_dir_all(&root).expect("our folder");
        }
    }
}
