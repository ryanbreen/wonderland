//! Input that somebody else made, damaged in every way: nothing panics or grows without end, and
//! nothing that is not signed passes for it. The good input is that of gpgv's and gpg's suites.
use bu_damage::run;
use bu_pgp::{
    algorithm::{Curve, Hash},
    cipher::{Cipher, Stretch},
    decrypt::{Locked, Search, Secrets, SessionKey},
    encrypt::{encrypted, Data, Form, Packed},
    files::Target,
    key::PublicKey,
    keyblock::Rules,
    packet::{tag, Content, Literal, OnePass, Packets},
    private::{Make, Private},
    ring::{Blocks, Found, Ring, Rings},
    say::{Console, Failure, Result},
    sealed::Sealed,
    signature::Signature,
    trust::Trust,
    verify::{Checker, Shows, Task},
};
use bu_secret::Secret;
use std::{
    cell::Cell,
    io::{Cursor, Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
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
    word: Word,
}
impl Desk {
    fn new(name: &str, ring: &[u8]) -> Self {
        let folder = Folder::new(name);
        let path = folder.0.join("ring.gpg");
        std::fs::write(&path, ring).unwrap();
        Self {
            rings: Rings(vec![Ring::open(&path).unwrap()]),
            rules: Rules::new(false),
            word: Word::default(),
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
            most: None,
            secrets: Some(&self.word),
            finds: None,
        };
        work(&checker).is_ok() && con.code() == 0
    }
    fn detached(&self, sig: &[u8], data: &[u8]) -> bool {
        self.holds(|own| own.detached(&mut packets(sig), &mut || Ok(vec![reader(data)])))
    }
    /// The text of a message, if nothing is wrong with it.
    fn text(&self, raw: &[u8], read: bool) -> Option<Vec<u8>> {
        let text = Sink(Arc::default());
        let to = text.clone();
        let mut out = move |_: &Literal| -> Result<Option<Box<dyn Target>>> {
            Ok(Some(Box::new(to.clone())))
        };
        let none = || Err(Failure::general());
        let good = self.holds(|own| {
            let task = match read {
                true => Task::Read(&mut out),
                false => Task::Verify(&mut out),
            };
            own.message(&mut packets(raw), task, &mut || none())
        });
        good.then(|| std::mem::take(&mut *text.0.lock().unwrap()))
    }
}
/// The passphrase and the private keys of every message here, and whether anybody asked for one.
#[derive(Default)]
struct Word(Cell<bool>, Vec<Private>);
impl Secrets for Word {
    fn passphrase(&self, _: [u8; 8]) -> Result<Option<Secret>> {
        self.0.set(true);
        Ok(Some(Secret(b"abc".to_vec())))
    }
    fn takes_unprotected(&self) -> bool {
        false
    }
    fn search(&self, to: &[Sealed]) -> Result<Search> {
        self.0.set(true);
        for (at, own) in to.iter().enumerate() {
            if let Some(by) = self.1.iter().find(|by| own.fits(&by.key)) {
                return Ok(own.open(by).map(|own| (own, at)));
            }
        }
        Ok(Err(Failure::general()))
    }
    fn given(&self) -> Option<SessionKey> {
        None
    }
    fn shows_key(&self) -> bool {
        false
    }
    fn only_lists(&self) -> bool {
        false
    }
}
#[derive(Clone)]
struct Sink(Arc<Mutex<Vec<u8>>>);
impl Target for Sink {}
impl Write for Sink {
    fn write(&mut self, own: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend(own);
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
        if let Ok(own) = Trust::open(path.clone(), [None; 3], None) {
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
        .map(|own| desk.text(own, false).expect("a good message"))
        .collect();
    assert!(texts.iter().all(|own| own.starts_with(b"The cat sat")));
    let mut passed = 0u32;
    run("messages", 30_000, 8 << 20, &good, |raw| {
        if let Some(own) = desk.text(raw, false) {
            passed += 1;
            assert!(texts.contains(&own), "{}", own.escape_ascii());
        }
    });
}
/// A message that is encrypted with the passphrase of the tests.
fn locked(text: &[u8], cipher: u8, form: Form, packing: u8, own_key: bool) -> Vec<u8> {
    let cipher = Cipher(cipher);
    let stretch = Stretch::new(1, Hash(8), 0).unwrap();
    let key = own_key.then(|| SessionKey::random(cipher).unwrap());
    let (mut head, parts) = (Vec::new(), form != Form::Digest);
    let key = Locked::write(cipher, &stretch, b"abc", key.as_ref(), parts, &mut head).unwrap();
    whole(text, &head, &key, form, packing)
}
/// One for the owner of a key.
fn sealed(text: &[u8], by: &Private, form: Form) -> Vec<u8> {
    let key = SessionKey::random(Cipher(9)).unwrap();
    let mut head = Vec::new();
    Sealed::write(&by.key, false, &key, &mut head).unwrap();
    whole(text, &head, &key, form, 0)
}
fn whole(text: &[u8], head: &[u8], key: &SessionKey, form: Form, packing: u8) -> Vec<u8> {
    let all = Sink(Arc::default());
    let mut to: Box<dyn Target> = Box::new(all.clone());
    to.write_all(head).unwrap();
    let mut to = encrypted(key, form, to).unwrap();
    if packing > 0 {
        to = Box::new(Packed::new(packing, 6, to).unwrap());
    }
    let literal = Literal {
        mode: b'b',
        name: b"cat".to_vec(),
        time: 1,
        head: Vec::new(),
    };
    let mut data = Data::new(&literal, None, to).unwrap();
    data.write_all(text).unwrap();
    data.end().unwrap().finish().unwrap();
    let own = all.0.lock().unwrap().clone();
    own
}
/// Whatever becomes of an encrypted message on its way: what passes for whole is what was written.
#[test]
fn a_million_damaged_secrets() {
    let mut desk = Desk::new("secrets", &message("ring.gpg"));
    let curve = Make::Curve(Curve::named("cv25519").unwrap(), true);
    desk.word.1 = vec![curve.key(1).unwrap(), Make::Rsa(1024).key(1).unwrap()];
    let text = b"The cat sat on the mat, and saw a hat. ".repeat(5);
    let good = [
        locked(&text, 9, Form::Digest, 0, false),
        locked(&text, 3, Form::Digest, 0, true),
        locked(&text, 9, Form::Parts(0), 0, false),
        locked(&text, 7, Form::Parts(16), 0, true),
    ];
    let owned = [
        sealed(&text, &desk.word.1[0], Form::Digest),
        sealed(&text, &desk.word.1[1], Form::Parts(0)),
    ];
    let mut passed = 0u32;
    let mut look = |raw: &[u8]| {
        desk.word.0.set(false);
        let own = desk.text(raw, true);
        // Something else took the place of the encrypted packet, and nobody says that it was one.
        if let Some(own) = own.filter(|_| desk.word.0.get()) {
            passed += 1;
            assert_eq!(own, text);
        }
    };
    run("secrets", 1_000_000, 8 << 20, &good, &mut look);
    let packed = [1, 2, 3].map(|own| locked(&text, 9, Form::Digest, own, false));
    run("packed secrets", 20_000, 32 << 20, &packed, &mut look);
    // Less of these: each of them is worth many of the others in time.
    run("owned secrets", 5_000, 8 << 20, &owned, &mut look);
    assert!((7..200_000).contains(&passed), "{passed}");
    // Every single bit counts, but for those of how the key packet is told from others, and of
    // how many bits the numbers in it have.
    let step = |at: usize| if at < good.len() { 1 } else { 5 };
    for (at, good) in good.iter().chain(&owned).enumerate() {
        for bit in (16..good.len() * 8).step_by(step(at)) {
            let mut own = good.clone();
            own[bit / 8] ^= 1 << (bit % 8);
            let own = desk.text(&own, true);
            let same = at > 3 && own.as_ref() == Some(&text);
            assert!(own.is_none() || same, "bit {bit}");
        }
        for size in (0..good.len()).step_by(step(at)) {
            assert_eq!(desk.text(&good[..size], true), None, "{size} bytes");
        }
    }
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
/// A key that cannot be read to its end may lack the signature that takes it back.
#[test]
fn a_key_that_is_cut_counts_for_nothing() {
    let folder = Folder::new("cut");
    let path = folder.0.join("ring.gpg");
    let whole = file("gpgv/suite/fixtures/said", "signers.key");
    let count = |raw: &[u8]| {
        std::fs::write(&path, raw).unwrap();
        Ring::open(&path).unwrap().keys().count()
    };
    let all = count(&whole);
    assert!(all > 1);
    assert_eq!(count(&whole[..whole.len() - 1]), all - 1);
    // A signature of an unknown version, and a part of another key.
    assert_eq!(count(&[&whole[..], &[&[0x88, 16, 16][..], &[0; 15]].concat()].concat()), all - 1);
    assert_eq!(count(&[&whole[..], &[0x98, 3, 9, 0, 0]].concat()), all - 1);
    assert_eq!(count(&[&[0x98, 3, 9, 0, 0], &whole[..]].concat()), 0);
    // A packet of trust that does not say how long it is.
    assert_eq!(count(&[&whole[..], &[0xb3]].concat()), all - 1);
    assert_eq!(count(&[&whole[..], &[0xcd, 0xe1, 97, 97, 1, 97]].concat()), all - 1);
}
