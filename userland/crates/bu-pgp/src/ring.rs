//! The files that hold public keys: packets one after the other, or a keybox, which has a record
//! for each key with what a search needs in front of the packets.
//!
//! A program that changes a file locks it, reads it again, writes a new one beside it, and puts
//! this in its place. So two of them at once lose nothing, and nobody ever reads half a file.
use crate::{
    algorithm::Hash,
    armor::{Note, Notes},
    key::PublicKey,
    keyblock::{Keyblock, Subkey, User},
    packet::{tag, Bytes, Content, Packet, Packets},
    say::{now, Console, Failure, Result},
    signature::{mailbox, Signature},
};
use std::{
    fs::{File, OpenOptions},
    io::{self, Cursor, Read, Write},
    os::{
        fd::AsFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Box,
    Packets,
}
/// A key in a file, or something else that stays there as it is.
#[derive(Clone, Debug)]
pub enum Entry {
    Key(Box<Stored>),
    Other(Vec<u8>),
}
#[derive(Clone, Debug)]
pub struct Stored {
    pub block: Keyblock,
    /// Its bytes in the file. None for a key that is new or has changed.
    raw: Option<Vec<u8>>,
    /// When it came into the file.
    made: u32,
}
impl Stored {
    pub fn new(block: Keyblock) -> Box<Self> {
        let made = now() as u32;
        let raw = None;
        Box::new(Self { block, raw, made })
    }
    pub fn change(&mut self, block: Keyblock) {
        self.block = block;
        self.raw = None;
    }
}

/// The keys in a stream of packets.
pub struct Blocks {
    packets: Packets,
    next: Option<Packet>,
    /// Keys of a version that nobody can use any more.
    pub old: usize,
    failed: Option<Failure>,
}
/// Something that stands on its own among the packets of a file with keys.
pub enum Found {
    /// A key, and whether it is a private one.
    Key(Keyblock, bool),
    /// A signature that takes a key back.
    Revocation(Signature),
}
impl Blocks {
    pub fn new(packets: Packets) -> Self {
        Self {
            packets,
            next: None,
            old: 0,
            failed: None,
        }
    }
    pub fn notes(&self) -> &Notes {
        &self.packets.notes
    }
    fn packet(&mut self) -> Result<Option<Packet>> {
        if let Some(own) = self.next.take() {
            return Ok(Some(own));
        }
        self.packets.next()
    }
    /// The next one. An error ends the file, but not before the key in front of it is given.
    pub fn next(&mut self) -> Result<Option<Found>> {
        if let Some(own) = self.failed.take() {
            return Err(own);
        }
        let error = |own: &Self, tag, why: &str| {
            let text = format!("packet({tag}) {why}");
            own.packets.notes.add(Note::Error(text));
        };
        let mut found: Option<(Keyblock, bool)> = None;
        // What belongs to a part that is not understood is passed over with it.
        let mut skips = false;
        loop {
            let next = match self.packet() {
                Ok(own) => own,
                Err(e) if found.is_some() && e.code == 14 => {
                    self.failed = Some(e);
                    break;
                }
                own => own?,
            };
            let Some(next) = next else { break };
            let kind = next.header.tag;
            let raw = match &next.content {
                Content::Bytes(own) => own,
                Content::Cut(_) => return Err(Failure::invalid_packet()),
                Content::Stream => {
                    if kind == tag::COMPRESSED {
                        let algorithm = self.packets.bytes(1)?.0;
                        let algorithm = algorithm.first().copied();
                        self.packets.enter(algorithm.unwrap_or(255))?;
                    }
                    continue;
                }
            };
            match kind {
                tag::PUBLIC_KEY | tag::SECRET_KEY => {
                    if found.is_some() {
                        self.next = Some(next);
                        break;
                    }
                    skips = false;
                    match PublicKey::read(raw) {
                        Ok((own, _)) if own.version < 4 => {
                            self.old += 1;
                            skips = true;
                        }
                        Ok((own, _)) => found = Some((Keyblock::new(own), kind == tag::SECRET_KEY)),
                        Err(why) => {
                            error(self, kind, &why);
                            skips = true;
                        }
                    }
                }
                tag::SIGNATURE => match (Signature::read(raw), &mut found) {
                    _ if skips => {}
                    (Ok(own), Some((block, _))) => block.sigs().push(own),
                    (Ok(own), None) if own.class == 0x20 => {
                        return Ok(Some(Found::Revocation(own)))
                    }
                    (Err(why), _) => error(self, kind, &why),
                    _ => {}
                },
                tag::USER_ID | tag::ATTRIBUTE => {
                    if let Some((block, _)) = &mut found {
                        skips = false;
                        block.users.push(User {
                            is_name: kind == tag::USER_ID,
                            name: raw.clone(),
                            sigs: Vec::new(),
                        });
                    }
                }
                tag::PUBLIC_SUBKEY | tag::SECRET_SUBKEY => {
                    let Some((block, _)) = &mut found else {
                        continue;
                    };
                    skips = false;
                    match PublicKey::read(raw) {
                        Ok((key, _)) if key.version > 3 => block.subkeys.push(Subkey {
                            key,
                            sigs: Vec::new(),
                        }),
                        own => {
                            if let Err(why) = own {
                                error(self, kind, &why);
                            }
                            skips = true;
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(found.map(|(block, secret)| Found::Key(block, secret)))
    }
}

/// How a person names a key.
#[derive(Clone, Debug, PartialEq)]
pub enum Who {
    /// A fingerprint, or the end of one.
    Id(Vec<u8>),
    /// The same for exactly this subkey.
    Exactly(Vec<u8>),
    Grip(Vec<u8>),
    /// A whole name.
    Name(Vec<u8>),
    /// A whole address, and a part of one.
    Mail(Vec<u8>),
    PartOfMail(Vec<u8>),
    Part(Vec<u8>),
}
impl Who {
    pub fn read(text: &[u8]) -> Result<Self> {
        let bad = || Err(Failure::new("Invalid user ID", 37));
        let text = text.trim_ascii();
        let Some((first, rest)) = text.split_first() else {
            return bad();
        };
        let lower = |own: &[u8]| own.to_ascii_lowercase();
        Ok(match first {
            b'=' => Self::Name(rest.to_vec()),
            b'<' => Self::Mail(lower(rest.strip_suffix(b">").unwrap_or(rest))),
            b'@' => Self::PartOfMail(lower(rest)),
            b'*' => Self::Part(lower(rest)),
            b'&' => match crate::say::unhex(rest).filter(|own| own.len() == 20) {
                Some(own) => Self::Grip(own),
                None => return bad(),
            },
            b'#' | b'/' | b'.' | b'+' | b'~' | b'!' => return bad(),
            _ => {
                let own = text.strip_suffix(b"!");
                let hex = own.unwrap_or(text);
                let hex: Vec<u8> = match hex.len() {
                    // The groups of a fingerprint.
                    45.. => hex.iter().filter(|b| **b != b' ').copied().collect(),
                    _ => hex.to_vec(),
                };
                let (front, hex) = match hex.strip_prefix(b"0x") {
                    Some(own) => (true, own),
                    None => (false, &hex[..]),
                };
                // A zero in front stands for the same.
                let hex = match hex {
                    [b'0', rest @ ..] if matches!(rest.len(), 8 | 16 | 32 | 40) => rest,
                    own => own,
                };
                let id = crate::say::unhex(hex).filter(|own| matches!(own.len(), 4 | 8 | 20 | 32));
                match id {
                    Some(id) if own.is_some() => Self::Exactly(id),
                    Some(id) => Self::Id(id),
                    None if front && hex.iter().all(u8::is_ascii_hexdigit) => return bad(),
                    None => Self::Part(lower(text)),
                }
            }
        })
    }
    fn is_id(key: &PublicKey, id: &[u8]) -> bool {
        match id.len() {
            20 | 32 => key.fingerprint == id,
            4 => key.id()[4..] == *id,
            _ => key.id()[..] == *id,
        }
    }
    /// The key in a block that this is about, the primary one for a name.
    pub fn fits(&self, block: &Keyblock) -> Option<usize> {
        let at = |fits: &dyn Fn(&PublicKey) -> bool| block.keys().position(fits);
        let name = |fits: &dyn Fn(&[u8]) -> bool| {
            let mut names = block.users.iter().filter(|own| own.is_name);
            names.any(|own| fits(&own.name)).then_some(0)
        };
        let has = |all: &[u8], part: &[u8]| {
            part.is_empty()
                || all
                    .to_ascii_lowercase()
                    .windows(part.len())
                    .any(|own| own == part)
        };
        match self {
            Self::Id(id) | Self::Exactly(id) => at(&|own| Self::is_id(own, id)),
            Self::Grip(grip) => at(&|own| own.keygrip().as_ref() == Some(grip)),
            Self::Name(own) => name(&|name| name == own),
            Self::Mail(own) => name(&|name| address(name).as_ref() == Some(own)),
            Self::PartOfMail(own) => {
                name(&|name| address(name).is_some_and(|name| has(&name, own)))
            }
            Self::Part(own) => name(&|name| has(name, own)),
        }
    }
}
/// The address of a name, in any form that has one.
fn address(name: &[u8]) -> Option<Vec<u8>> {
    mailbox(name).or_else(|| {
        let from = name.iter().position(|b| *b == b'<')? + 1;
        let size = name[from..].iter().position(|b| *b == b'>')?;
        Some(name[from..from + size].to_ascii_lowercase())
    })
}

pub struct Ring {
    pub path: PathBuf,
    /// The path as a person sees it.
    pub shown: String,
    pub kind: Kind,
    pub entries: Vec<Entry>,
    /// When the keybox was made.
    made: u32,
    /// What is wrong with the file.
    pub faults: Vec<Note>,
    pub failure: Option<Failure>,
}
/// The bytes that every keybox begins with.
fn is_box(raw: &[u8]) -> bool {
    raw.get(4..12)
        .is_some_and(|own| own[0] == 1 && own[4..] == *b"KBXf")
}
impl Ring {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let mut own = Self {
            path: path.to_owned(),
            shown: crate::say::shown(path.as_os_str().as_encoded_bytes()),
            kind: Kind::Packets,
            entries: Vec::new(),
            made: now() as u32,
            faults: Vec::new(),
            failure: None,
        };
        own.fill(&mut file)?;
        Ok(own)
    }
    fn fill(&mut self, file: &mut File) -> io::Result<()> {
        if file.metadata()?.is_dir() {
            return Err(io::ErrorKind::IsADirectory.into());
        }
        let mut raw = Vec::new();
        file.read_to_end(&mut raw)?;
        self.entries.clear();
        (self.failure, self.faults) = (None, Vec::new());
        let named = self.path.extension().is_some_and(|own| own == "kbx");
        self.kind = match is_box(&raw) || raw.is_empty() && named {
            true => Kind::Box,
            false => Kind::Packets,
        };
        let done = match self.kind {
            Kind::Box => self.records(&raw),
            Kind::Packets => self.packets(raw),
        };
        self.failure = done.err();
        Ok(())
    }
    fn packets(&mut self, raw: Vec<u8>) -> Result<()> {
        if raw.is_empty() {
            return Ok(());
        }
        let mut blocks = Blocks::new(Packets::new(Box::new(Cursor::new(raw)), false));
        loop {
            let next = blocks.next();
            self.faults.extend(blocks.notes().take());
            match next? {
                None => return Ok(()),
                Some(Found::Key(block, false)) => self.entries.push(Entry::Key(Stored::new(block))),
                Some(_) => {}
            }
        }
    }
    fn records(&mut self, raw: &[u8]) -> Result<()> {
        let mut rest = raw;
        while let Some(size) = Bytes(rest).word() {
            let size = size as usize;
            if size < 5 || size > rest.len() {
                return Err(Failure::new("Invalid keybox", 0));
            }
            let (own, next) = rest.split_at(size);
            rest = next;
            match own[4] {
                0 => {}
                1 => self.made = own.get(16..).and_then(|own| Bytes(own).word()).unwrap_or(0),
                2 => {
                    let key = stored(own);
                    self.entries.push(match key {
                        Some(key) => Entry::Key(Box::new(key)),
                        None => Entry::Other(own.to_vec()),
                    });
                }
                _ => self.entries.push(Entry::Other(own.to_vec())),
            }
        }
        Ok(())
    }
    pub fn keys(&self) -> impl Iterator<Item = &Keyblock> {
        self.entries.iter().filter_map(|own| match own {
            Entry::Key(own) => Some(&own.block),
            Entry::Other(_) => None,
        })
    }
    /// The file for this program alone, with the keys that are in it now.
    pub fn lock(&mut self) -> Result<Lock> {
        let lock = Lock::new(&self.path)?;
        self.fill(&mut File::open(&self.path)?)?;
        match self.failure.take() {
            None => Ok(lock),
            // Nothing that is not understood is written over.
            Some(own) => Err(own),
        }
    }
    /// Put the keys into the file.
    pub fn save(&mut self, _: &Lock) -> Result<()> {
        let mut out = Vec::new();
        if self.kind == Kind::Box {
            out = head(self.made, now() as u32);
        }
        for own in &mut self.entries {
            match own {
                Entry::Other(raw) => out.extend(&raw[..]),
                Entry::Key(own) => {
                    let raw = match (own.raw.take(), self.kind) {
                        (Some(raw), Kind::Box) => raw,
                        (_, Kind::Box) => record(&own.block, own.made),
                        _ => {
                            let mut raw = Vec::new();
                            own.block.write(&mut raw);
                            raw
                        }
                    };
                    out.extend(&raw);
                    own.raw = Some(raw);
                }
            }
        }
        Ok(replace(&self.path, &out)?)
    }
}
/// Make a file for keys, unless there is one.
pub fn make(path: &Path, kind: Kind) -> Result<()> {
    let time = now() as u32;
    let raw = match kind {
        Kind::Box => head(time, time),
        Kind::Packets => Vec::new(),
    };
    let mut to = OpenOptions::new();
    match to.write(true).create_new(true).mode(0o600).open(path) {
        Ok(mut file) => Ok(file.write_all(&raw)?),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e.into()),
    }
}
/// The first record of a keybox.
fn head(made: u32, kept: u32) -> Vec<u8> {
    let mut own = b"\0\0\0\x20\x01\x01\0\x02KBXf\0\0\0\0".to_vec();
    own.extend(made.to_be_bytes());
    own.extend(kept.to_be_bytes());
    own.resize(32, 0);
    own
}
fn stored(raw: &[u8]) -> Option<Stored> {
    let mut front = Bytes(raw.get(8..)?);
    let (from, size) = (front.word()? as usize, front.word()? as usize);
    let own = raw.get(from..from.checked_add(size)?)?;
    let packets = Packets::new(Box::new(Cursor::new(own.to_vec())), false);
    let Ok(Some(Found::Key(block, false))) = Blocks::new(packets).next() else {
        return None;
    };
    // Behind the keys, the serial number, the names, and the signatures.
    front.take(2)?;
    let table = |front: &mut Bytes<'_>| {
        let (count, size) = (front.short()?, front.short()?);
        front.take(usize::from(count) * usize::from(size)).map(drop)
    };
    let mut made = || {
        let count = usize::from(Bytes(raw.get(16..)?).short()?);
        let size = usize::from(front.short()?);
        front.take(count * size)?;
        let serial = front.short()?;
        front.take(serial.into())?;
        table(&mut front)?;
        table(&mut front)?;
        front.take(12)?;
        front.word()
    };
    Some(Stored {
        block,
        made: made().unwrap_or(0),
        raw: Some(raw.to_vec()),
    })
}
/// The record of a key in a keybox.
fn record(block: &Keyblock, made: u32) -> Vec<u8> {
    let mut packets = Vec::new();
    block.write(&mut packets);
    let long = block.keys().any(|own| own.fingerprint.len() == 32);
    let key_size: usize = if long { 56 } else { 28 };
    let keys: Vec<_> = block.keys().collect();
    let sigs = block.all_sigs().count();
    let from = 20 + keys.len() * key_size + 2 + 4 + 12 * block.users.len() + 4 + 4 * sigs + 20;
    let short = |own: usize| (own as u16).to_be_bytes();
    let word = |own: usize| (own as u32).to_be_bytes();
    let mut own = vec![0; 4];
    own.extend([2, if long { 2 } else { 1 }, 0, 0]);
    own.extend(word(from));
    own.extend(word(packets.len()));
    own.extend(short(keys.len()));
    own.extend(short(key_size));
    for key in &keys {
        let start = own.len();
        if long {
            own.extend(&key.fingerprint[..]);
            own.resize(start + 32, 0);
            // Whether the fingerprint takes all of its room.
            own.extend(if key.fingerprint.len() == 32 {
                [0, 0x80]
            } else {
                [0, 0]
            });
        } else {
            own.extend(&key.fingerprint[..]);
            own.extend(word(start + 12));
        }
        own.resize(start + key_size, 0);
    }
    own.extend([0, 0]);
    own.extend(short(block.users.len()));
    own.extend(short(12));
    // Where each name is among the packets.
    let mut at = Vec::new();
    let mut front = Vec::new();
    block.primary.write(true, &mut front);
    let sigs_of = |sigs: &[Signature], out: &mut Vec<u8>| {
        for sig in sigs {
            crate::packet::written(tag::SIGNATURE, &sig.body, out);
        }
    };
    sigs_of(&block.direct, &mut front);
    for user in &block.users {
        let kind = if user.is_name {
            tag::USER_ID
        } else {
            tag::ATTRIBUTE
        };
        crate::packet::written(kind, &user.name, &mut front);
        at.push(from + front.len() - user.name.len());
        sigs_of(&user.sigs, &mut front);
    }
    for (user, at) in block.users.iter().zip(at) {
        own.extend(word(at));
        own.extend(word(user.name.len()));
        own.extend([0; 4]);
    }
    own.extend(short(sigs));
    own.extend(short(4));
    own.resize(own.len() + 4 * sigs, 0);
    own.extend([0; 12]);
    own.extend(made.to_be_bytes());
    own.extend([0; 4]);
    own.extend(&packets);
    let size = word(own.len() + 20);
    own[..4].copy_from_slice(&size);
    let sum = Hash::SHA1.of(&[&own]);
    own.extend(sum);
    own
}

/// A file that nobody else changes for now.
pub struct Lock(#[allow(dead_code)] File);
impl Lock {
    /// Wait for the lock of a file. The lock is on the file itself, so one that has taken its
    /// place in the meantime needs a new one.
    pub fn new(path: &Path) -> io::Result<Self> {
        let mut waits = Duration::from_millis(5);
        loop {
            let file = OpenOptions::new().read(true).write(true).open(path)?;
            match bu_sys::lock_exclusive(file.as_fd()) {
                Ok(()) => {
                    let (own, there) = (file.metadata()?, std::fs::metadata(path)?);
                    if (own.dev(), own.ino()) == (there.dev(), there.ino()) {
                        return Ok(Self(file));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(waits);
                    waits = (waits * 2).min(Duration::from_millis(200));
                }
                Err(e) => return Err(e),
            }
        }
    }
}
/// Give a file a new content at once. What was there stays until all of the new one is on disk.
pub fn replace(path: &Path, raw: &[u8]) -> io::Result<()> {
    // The file that a link points to is the one to change.
    let path = std::fs::canonicalize(path)?;
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".new-{}", std::process::id()));
    let beside = path.with_file_name(name);
    // One that a program left behind which had the same number and was stopped.
    let _ = std::fs::remove_file(&beside);
    let (scratch, mut file) = bu_sys::ScratchFile::create(beside.clone())?;
    file.write_all(raw)?;
    if let Ok(old) = std::fs::metadata(&path) {
        // An owner may have chosen other rights.
        let _ = file.set_permissions(old.permissions());
    }
    file.sync_all()?;
    drop(file);
    std::fs::rename(&beside, &path)?;
    scratch.keep()?;
    if let Some(folder) = path.parent() {
        // Not every system can sync a folder.
        let _ = File::open(folder).and_then(|own| own.sync_all());
    }
    Ok(())
}

/// All files with keys that a program looks into.
#[derive(Default)]
pub struct Rings(pub Vec<Ring>);
impl Rings {
    pub fn keys(&self) -> impl Iterator<Item = &Keyblock> {
        self.0.iter().flat_map(Ring::keys)
    }
    pub fn find(&self, who: &Who) -> Option<(&Keyblock, usize)> {
        self.keys().find_map(|own| Some((own, who.fits(own)?)))
    }
    pub fn key(&self, fingerprint: &[u8]) -> Option<PublicKey> {
        let (block, at) = self.find(&Who::Id(fingerprint.to_vec()))?;
        block.keys().nth(at).cloned()
    }
    /// Tell what is wrong with a file that did not have what was looked for.
    pub fn complain(&self, con: &Console) {
        for own in &self.0 {
            let Some(failure) = &own.failure else {
                continue;
            };
            for note in &own.faults {
                if let Note::Error(text) | Note::Log(text) = note {
                    con.log(text);
                }
            }
            con.log(format_args!("keydb_search failed: {}", failure.text));
        }
    }
}
