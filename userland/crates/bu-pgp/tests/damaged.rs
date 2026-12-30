//! Input that somebody else made, damaged in every way: nothing panics or grows without end, and
//! nothing that is not signed passes for it. The good input is that of gpgv's and gpg's suites.
use bu_damage::run;
use bu_pgp::{
    files::Target,
    key::PublicKey,
    keyblock::Rules,
    packet::{tag, Content, Literal, OnePass, Packets},
    ring::{Blocks, Found, Ring, Rings},
    say::{Console, Failure, Result},
    signature::Signature,
    trust::Trust,
    verify::{Checker, Shows, Task},
};
use std::{
    cell::RefCell,
    io::{Cursor, Read, Write},
    path::PathBuf,
    rc::Rc,
};

/// A file of a suite, by the name of its fixture.
fn file(fixture: &str, name: &str) -> Vec<u8> {
    let path = format!("{}/../../{fixture}.json", env!("CARGO_MANIFEST_DIR"));
    let all = std::fs::read_to_string(path).unwrap();
    let row = all
        .lines()
        .find(|own| own.contains(&format!("\"path\": \"{name}\"")));
    let row = row.unwrap_or_else(|| panic!("{fixture} has no {name}"));
    let word = |key: &str| {
        let (_, own) = row.split_once(&format!("\"{key}\": \""))?;
        Some(own.split('"').next().unwrap_or(""))
    };
    if let Some(own) = word("hex") {
        let digits = own.as_bytes().chunks(2);
        return digits
            .map(|own| u8::from_str_radix(std::str::from_utf8(own).unwrap(), 16).unwrap())
            .collect();
    }
    let own = word("text").unwrap();
    assert!(
        !own.replace("\\n", "").replace("\\t", "").contains('\\'),
        "{name}"
    );
    own.replace("\\n", "\n").replace("\\t", "\t").into_bytes()
}
fn signature(name: &str) -> Vec<u8> {
    file("gpgv/suite/fixtures/signatures", name)
}
fn message(name: &str) -> Vec<u8> {
    file("gpgv/suite/fixtures/messages", name)
}
fn reader(own: &[u8]) -> Box<dyn Read + Send> {
    Box::new(Cursor::new(own.to_vec()))
}
fn packets(own: &[u8]) -> Packets {
    Packets::new(reader(own), true)
}
/// A folder of its own for a test.
struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Self {
        let own = std::env::temp_dir().join(format!("bu-pgp-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&own).unwrap();
        Self(own)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The keyring of the suite, and what checks signatures with it.
struct Desk {
    rings: Rings,
    rules: Rules,
}
impl Desk {
    fn new(name: &str, ring: &[u8]) -> Self {
        let folder = Folder::new(name);
        let path = folder.0.join("ring.gpg");
        std::fs::write(&path, ring).unwrap();
        Self {
            rings: Rings(vec![Ring::open(&path).unwrap()]),
            rules: Rules::new(false),
        }
    }
    fn holds(&self, work: impl FnOnce(&Checker) -> Result<()>) -> bool {
        let con = Console::silent();
        let checker = Checker {
            con: &con,
            rules: &self.rules,
            rings: &self.rings,
            trust: None,
            renews: false,
            shows: Shows::default(),
            signers: Vec::new(),
            kinds: Vec::new(),
        };
        work(&checker).is_ok() && con.code() == 0
    }
    fn detached(&self, sig: &[u8], data: &[u8]) -> bool {
        self.holds(|own| own.detached(&mut packets(sig), &mut || Ok(vec![reader(data)])))
    }
    /// The text of a message, if somebody signed it.
    fn text(&self, raw: &[u8]) -> Option<Vec<u8>> {
        let text = Rc::new(RefCell::new(Vec::new()));
        let to = text.clone();
        let mut out = move |_: &Literal| -> Result<Option<Box<dyn Target>>> {
            Ok(Some(Box::new(Sink(to.clone()))))
        };
        let none = || Err(Failure::general());
        let good = self
            .holds(|own| own.message(&mut packets(raw), Task::Verify(&mut out), &mut || none()));
        good.then(|| text.take())
    }
}
struct Sink(Rc<RefCell<Vec<u8>>>);
impl Target for Sink {}
impl Write for Sink {
    fn write(&mut self, own: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend(own);
        Ok(own.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Every packet, and what is in it.
fn walk(raw: &[u8]) {
    let mut own = packets(raw);
    let mut depth = 0;
    for _ in 0..1000 {
        if own.signed().is_some() {
            while let Ok(bu_pgp::armor::Line::Text(..)) = own.text() {}
        }
        let Ok(Some(next)) = own.next() else {
            break;
        };
        let done = match next.header.tag {
            tag::LITERAL => own
                .literal(next.header.size)
                .and_then(|_| own.pass(|_| Ok(())).map(drop)),
            tag::COMPRESSED if depth < 8 => {
                depth += 1;
                own.bytes(1)
                    .and_then(|kind| own.enter(kind.0.first().copied().unwrap_or(0)))
            }
            _ => {
                if let Content::Bytes(body) = &next.content {
                    let _ = Signature::read(body).map(|own| own.subs().count());
                    let _ = PublicKey::read(body).map(|own| (own.0.kind(), own.0.keygrip()));
                    let _ = OnePass::read(body);
                }
                Ok(())
            }
        };
        if done.is_err() {
            break;
        }
    }
}

#[test]
fn a_million_damaged_packets() {
    let names = [
        "ring.gpg",
        "rosa.sig",
        "edda.sig",
        "dora.sig",
        "goldi.sig",
        "rosa.key",
    ];
    let mut good: Vec<Vec<u8>> = names.iter().map(|own| signature(own)).collect();
    good[0].truncate(1500);
    good.extend(["rosa.gpg", "rosa-zip.gpg", "rosa-bz.gpg", "both.gpg"].map(message));
    run("packets", 700_000, 8 << 20, &good, walk);
    let armor = [
        signature("rosa.asc"),
        signature("both.asc"),
        message("rosa.clear"),
        message("both.clear"),
    ];
    run("armor", 300_000, 8 << 20, &armor, walk);
}
#[test]
fn damaged_keys() {
    let names = ["rosa.key", "sub.key", "goldi.key", "revoked.key", "two.key"];
    let mut good: Vec<Vec<u8>> = names
        .map(|own| file("gpg/suite/fixtures/show", own))
        .to_vec();
    good.push(file("gpg/suite/fixtures/show", "rosa.pub"));
    let (rules, con) = (Rules::new(true), Console::silent());
    run("keys", 10_000, 8 << 20, &good, |raw| {
        let mut blocks = Blocks::new(packets(raw));
        while let Ok(Some(own)) = blocks.next() {
            if let Found::Key(own, _) = own {
                let state = own.state(&rules, &|_| None, &con);
                assert_eq!(
                    (state.users.len(), state.subkeys.len()),
                    (own.users.len(), own.subkeys.len())
                );
                own.write(&mut Vec::new());
                own.name(&state);
            }
        }
    });
}
#[test]
fn damaged_files() {
    let folder = Folder::new("files");
    let path = folder.0.join("pubring.kbx");
    let home = "gpg/suite/fixtures/trust";
    let good = [
        file(home, "h/pubring.kbx")[..4000].to_vec(),
        file(home, "t/pubring.kbx"),
    ];
    run("keyboxes", 5_000, 32 << 20, &good, |raw| {
        std::fs::write(&path, raw).unwrap();
        let ring = Ring::open(&path).unwrap();
        ring.keys().count();
    });
    let path = folder.0.join("trustdb.gpg");
    let good = [file(home, "h/trustdb.gpg"), file(home, "t/trustdb.gpg")];
    run("trust files", 20_000, 8 << 20, &good, |raw| {
        std::fs::write(&path, raw).unwrap();
        if let Ok(own) = Trust::open(path.clone(), [None; 3], [None; 3]) {
            own.owners().count();
        }
    });
}
/// Whatever becomes of a signed message on its way: what passes is what was signed.
#[test]
fn damaged_messages() {
    let desk = Desk::new("messages", &message("ring.gpg"));
    let names = [
        "rosa.gpg",
        "rosa-z0.gpg",
        "rosa-zip.gpg",
        "both.gpg",
        "goldi.gpg",
        "rosa.clear",
        "edda.clear",
    ];
    let good: Vec<Vec<u8>> = names.iter().map(|own| message(own)).collect();
    let texts: Vec<Vec<u8>> = good
        .iter()
        .map(|own| desk.text(own).expect("a good message"))
        .collect();
    assert!(texts.iter().all(|own| own.starts_with(b"The cat sat")));
    let mut passed = 0u32;
    run("messages", 30_000, 8 << 20, &good, |raw| {
        if let Some(own) = desk.text(raw) {
            passed += 1;
            assert!(texts.contains(&own), "{}", own.escape_ascii());
        }
    });
}
/// Each bit of a signature, and each byte of what it is about.
#[test]
fn every_changed_bit() {
    let desk = Desk::new("bits", &signature("ring.gpg"));
    let data = signature("m.txt");
    for name in [
        "rosa.sig",
        "edda.sig",
        "nistp256.sig",
        "dora.sig",
        "goldi.sig",
        "sub.sig",
    ] {
        let raw = signature(name);
        assert!(desk.detached(&raw, &data), "{name}");
        for at in 0..data.len() {
            let mut own = data.clone();
            own[at] ^= 1;
            assert!(!desk.detached(&raw, &own), "{name}: byte {at} of the data");
        }
        // Nobody signs for the part that says so, for the first bytes of the digest, which only
        // help to find a mistake early, and for how many bits a number has.
        let mut own = packets(&raw);
        let next = own.next().unwrap().unwrap();
        let Content::Bytes(body) = next.content else {
            panic!("{name}")
        };
        let front = raw.len() - body.len();
        let size = |at: usize| usize::from(u16::from_be_bytes([body[at], body[at + 1]]));
        let from = 6 + size(4);
        let mut numbers = from + 2 + size(from) + 2;
        let mut loose: Vec<usize> = (from..numbers).collect();
        while numbers < body.len() {
            loose.extend([numbers, numbers + 1]);
            numbers += 2 + size(numbers).div_ceil(8);
        }
        for bit in 0..raw.len() * 8 {
            let mut own = raw.clone();
            own[bit / 8] ^= 1 << (bit % 8);
            let passes = desk.detached(&own, &data);
            assert!(
                !passes || loose.contains(&(bit / 8 - front)),
                "{name}: bit {} of byte {}",
                bit % 8,
                bit / 8
            );
        }
    }
}
