//! Names that the list does not have: those that an earlier run kept in a
//! file, and with -q and -Q those that the keepers of pci.ids give over DNS.
//! A text record of `DEVICE.VENDOR.pci.id.ucw.cz` says `i=NAME`.
use crate::names::Key;
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    net::SocketAddr,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    time::Duration,
};

/// The domain that -O net.domain replaces.
pub const DOMAIN: &str = "pci.id.ucw.cz";
/// The first line of the file, before `KIND CODE CODE CODE CODE NAME`.
const HEAD: &str = "#PCI-CACHE-1.0";
/// More than all the names of the whole list.
const MOST: u64 = 16 << 20;

pub struct Lookup {
    file: PathBuf,
    /// What the file has, and what was found since.
    known: BTreeMap<Key, String>,
    news: bool,
    net: Option<Net>,
}

struct Net {
    domain: String,
    servers: Vec<SocketAddr>,
}

/// The codes of a name in the file, after a number for its kind.
fn codes(key: &Key) -> [u32; 5] {
    let [a, b, c, d]: [u16; 4];
    let kind;
    (kind, [a, b, c, d]) = match *key {
        Key::Vendor(vendor) => (1, [vendor, 0, 0, 0]),
        Key::Device(vendor, device) => (2, [vendor, device, 0, 0]),
        Key::Board(vendor, device, maker, board) => (3, [vendor, device, maker, board]),
        Key::AnyBoard(maker, board) => (4, [maker, board, 0, 0]),
        Key::Class(base) => (5, [base.into(), 0, 0, 0]),
        Key::Subclass(class) => (6, [class >> 8, class & 255, 0, 0]),
        Key::Interface(class, interface) => {
            (7, [class >> 8, class << 8 | u16::from(interface), 0, 0])
        }
    };
    [kind, a.into(), b.into(), c.into(), d.into()]
}

fn entry(line: &str) -> Option<(Key, &str)> {
    let mut fields = line.splitn(6, ' ');
    let kind = fields.next()?;
    let mut code = || u16::from_str_radix(fields.next()?, 16).ok();
    let [a, b, c, d] = [code()?, code()?, code()?, code()?];
    let name = fields.next().filter(|name| !name.is_empty())?;
    let base = u8::try_from(a).ok();
    let key = match kind {
        "1" => Key::Vendor(a),
        "2" => Key::Device(a, b),
        "3" => Key::Board(a, b, c, d),
        "4" => Key::AnyBoard(a, b),
        "5" => Key::Class(base?),
        "6" if b < 256 => Key::Subclass(u16::from(base?) << 8 | b),
        "7" => Key::Interface(u16::from(base?) << 8 | b >> 8, b as u8),
        _ => return None,
    };
    Some((key, name))
}

impl Lookup {
    /// `ask` has the domain to ask in, and `anew` leaves out what the file has.
    pub fn new(file: PathBuf, ask: Option<String>, anew: bool) -> Self {
        let mut known = BTreeMap::new();
        if fs::metadata(&file).is_ok_and(|file| file.is_file() && file.len() <= MOST) {
            read(&file, &mut known);
        }
        // What is forgotten goes from the file too, even if nothing new is found.
        let news = anew && !known.is_empty();
        if anew {
            known.clear();
        }
        let net = ask.map(|domain| Net {
            domain,
            servers: bu_dns::Resolver::load(53).servers,
        });
        Self {
            file,
            known,
            news,
            net,
        }
    }

    /// The name that belongs to the first of these codes that has one.
    pub fn name(&mut self, key: &Key) -> Option<String> {
        if let Some(name) = self.known.get(key) {
            return Some(name.clone());
        }
        let net = self.net.as_ref()?;
        match net.ask(key) {
            Ok(name) => {
                let name = name?;
                self.news = true;
                self.known.insert(*key, name.clone());
                Some(name)
            }
            Err(e) => {
                // The other questions would only wait for the same servers.
                let _ = writeln!(io::stderr(), "lspci: Cannot ask for names: {e}");
                self.net = None;
                None
            }
        }
    }

    /// Keep what was found, for the next run.
    pub fn save(&self) {
        if !self.news {
            return;
        }
        let mut text = format!("{HEAD}\n");
        for (key, name) in &self.known {
            let [kind, a, b, c, d] = codes(key);
            text += &format!("{kind} {a:x} {b:x} {c:x} {d:x} {name}\n");
        }
        if let Err(e) = write(&self.file, text.as_bytes()) {
            let (file, e) = (self.file.display(), bu_diag::file_error(&e));
            let _ = writeln!(io::stderr(), "lspci: Cannot keep names in {file}: {e}");
        }
    }
}

fn read(file: &Path, known: &mut BTreeMap<Key, String>) {
    let Ok(text) = fs::read(file) else {
        return;
    };
    let text = String::from_utf8_lossy(&text);
    let mut lines = text.lines().enumerate();
    if lines.next().is_none_or(|(_, head)| head != HEAD) {
        return;
    }
    for (number, line) in lines {
        let Some((key, name)) = entry(line) else {
            let (file, number) = (file.display(), number + 1);
            let _ = writeln!(
                io::stderr(),
                "lspci: {file}, line {number}: Not a name, so the rest is ignored"
            );
            return;
        };
        known.entry(key).or_insert_with(|| clean(name));
    }
}

/// The file is written beside the one that it replaces.
fn write(file: &Path, text: &[u8]) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        // The XDG base directory specification asks for this mode.
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
    }
    let mut beside = file.as_os_str().to_owned();
    beside.push(format!(".{}", std::process::id()));
    let beside = PathBuf::from(beside);
    let mut new = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&beside)?;
    let done = new
        .write_all(text)
        .and_then(|()| fs::rename(&beside, file));
    if done.is_err() {
        let _ = fs::remove_file(&beside);
    }
    done
}

/// Whoever answers chooses the name, which goes to a terminal and into a line. The characters
/// that turn the direction of writing would show the rest of the line in another order.
fn clean(name: &str) -> String {
    let turns = |c| {
        matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    let safe = |c: char| if c.is_control() || turns(c) { '?' } else { c };
    name.trim().chars().map(safe).collect()
}

impl Net {
    fn question(&self, key: &Key) -> String {
        let parts = match *key {
            Key::Vendor(vendor) => format!("{vendor:04x}"),
            Key::Device(vendor, device) => format!("{device:04x}.{vendor:04x}"),
            Key::Board(vendor, device, maker, board) => {
                format!("{board:04x}.{maker:04x}.{device:04x}.{vendor:04x}")
            }
            Key::AnyBoard(maker, board) => format!("{board:04x}.{maker:04x}.s"),
            Key::Class(base) => format!("{base:02x}.c"),
            Key::Subclass(class) => format!("{:02x}.{:02x}.c", class & 255, class >> 8),
            Key::Interface(class, interface) => {
                format!("{interface:02x}.{:02x}.{:02x}.c", class & 255, class >> 8)
            }
        };
        format!("{parts}.{}.", self.domain.trim_end_matches('.'))
    }

    fn ask(&self, key: &Key) -> io::Result<Option<String>> {
        const TEXT: u16 = 16;
        let Some(&server) = self.servers.first() else {
            return Err(io::Error::other("no name server is configured"));
        };
        let mut client = bu_dns::Client {
            server,
            timeout: Duration::from_secs(3),
            tcp: false,
            edns: false,
            signed: false,
        };
        let question = self.question(key);
        let reply = client.ask_servers(2, &self.servers, question.as_bytes(), TEXT, true)?;
        let texts = reply.records.iter().filter(|record| record.ty == TEXT);
        Ok(texts.filter_map(|record| name_in(&record.raw)).next())
    }
}

/// The name in the strings of a text record, which are one text together.
fn name_in(mut data: &[u8]) -> Option<String> {
    let mut text = Vec::new();
    while let Some((&length, rest)) = data.split_first() {
        let (part, rest) = rest.split_at_checked(length.into())?;
        text.extend_from_slice(part);
        data = rest;
    }
    let name = clean(&String::from_utf8_lossy(text.strip_prefix(b"i=")?));
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    #[test]
    fn the_file_keeps_each_kind_of_name() {
        for key in [
            Key::Vendor(0x1111),
            Key::Device(0x1111, 2),
            Key::Board(1, 2, 3, 0xffff),
            Key::AnyBoard(5, 6),
            Key::Class(0xc),
            Key::Subclass(0x0c03),
            Key::Interface(0x0c03, 0x30),
        ] {
            let [kind, a, b, c, d] = codes(&key);
            let line = format!("{kind} {a:x} {b:x} {c:x} {d:x} A name");
            assert_eq!(entry(&line), Some((key, "A name")));
        }
        for bad in ["", "1", "1 2 3 4 5", "8 1 1 1 1 x", "1 10000 0 0 0 x", "5 100 0 0 0 x"] {
            assert!(entry(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_name_is_asked_for_once_and_kept() {
        const PLACE: &[u8] = b"\x041000\x048086\x07example\0\0\x10\0\x01";
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let server = socket.local_addr().unwrap();
        let answers = std::thread::spawn(move || {
            let mut raw = [0; 512];
            let (length, from) = socket.recv_from(&mut raw).unwrap();
            assert_eq!(&raw[12..length], PLACE);
            // One question and one answer, whose name points at that of the question.
            let mut reply = [&raw[..2], b"\x81\x80\0\x01\0\x01\0\0\0\0", PLACE].concat();
            reply.extend(b"\xc0\x0c\0\x10\0\x01\0\0\0\x3c\0\x08\x07i=Part\n");
            socket.send_to(&reply, from).unwrap();
        });
        let folder = env::temp_dir().join(format!("lspci-names-{}", std::process::id()));
        let file = folder.join("kept");
        let mut lookup = Lookup::new(file.clone(), None, false);
        lookup.net = Some(Net {
            domain: "example".into(),
            servers: vec![server],
        });
        let key = Key::Device(0x8086, 0x1000);
        for _ in 0..2 {
            assert_eq!(lookup.name(&key).as_deref(), Some("Part"));
        }
        answers.join().unwrap();
        lookup.save();
        let mut later = Lookup::new(file.clone(), None, false);
        assert_eq!(later.name(&key).as_deref(), Some("Part"));
        assert_eq!(later.name(&Key::Vendor(0x8086)), None);
        // What is asked for anew is not kept from before, also if nothing is found.
        let mut anew = Lookup::new(file.clone(), None, true);
        assert_eq!(anew.name(&key), None);
        anew.save();
        let mut later = Lookup::new(file.clone(), None, false);
        assert_eq!(later.name(&key), None);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_text_record_gives_a_name_that_is_safe_to_print() {
        assert_eq!(name_in(b"\x04i=Ab\x02 c").as_deref(), Some("Ab c"));
        assert_eq!(name_in(b"\x06i=A\x1b\nB").as_deref(), Some("A??B"));
        let turned = "\x0di=A\u{202e}B\u{2066}C\u{fc}";
        assert_eq!(name_in(turned.as_bytes()).as_deref(), Some("A?B?C\u{fc}"));
        for none in [&b""[..], b"\x02i=", b"\x03x=A", b"\x09i=A"] {
            assert_eq!(name_in(none), None);
        }
    }
}
