//! A small writer of the format, and what a reader of it has to do. By hand, `JOURNAL_OUT=FOLDER`
//! keeps the files that it writes, for another reader.
use crate::{
    file::{COMPACT, KEYED, LZ4, XZ, ZSTD},
    hash::{lookup3, sip},
    show::Form,
    *,
};
use bu_time::Zone;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::PathBuf,
};

const FILE: Id = [7; 16];
const HEADER: usize = 272;
const CELLS: usize = 61;

#[derive(Clone, Default)]
struct Message {
    real: u64,
    mono: u64,
    boot: Id,
    fields: Vec<Vec<u8>>,
}

struct Writer {
    bytes: Vec<u8>,
    flags: u32,
    objects: u64,
    /// The last object of each cell's chain, of both tables.
    ends: HashMap<(u8, usize), usize>,
    data: BTreeMap<Vec<u8>, usize>,
    names: BTreeMap<Vec<u8>, usize>,
    last: usize,
}
impl Writer {
    fn put(&mut self, at: usize, number: u64) {
        self.bytes[at..at + 8].copy_from_slice(&number.to_le_bytes());
    }
    fn get(&self, at: usize) -> u64 {
        u64::from_le_bytes(self.bytes[at..at + 8].try_into().unwrap())
    }
    fn object(&mut self, kind: u8, flags: u8, rest: &[u8]) -> usize {
        let at = self.bytes.len();
        self.last = at;
        self.objects += 1;
        self.bytes.extend([kind, flags, 0, 0, 0, 0, 0, 0]);
        self.bytes.extend((16 + rest.len() as u64).to_le_bytes());
        self.bytes.extend(rest);
        self.bytes.resize(self.bytes.len().next_multiple_of(8), 0);
        at
    }
    fn hash(&self, data: &[u8]) -> u64 {
        match self.flags & KEYED {
            0 => lookup3(data),
            _ => sip(&FILE, data),
        }
    }
    /// Puts an object into the chain of its hash. `table` is where the cells are.
    fn chain(&mut self, kind: u8, table: usize, hash: u64, at: usize) {
        let cell = hash as usize % CELLS;
        match self.ends.insert((kind, cell), at) {
            Some(before) => self.put(before + 24, at as u64),
            None => self.put(table + cell * 16, at as u64),
        }
        self.put(table + cell * 16 + 8, at as u64);
    }
    fn pack(&self, data: &[u8]) -> (u8, Vec<u8>) {
        if data.len() < 100 {
            return (0, data.to_vec());
        }
        let mut out = Vec::new();
        match self.flags & (XZ | LZ4 | ZSTD) {
            XZ => {
                let options = bu_xz::Options {
                    format: bu_xz::Format::Xz,
                    threads: 1,
                    ..Default::default()
                };
                bu_xz::encode(data, &mut out, options).unwrap();
                (1, out)
            }
            LZ4 => {
                out.extend((data.len() as u64).to_le_bytes());
                bu_lz4::Blocks::default().pack(data, &mut out);
                (2, out)
            }
            ZSTD => {
                let settings = bu_zstd::Settings::new(3, Some(data.len() as u64));
                bu_zstd::encode_with(data, &mut out, &settings).unwrap();
                (4, out)
            }
            _ => (0, data.to_vec()),
        }
    }
    fn name(&mut self, name: &[u8]) -> usize {
        if let Some(at) = self.names.get(name) {
            return *at;
        }
        let hash = self.hash(name);
        let head = [hash, 0, 0].map(u64::to_le_bytes).concat();
        let at = self.object(2, 0, &[&head, name].concat());
        self.chain(2, HEADER + 2 * 16 + CELLS * 16, hash, at);
        self.names.insert(name.to_vec(), at);
        at
    }
    fn data(&mut self, whole: &[u8]) -> usize {
        if let Some(at) = self.data.get(whole) {
            return *at;
        }
        let hash = self.hash(whole);
        let (flags, packed) = self.pack(whole);
        let mut head = [hash, 0, 0, 0, 0, 0].map(u64::to_le_bytes).concat();
        if self.flags & COMPACT != 0 {
            head.extend([0; 8]);
        }
        let at = self.object(1, flags, &[&head, &packed[..]].concat());
        self.chain(1, HEADER + 16, hash, at);
        let end = whole.iter().position(|&b| b == b'=').unwrap();
        let name = self.name(&whole[..end]);
        let before = self.get(name + 32);
        self.put(at + 32, before);
        self.put(name + 32, at as u64);
        self.data.insert(whole.to_vec(), at);
        at
    }
    /// The list of these places, in arrays that grow: where the first one is, how many there are,
    /// and where the last one is with how much of it is used.
    fn arrays(&mut self, places: &[usize]) -> (usize, u64, u64) {
        let (mut first, mut before, mut rest, mut count) = (0, 0, places, 0);
        let mut used = 0;
        let mut size = 4;
        while !rest.is_empty() {
            let (some, more) = rest.split_at(rest.len().min(size));
            let mut items = vec![0; 8];
            for index in 0..size {
                let at = some.get(index).copied().unwrap_or(0) as u64;
                let width = if self.flags & COMPACT != 0 { 4 } else { 8 };
                items.extend(&at.to_le_bytes()[..width]);
            }
            let at = self.object(6, 0, &items);
            match before {
                0 => first = at,
                before => self.put(before + 16, at as u64),
            }
            used = some.len() as u64;
            (before, rest, count, size) = (at, more, count + 1, size * 2);
        }
        (first, count, before as u64 | used << 32)
    }
}

/// A file with these messages.
fn write(messages: &[Message], flags: u32) -> Vec<u8> {
    let mut w = Writer {
        bytes: vec![0; HEADER],
        flags,
        objects: 0,
        ends: HashMap::new(),
        data: BTreeMap::new(),
        names: BTreeMap::new(),
        last: 0,
    };
    w.object(4, 0, &[0; CELLS * 16]);
    w.object(5, 0, &[0; CELLS * 16]);
    let mut users: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut entries = Vec::new();
    for (number, message) in messages.iter().enumerate() {
        let mut items: Vec<_> = message.fields.iter().map(|field| w.data(field)).collect();
        items.sort_unstable();
        items.dedup();
        let hash = message
            .fields
            .iter()
            .fold(0, |hash, field| hash ^ lookup3(field));
        let mut rest = [number as u64 + 1, message.real, message.mono]
            .map(u64::to_le_bytes)
            .concat();
        rest.extend(message.boot);
        rest.extend(hash.to_le_bytes());
        for &item in &items {
            if flags & COMPACT != 0 {
                rest.extend((item as u32).to_le_bytes());
            } else {
                rest.extend((item as u64).to_le_bytes());
                rest.extend(w.get(item + 16).to_le_bytes());
            }
        }
        let at = w.object(3, 0, &rest);
        entries.push(at);
        for item in items {
            users.entry(item).or_default().push(at);
        }
    }
    let mut lists = 0;
    for (data, places) in &users {
        let (array, count, tail) = w.arrays(&places[1..]);
        lists += count;
        w.put(data + 40, places[0] as u64);
        w.put(data + 48, array as u64);
        w.put(data + 56, places.len() as u64);
        if flags & COMPACT != 0 {
            w.put(data + 64, tail);
        }
    }
    let (array, count, tail) = w.arrays(&entries);
    let none = Message::default();
    let (first, last) = (
        messages.first().unwrap_or(&none),
        messages.last().unwrap_or(&none),
    );
    let tables = (CELLS * 16) as u64;
    let numbers = [
        (88, HEADER as u64),
        (96, (w.bytes.len() - HEADER) as u64),
        (104, HEADER as u64 + 16),
        (112, tables),
        (120, HEADER as u64 + 32 + tables),
        (128, tables),
        (136, w.last as u64),
        (144, w.objects),
        (152, entries.len() as u64),
        (160, entries.len() as u64),
        (168, entries.len().min(1) as u64),
        (176, array as u64),
        (184, first.real),
        (192, last.real),
        (200, last.mono),
        (208, w.data.len() as u64),
        (216, w.names.len() as u64),
        (232, lists + count),
        (256, tail),
        (264, entries.last().map_or(0, |&at| at as u64)),
    ];
    for (at, number) in numbers {
        w.put(at, number);
    }
    w.bytes[..8].copy_from_slice(b"LPKSHHRH");
    // The last message's start of the system is in the header.
    w.bytes[8..12].copy_from_slice(&2u32.to_le_bytes());
    w.bytes[12..16].copy_from_slice(&flags.to_le_bytes());
    w.bytes[24..40].copy_from_slice(&FILE);
    w.bytes[40..56].copy_from_slice(&[8; 16]);
    w.bytes[56..72].copy_from_slice(&last.boot);
    w.bytes[72..88].copy_from_slice(&[9; 16]);
    w.bytes
}

/// Messages of two starts of the system.
fn some(count: u64) -> Vec<Message> {
    let one = |number: u64| {
        let boot = if number < count / 2 { [1; 16] } else { [2; 16] };
        let mut fields = vec![
            format!("MESSAGE=number {number}").into_bytes(),
            format!("PRIORITY={}", number % 8).into_bytes(),
            format!("_PID={}", 100 + number % 3).into_bytes(),
            format!("_BOOT_ID={}", hex(&boot)).into_bytes(),
            b"SYSLOG_IDENTIFIER=test".to_vec(),
            b"_HOSTNAME=here".to_vec(),
        ];
        if number % 5 == 1 {
            fields[0] = format!("MESSAGE=long {number} {}", "x".repeat(500)).into_bytes();
        }
        if number % 7 == 2 {
            fields.push(b"RAW=\x00\xff\n\x1b".to_vec());
            fields.push(b"RAW=second".to_vec());
        }
        Message {
            real: 1_700_000_000_000_000 + number * 1_000_000,
            mono: 1_000_000 + number % (count / 2) * 1_000_000,
            boot,
            fields,
        }
    };
    (0..count).map(one).collect()
}

/// A folder of the test's own.
struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("bu-sdjournal-{}-{name}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
    fn open(&self) -> bu_sys::below::Folder {
        bu_sys::below::Folder::new(&self.0, "".as_ref()).unwrap()
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn read(journal: &mut Journal, ask: &Ask) -> Vec<(Entry, Vec<Vec<u8>>)> {
    let all = Names::all();
    journal.ask(ask);
    let mut found = Vec::new();
    while let Some(one) = journal.next() {
        let fields = journal.fields(&one, &all);
        let mut fields: Vec<_> = fields.iter().map(|field| field.whole().to_vec()).collect();
        fields.sort();
        found.push((one.entry, fields));
    }
    found
}

fn numbers(found: &[(Entry, Vec<Vec<u8>>)]) -> Vec<u64> {
    found.iter().map(|(entry, _)| entry.number).collect()
}

#[test]
fn each_form_of_a_file_gives_the_same_messages() {
    let folder = Folder::new("forms");
    let messages = some(40);
    for flags in 0..32 {
        if (flags & (XZ | LZ4 | ZSTD)).count_ones() > 1 {
            continue;
        }
        let bytes = write(&messages, flags);
        let path = folder.file("one.journal", &bytes);
        if let Some(out) = std::env::var_os("JOURNAL_OUT") {
            fs::write(
                PathBuf::from(out).join(format!("form-{flags}.journal")),
                &bytes,
            )
            .unwrap();
        }
        assert_eq!(verify(&mut File::open(&path).unwrap()).unwrap(), None);
        let mut journal = Journal::new();
        assert!(journal.add(&path) && !journal.add(&path));
        let found = read(&mut journal, &Ask::default());
        assert_eq!(found.len(), messages.len());
        for ((entry, fields), message) in found.iter().zip(&messages) {
            let mut own = message.fields.clone();
            own.sort();
            let times = (entry.real, entry.mono, entry.boot);
            assert_eq!(
                (times, fields),
                ((message.real, message.mono, message.boot), &own)
            );
        }
        let ask = Ask {
            wants: Match::All(vec![
                Match::is("_PID", "101"),
                Match::Any(vec![Match::is("PRIORITY", "1"), Match::is("PRIORITY", "3")]),
            ]),
            back: true,
            ..Ask::default()
        };
        let own = (0..40).filter(|n| n % 3 == 1 && [1, 3].contains(&(n % 8)));
        let own: Vec<u64> = own.map(|n| n + 1).rev().collect();
        assert_eq!(numbers(&read(&mut journal, &ask)), own);
        let cursor = Cursor::read(&found[30].0.cursor()).unwrap();
        let ask = Ask {
            from: From::Cursor(cursor),
            until: Some(messages[33].real),
            ..Ask::default()
        };
        assert_eq!(numbers(&read(&mut journal, &ask)), [31, 32, 33, 34]);
        assert_eq!(journal.values(b"_PID"), [&b"102"[..], b"101", b"100"]);
        assert_eq!(journal.names().len(), 7);
        let boots = journal.spans(b"_BOOT_ID", &Match::every());
        let boots: Vec<_> = boots.iter().map(|(_, a, b)| (a.number, b.number)).collect();
        assert_eq!(boots, [(1, 20), (21, 40)]);
    }
}

#[test]
fn seals_are_in_their_order() {
    let folder = Folder::new("seals");
    let sealed = |seals: &[(u64, u64)], told: u64| {
        let mut bytes = write(&some(3), 0);
        let get =
            |bytes: &[u8], at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
        for &(number, epoch) in seals {
            bytes.resize(bytes.len().next_multiple_of(8), 0);
            let at = bytes.len() as u64;
            bytes.extend([7, 64, number, epoch].map(u64::to_le_bytes).concat());
            bytes.extend([5; 32]);
            let end = (bytes.len() - HEADER) as u64;
            for (place, number) in [(96, end), (136, at), (144, get(&bytes, 144) + 1)] {
                bytes[place..place + 8].copy_from_slice(&number.to_le_bytes());
            }
        }
        bytes[8] |= 1;
        bytes[224..232].copy_from_slice(&told.to_le_bytes());
        let path = folder.file("one.journal", &bytes);
        verify(&mut File::open(&path).unwrap()).unwrap()
    };
    assert_eq!(sealed(&[(1, 0), (2, 0), (3, 5)], 3), None);
    for (seals, told) in [
        (&[(1, 0), (1, 1)][..], 2),
        (&[(2, 0), (1, 1)], 2),
        (&[(1, 3), (2, 2)], 2),
        (&[(1, 0)], 2),
    ] {
        assert!(sealed(seals, told).is_some(), "{seals:?}");
    }
}

#[test]
fn a_file_that_grows_is_followed() {
    let folder = Folder::new("grows");
    let messages = some(40);
    let path = folder.file("one.journal", &write(&messages[..25], ZSTD));
    let mut journal = Journal::new();
    journal
        .add_folder(&folder.open(), &Which::default())
        .unwrap();
    let ask = Ask {
        wants: Match::is("_PID", "100"),
        ..Ask::default()
    };
    assert_eq!(read(&mut journal, &ask).len(), 9);
    assert!(journal.more(&ask).is_empty());
    // The same file, with more messages.
    fs::write(&path, write(&messages[..31], ZSTD)).unwrap();
    let more: Vec<_> = journal
        .more(&ask)
        .iter()
        .map(|found| found.entry.number)
        .collect();
    assert_eq!(more, [28, 31]);
    assert!(journal.more(&ask).is_empty());
    // And one that is new.
    folder.file("two.journal", &write(&messages[31..34], 0));
    let more: Vec<_> = journal
        .more(&ask)
        .iter()
        .map(|found| found.entry.number)
        .collect();
    assert_eq!(more, [3]);
}

#[test]
fn a_folder_that_stays_as_it_is_is_not_listed_again() {
    let folder = Folder::new("calm");
    let messages = some(40);
    let path = folder.file("one.journal", &write(&messages[..25], ZSTD));
    let past = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    let set = || {
        fs::File::open(&folder.0)
            .unwrap()
            .set_modified(past)
            .unwrap()
    };
    set();
    let mut journal = Journal::new();
    journal
        .add_folder(&folder.open(), &Which::default())
        .unwrap();
    let ask = Ask::default();
    read(&mut journal, &ask);
    assert!(journal.more(&ask).is_empty());
    // A second file is only seen when the folder says that it has changed.
    folder.file("two.journal", &write(&messages[25..30], 0));
    set();
    assert!(journal.more(&ask).is_empty());
    // A deleted file is closed, and the next one has its messages in order.
    fs::remove_file(&path).unwrap();
    assert_eq!(journal.more(&ask).len(), 5);
    assert_eq!(journal.files().count(), 2);
    journal.more(&ask);
    assert_eq!(journal.files().count(), 1);
}

#[test]
fn only_what_can_be_a_field_is_one() {
    for (text, good) in [
        ("MESSAGE=x", true),
        ("_PID=1", true),
        ("A1_=", true),
        ("=x", false),
        ("1A=x", false),
        ("A\x1b[2J=x", false),
        ("a=x", false),
        ("\u{dc}=x", false),
    ] {
        let field = Field::new(text.as_bytes().to_vec());
        assert_eq!(field.is_some(), good, "{text:?}");
    }
    assert!(Field::new([&[b'A'; 64][..], b"="].concat()).is_some());
    assert!(Field::new([&[b'A'; 65][..], b"="].concat()).is_none());
    // Nor is it listed.
    let folder = Folder::new("names");
    let mut messages = some(4);
    messages[1].fields.push(b"BAD\x1b[2J=x".to_vec());
    let mut journal = Journal::new();
    journal.add(&folder.file("one.journal", &write(&messages, 0)));
    assert_eq!(journal.names().len(), 7);
    let found = read(&mut journal, &Ask::default());
    assert_eq!(found[1].1.len(), 6);
}

/// A file that is three gigabytes long, and has almost nothing.
#[cfg(target_os = "linux")]
#[test]
fn holes_take_no_memory() {
    use std::os::unix::fs::FileExt;
    let folder = Folder::new("holes");
    let messages = some(4);
    let mut bytes = write(&messages, 0);
    let far = 3u64 << 30;
    let entry = u64::from_le_bytes(bytes[264..272].try_into().unwrap()) as usize;
    let first = u64::from_le_bytes(bytes[entry + 64..entry + 72].try_into().unwrap());
    // The last message has a field near the end, and the table of the names goes on for ever.
    bytes[entry + 64..entry + 72].copy_from_slice(&far.to_le_bytes());
    bytes[128..136].copy_from_slice(&(far - 4096).to_le_bytes());
    let path = folder.file("one.journal", &bytes);
    let disk = fs::OpenOptions::new().write(true).open(&path).unwrap();
    let mut object = bytes[first as usize..first as usize + 64].to_vec();
    object[8..16].copy_from_slice(&(100u64 << 20).to_le_bytes());
    // Some file systems have no room for such a number.
    if disk.write_all_at(&object, far).is_err() || disk.set_len(far + (200 << 20)).is_err() {
        return;
    }
    let mut journal = Journal::new();
    assert!(journal.add(&path));
    let found = read(&mut journal, &Ask::default());
    assert_eq!(found.len(), 4);
    assert_eq!(found[3].1.len(), messages[3].fields.len() - 1);
    journal.names();
}

/// Tables that begin or end where no number is left.
#[test]
fn a_table_at_the_end_of_all_numbers_is_empty() {
    let folder = Folder::new("ends");
    let mut bytes = write(&some(4), 0);
    for at in [104, 120] {
        bytes[at..at + 8].copy_from_slice(&(u64::MAX - 7).to_le_bytes());
    }
    let mut journal = Journal::new();
    if journal.add(&folder.file("one.journal", &bytes)) {
        assert_eq!(journal.names().len(), 0);
        for file in journal.files() {
            assert_eq!(file.all_data().len(), 0);
        }
    }
}

#[test]
fn a_length_that_nothing_stands_for_is_refused() {
    let folder = Folder::new("claims");
    let mut messages = some(2);
    messages.truncate(1);
    messages[0].fields = vec![[&b"MESSAGE="[..], &[b'x'; 500]].concat()];
    let good = write(&messages, LZ4);
    let size = 508u64.to_le_bytes();
    let at = good.windows(8).position(|part| part == size).unwrap();
    let mut bad = good.clone();
    bad[at..at + 8].copy_from_slice(&(100u64 << 20).to_le_bytes());
    for (bytes, count) in [(good, 1), (bad, 0)] {
        let mut journal = Journal::new();
        journal.add(&folder.file(&format!("{count}.journal"), &bytes));
        assert_eq!(read(&mut journal, &Ask::default())[0].1.len(), count);
    }
}

#[test]
fn a_system_reads_the_journal_of_its_own_machine() {
    let folder = Folder::new("machines");
    let (own, other) = (hex(&[1; 16]), hex(&[2; 16]));
    let place = folder.0.join("var/log/journal");
    for name in [&own, &other, &format!("{own}.one"), &format!("{other}.two")] {
        fs::create_dir_all(place.join(name)).unwrap();
    }
    let mut places = Places::of(&folder.0);
    let names = |places: &Places| {
        let found = places.folders().unwrap().into_iter();
        let below = found.filter_map(|one| Some(one.path.strip_prefix(&place).ok()?.to_owned()));
        let below = below.map(|path| path.display().to_string());
        below.filter(|name| !name.is_empty()).collect::<Vec<_>>()
    };
    // Nobody says which machine it is, so nothing of it is cleaned up.
    assert_eq!(names(&places), [own.clone(), other.clone()]);
    assert!(places.cleaned().is_err());
    fs::create_dir_all(folder.0.join("etc")).unwrap();
    let id = folder.0.join("etc/machine-id");
    fs::write(&id, format!("{own}\n")).unwrap();
    assert_eq!(names(&places), std::slice::from_ref(&own));
    assert_eq!(places.namespaces(), ["one"]);
    // Below /run stands only what this machine has written since its start.
    let early = folder.0.join("run/log/journal").join(&other);
    fs::create_dir_all(&early).unwrap();
    let has = |found: std::io::Result<Vec<bu_sys::below::Folder>>| {
        found.unwrap().iter().any(|one| one.path == early)
    };
    assert!(has(places.folders()));
    // What somebody else has there all the same is read, and never cleaned up.
    assert!(!has(places.cleaned()));
    places.merge = true;
    assert!(has(places.cleaned()));
    assert_eq!(names(&places), [own.clone(), other.clone()]);
    places.merge = false;
    places.folder = Some(place.clone());
    assert_eq!(names(&places), [own, other]);
}

/// What a container has in its own folders leads nobody out of it, and nobody waits for it.
#[test]
fn links_and_pipes_of_a_container_are_left() {
    use std::os::unix::fs::symlink;
    let folder = Folder::new("hostile");
    let own = hex(&[1; 16]);
    let good = write(&some(3), 0);
    let outside = folder.0.join("outside").join(&own);
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("system.journal"), &good).unwrap();
    let root = folder.0.join("root");
    let place = root.join("var/log/journal").join(&own);
    fs::create_dir_all(&place).unwrap();
    fs::create_dir_all(root.join("run/log")).unwrap();
    symlink(folder.0.join("outside"), root.join("run/log/journal")).unwrap();
    symlink(outside.join("system.journal"), place.join("out.journal")).unwrap();
    let pipe = |path: &std::path::Path| {
        let made = std::process::Command::new("mkfifo").arg(path).status();
        assert!(made.unwrap().success());
    };
    pipe(&place.join("pipe.journal"));
    fs::create_dir_all(root.join("etc")).unwrap();
    pipe(&root.join("etc/machine-id"));
    let places = Places::of(&root);
    assert!(places.cleaned().is_err());
    assert!(places.open().unwrap().is_empty());
    fs::write(place.join("system.journal"), &good).unwrap();
    assert_eq!(places.open().unwrap().files().count(), 1);
}

/// Everything that a command does with a file.
fn use_all(path: &std::path::Path) {
    let mut journal = Journal::new();
    if !journal.add(path) {
        return;
    }
    let mut out = Vec::new();
    for form in [
        Form::Verbose,
        Form::Export,
        Form::Json,
        Form::Short,
        Form::Cat,
    ] {
        let mut look = Look::new(form, Zone::utc());
        let names = look.needs(&[]);
        journal.ask(&Ask {
            back: form == Form::Cat,
            ..Ask::default()
        });
        while let Some(found) = journal.next() {
            let fields = journal.fields(&found, &names);
            out.clear();
            look.show(&mut out, &found.entry, &fields).unwrap();
        }
    }
    let from = From::Time(1_700_000_010_000_000);
    journal.ask(&Ask {
        wants: Match::is("_PID", "101"),
        from,
        ..Ask::default()
    });
    while journal.next().is_some() {}
    journal.names();
    journal.values(b"MESSAGE");
    journal.spans(b"_BOOT_ID", &Match::is("PRIORITY", "3"));
    for file in journal.files() {
        let _ = verify(file);
    }
}

#[test]
fn damaged_files_are_left_out() {
    let folder = Folder::new("damaged");
    let forms = [0, KEYED | COMPACT | ZSTD, XZ, LZ4 | COMPACT];
    let good = forms.map(|flags| write(&some(20), flags));
    let path = folder.0.join("one.journal");
    bu_damage::run("a file of the journal", 1500, 48 << 20, &good, |bytes| {
        fs::write(&path, bytes).unwrap();
        use_all(&path);
    });
}

/// What the header and the tables say has to be so as well.
#[test]
fn a_header_that_is_wrong_is_told() {
    let folder = Folder::new("header");
    let whole = write(&some(10), 0);
    let check = |bytes: &[u8]| {
        let path = folder.file("one.journal", bytes);
        verify(&mut File::open(&path).unwrap()).unwrap()
    };
    assert_eq!(check(&whole), None);
    assert!(check(&whole[..whole.len() - 8]).is_some());
    // An unknown flag, what is reserved, the first and the last message, and the time of that.
    for at in [11, 16, 17, 160, 168, 184, 192, 200, 256, 264] {
        let mut bytes = whole.clone();
        bytes[at] ^= 0x40;
        assert!(check(&bytes).is_some(), "{at}");
    }
    // The last object of a chain.
    for table in [HEADER + 16, HEADER + 32 + CELLS * 16] {
        let mut ends = (0..CELLS).map(|cell| table + cell * 16 + 8);
        let at = ends.find(|&at| whole[at..at + 8] != [0; 8]).unwrap();
        let mut bytes = whole.clone();
        bytes[at] ^= 8;
        assert!(check(&bytes).is_some(), "{at}");
        bytes[at - 8..at].copy_from_slice(&(u64::MAX - 1).to_le_bytes());
        assert!(check(&bytes).is_some(), "{at}");
    }
}

/// The numbers of the messages go on from the file before, also in a file that has none yet.
#[test]
fn a_file_without_a_message_is_whole() {
    let folder = Folder::new("fresh");
    let mut bytes = write(&[], KEYED | COMPACT);
    let mut check = |at: usize, number: u64| {
        bytes[at..at + 8].copy_from_slice(&number.to_le_bytes());
        let path = folder.file("one.journal", &bytes);
        verify(&mut File::open(&path).unwrap()).unwrap()
    };
    assert_eq!(check(160, 0), None);
    assert_eq!(check(160, 399), None);
    // One that was just begun has no tables either.
    let mut begun = bytes.clone();
    begun.truncate(HEADER);
    begun[96..HEADER].fill(0);
    for (kind, bytes) in [bytes, begun].into_iter().enumerate() {
        let check = |at: usize, number: u64| {
            let mut bytes = bytes.clone();
            bytes[at..at + 8].copy_from_slice(&number.to_le_bytes());
            let path = folder.file("one.journal", &bytes);
            verify(&mut File::open(&path).unwrap()).unwrap()
        };
        assert_eq!(check(16, 0), None, "{kind}");
        // It has no time, no list of messages, and tables of one size only.
        for at in [192, 176, 112, 128] {
            assert!(check(at, 272).is_some(), "{kind}: {at}");
        }
    }
}

/// A value says which messages have it, and the time of these only goes up.
#[test]
fn a_list_of_the_wrong_messages_is_told() {
    let folder = Folder::new("lists");
    let whole = write(&some(10), 0);
    let check = |bytes: &[u8]| {
        let path = folder.file("one.journal", bytes);
        verify(&mut File::open(&path).unwrap()).unwrap()
    };
    let get = |at: usize| u64::from_le_bytes(whole[at..at + 8].try_into().unwrap()) as usize;
    let mut at = HEADER;
    let mut wrong = Vec::new();
    while at < whole.len() {
        match whole[at] {
            // The first message that has it, and the list of the others.
            1 if get(at + 56) == 1 => wrong.extend([(at + 40, get(at + 40) ^ 8), (at + 48, 128)]),
            // The first value that has this name.
            2 => wrong.extend([(at + 32, get(at + 32) + 1), (at + 32, at)]),
            1 => wrong.push((at + 40, get(at + 40) + 8)),
            3 if get(at + 16) == 1 => wrong.push((at + 32, 1 << 40)),
            6 => wrong.push((at + 24, get(at + 24) ^ 16)),
            _ => (),
        }
        at = (at + get(at + 8)).next_multiple_of(8);
    }
    for (place, number) in wrong {
        let mut bytes = whole.clone();
        bytes[place..place + 8].copy_from_slice(&(number as u64).to_le_bytes());
        assert!(check(&bytes).is_some(), "{place}");
    }
}
