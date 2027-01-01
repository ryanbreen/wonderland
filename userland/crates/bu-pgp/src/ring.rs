//! The files that hold public keys: packets one after the other, or a keybox, which has a record
//! for each key with what a search needs in front of the packets.
//!
//! A program that changes a file locks it, reads it again, writes a new one beside it, and puts
//! this in its place. So two of them at once lose nothing, and nobody ever reads half a file.
//! Whatever a change is not about stays byte for byte, whether it is understood here or not.
use crate::{
    armor::{Note, Notes},
    key::PublicKey,
    keyblock::{Keyblock, Part, Subkey, User},
    packet::{tag, Bytes, Content, Packet, Packets},
    parts,
    say::{now, Console, Failure, Result},
    signature::{mailbox, Signature},
};
use bu_secret::Secret;
use std::{
    fs::{File, Metadata, OpenOptions},
    io::{self, Cursor, Read, Write},
    os::{
        fd::AsFd,
        unix::fs::{fchown, MetadataExt, OpenOptionsExt},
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
    /// Its bytes in the file: the packets, or a record of a keybox.
    raw: Vec<u8>,
    kind: Kind,
}
impl Stored {
    /// A new key. An error is one that has no place in such a file.
    pub fn new(block: Keyblock, kind: Kind) -> Result<Box<Self>> {
        let raw = match kind {
            Kind::Box => parts::record(&block, now() as u32),
            Kind::Packets => {
                let mut raw = Vec::new();
                block.write(&mut raw);
                Some(raw)
            }
        };
        let raw = raw.ok_or_else(|| Failure::new("Key too large", 0))?;
        Ok(Box::new(Self { block, raw, kind }))
    }
    /// Whether a private part stands among its packets, as very old programs left it there.
    pub fn has_private(&self) -> bool {
        let raw = match self.kind {
            Kind::Box => parts::packets(&self.raw).unwrap_or_default(),
            Kind::Packets => &self.raw,
        };
        let (all, _) = parts::pieces(raw);
        all.iter()
            .any(|own| matches!(own.tag, tag::SECRET_KEY | tag::SECRET_SUBKEY))
    }
    /// The key with other parts. What is not understood of it stays.
    pub fn change(&mut self, block: Keyblock) -> Result<()> {
        let raw = match self.kind {
            Kind::Box => parts::changed_record(&self.raw, &self.block, &block),
            Kind::Packets => parts::changed(&self.raw, &block),
        };
        self.raw = raw.ok_or_else(|| {
            Failure::new("this key has a form in the file that cannot be changed", 0)
        })?;
        self.block = block;
        Ok(())
    }
}

/// The keys in a stream of packets.
pub struct Blocks {
    packets: Packets,
    next: Option<Packet>,
    /// Keys of a version that nobody can use any more.
    pub old: usize,
    failed: Option<Failure>,
    /// A key or a signature was there that cannot be understood.
    broken: bool,
    /// The packets are those of a file that belongs to a program.
    of_file: bool,
}
/// Something that stands on its own among the packets of a file with keys.
pub enum Found {
    /// A key, and what stands behind each public part if it is a private one.
    Key(Keyblock, Option<Vec<Behind>>),
    /// A signature that takes a key back.
    Revocation(Signature),
}
/// The private part of a key in a packet, which may be there without any protection.
pub struct Behind {
    pub key: PublicKey,
    pub raw: Secret,
}
impl Blocks {
    pub fn new(packets: Packets) -> Self {
        Self {
            packets,
            next: None,
            old: 0,
            failed: None,
            broken: false,
            of_file: false,
        }
    }
    /// The same for a file with keys, where neither compressed packets nor private subkeys count.
    pub fn of_file(packets: Packets) -> Self {
        Self {
            of_file: true,
            ..Self::new(packets)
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
        let mut found: Option<(Keyblock, Option<Vec<Behind>>)> = None;
        let mut part = Part::Primary;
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
                    if kind == tag::COMPRESSED && !self.of_file {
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
                        Ok((own, rest)) => {
                            let behind = (kind == tag::SECRET_KEY).then(|| Behind {
                                key: own.clone(),
                                raw: Secret(rest.to_vec()),
                            });
                            found = Some((Keyblock::new(own), behind.map(|own| vec![own])));
                        }
                        Err(why) => {
                            self.broken = true;
                            error(self, kind, &why);
                            skips = true;
                        }
                    }
                }
                tag::SIGNATURE => match (Signature::read(raw), &mut found) {
                    _ if skips => {}
                    (Ok(own), Some((block, _))) => block.sigs(part).push(own),
                    (Ok(own), None) if own.class == 0x20 => {
                        return Ok(Some(Found::Revocation(own)))
                    }
                    (Err(why), _) => {
                        self.broken = true;
                        error(self, kind, &why);
                    }
                    _ => {}
                },
                tag::USER_ID | tag::ATTRIBUTE => {
                    if let Some((block, _)) = &mut found {
                        skips = false;
                        part = Part::User(block.users.len());
                        block.users.push(User {
                            is_name: kind == tag::USER_ID,
                            name: raw.clone(),
                            sigs: Vec::new(),
                        });
                    }
                }
                tag::PUBLIC_SUBKEY | tag::SECRET_SUBKEY => {
                    let Some((block, secret)) = &mut found else {
                        continue;
                    };
                    skips = false;
                    match PublicKey::read(raw) {
                        _ if self.of_file && kind == tag::SECRET_SUBKEY && secret.is_none() => {
                            skips = true;
                        }
                        Ok((key, rest)) if key.version > 3 => {
                            if let (Some(all), tag::SECRET_SUBKEY) = (secret, kind) {
                                all.push(Behind {
                                    key: key.clone(),
                                    raw: Secret(rest.to_vec()),
                                });
                            }
                            part = Part::Subkey(block.subkeys.len());
                            block.subkeys.push(Subkey {
                                key,
                                sigs: Vec::new(),
                            });
                        }
                        own => {
                            if let Err(why) = own {
                                self.broken = true;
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
    /// What is wrong with the file.
    pub faults: Vec<Note>,
    pub failure: Option<Failure>,
    /// Which file it was when it was read. None for one that is only in the memory.
    stamp: Option<Stamp>,
    lock: Option<Lock>,
}
/// Which file it is, and in which state.
#[derive(Clone, Copy, PartialEq)]
struct Stamp([i64; 5]);
impl Stamp {
    fn of(own: &Metadata) -> Self {
        let place = [own.dev() as i64, own.ino() as i64];
        let [dev, ino] = place;
        Self([dev, ino, own.size() as i64, own.mtime(), own.mtime_nsec()])
    }
}
/// The bytes that every keybox begins with.
fn is_box(raw: &[u8]) -> bool {
    raw.get(4..12)
        .is_some_and(|own| own[0] == 1 && own[4..] == *b"KBXf")
}
impl Ring {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let mut own = Self::nowhere(path, Kind::Packets);
        own.fill(&file)?;
        Ok(own)
    }
    /// One without a file, which nobody writes.
    pub fn nowhere(path: &Path, kind: Kind) -> Self {
        Self {
            path: path.to_owned(),
            shown: crate::say::shown(path.as_os_str().as_encoded_bytes()),
            kind,
            entries: Vec::new(),
            faults: Vec::new(),
            failure: None,
            stamp: None,
            lock: None,
        }
    }
    /// Whether two of them are the same file.
    pub fn is(&self, other: &Self) -> bool {
        let file = |own: &Self| own.stamp.map(|own| [own.0[0], own.0[1]]);
        self.path == other.path || file(self).is_some() && file(self) == file(other)
    }
    fn fill(&mut self, mut file: &File) -> io::Result<()> {
        let about = file.metadata()?;
        if about.is_dir() {
            return Err(io::ErrorKind::IsADirectory.into());
        }
        let mut raw = Vec::new();
        file.read_to_end(&mut raw)?;
        self.stamp = Some(Stamp::of(&about));
        self.entries.clear();
        (self.failure, self.faults) = (None, Vec::new());
        let named = self.path.extension().is_some_and(|own| own == "kbx");
        self.kind = match is_box(&raw) || raw.is_empty() && named {
            true => Kind::Box,
            false => Kind::Packets,
        };
        let done = match self.kind {
            Kind::Box => self.records(&raw),
            Kind::Packets => self.packets(&raw),
        };
        self.failure = done.err();
        Ok(())
    }
    /// Each key with all that is behind it up to the next one, understood or not.
    fn packets(&mut self, raw: &[u8]) -> Result<()> {
        let (all, _) = parts::pieces(raw);
        let begins = |own: &&parts::Piece<'_>| {
            own.at > 0 && matches!(own.tag, tag::PUBLIC_KEY | tag::SECRET_KEY)
        };
        let mut from = 0;
        let ends = all.iter().filter(begins).map(|own| own.at);
        for end in ends.chain([raw.len()]) {
            let own = &raw[from..end];
            from = end;
            let packets = Packets::new(Box::new(Cursor::new(own.to_vec())), false);
            let mut blocks = Blocks::of_file(packets);
            let mut found = None;
            let done = loop {
                let next = blocks.next();
                self.faults.extend(blocks.notes().take());
                match next {
                    Ok(Some(Found::Key(block, None))) => found = Some(block),
                    Ok(Some(_)) => {}
                    own => break own.map(drop),
                }
            };
            let raw = own.to_vec();
            // One that cannot be read to its end may lack what takes it back. So may the one in
            // front of a key that is none.
            let lost = blocks.broken && found.is_none();
            if let Some(last) = self.entries.last_mut().filter(|_| lost) {
                if let Entry::Key(own) = last {
                    *last = Entry::Other(std::mem::take(&mut own.raw));
                }
            }
            self.entries.push(match found.filter(|_| done.is_ok() && !blocks.broken) {
                Some(block) => Entry::Key(Box::new(Stored {
                    block,
                    raw,
                    kind: Kind::Packets,
                })),
                None => Entry::Other(raw),
            });
            done?;
            if lost {
                return Err(Failure::invalid_packet());
            }
        }
        Ok(())
    }
    fn records(&mut self, raw: &[u8]) -> Result<()> {
        let mut rest = raw;
        while !rest.is_empty() {
            let size = Bytes(rest).word().unwrap_or(0) as usize;
            if size < 5 || size > rest.len() {
                return Err(Failure::new("Invalid keybox", 0));
            }
            let (own, next) = rest.split_at(size);
            rest = next;
            let raw = own.to_vec();
            let block = (own[4] == 2).then(|| parts::packets(own));
            self.entries
                .push(match block.flatten().and_then(parts::block) {
                    Some(block) => Entry::Key(Box::new(Stored {
                        block,
                        raw,
                        kind: Kind::Box,
                    })),
                    None => Entry::Other(raw),
                });
        }
        Ok(())
    }
    pub fn keys(&self) -> impl Iterator<Item = &Keyblock> {
        self.entries.iter().filter_map(|own| match own {
            Entry::Key(own) => Some(&own.block),
            Entry::Other(_) => None,
        })
    }
    /// The file for this program alone, with the keys that are in it now, until it is saved.
    pub fn lock(&mut self) -> Result<()> {
        if self.lock.is_some() {
            return Ok(());
        }
        let lock = Lock::new(&self.path)?;
        self.fill(lock.file())?;
        match &self.failure {
            None => {
                self.lock = Some(lock);
                Ok(())
            }
            // Nothing that is not understood is written over.
            Some(own) => Err(own.clone()),
        }
    }
    pub fn is_locked(&self) -> bool {
        self.lock.is_some()
    }
    /// Let others have the file, which stays as it was.
    pub fn unlock(&mut self) {
        self.lock = None;
    }
    /// Put the keys into the file that was locked, and let others have it.
    pub fn save(&mut self) -> Result<()> {
        let Some(_lock) = self.lock.take() else {
            return Err(Failure::new("the file was not locked", 0));
        };
        let mut out = Vec::new();
        if self.kind == Kind::Box && self.entries.is_empty() {
            out = head();
        }
        if let (Kind::Box, Some(Entry::Key(_))) = (self.kind, self.entries.first()) {
            out = head();
        }
        for own in &self.entries {
            out.extend(match own {
                Entry::Other(raw) => raw,
                Entry::Key(own) => &own.raw,
            });
        }
        self.stamp = Some(Stamp::of(&replace(&self.path, &out)?));
        Ok(())
    }
}
/// Make a file for keys, unless there is one.
pub fn make(path: &Path, kind: Kind) -> Result<()> {
    let raw = match kind {
        Kind::Box => head(),
        Kind::Packets => Vec::new(),
    };
    let mut to = OpenOptions::new();
    match to.write(true).create_new(true).mode(0o600).open(path) {
        Ok(mut file) => Ok(file.write_all(&raw)?),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e.into()),
    }
}
/// The first record of a keybox that is made now.
fn head() -> Vec<u8> {
    let time = (now() as u32).to_be_bytes();
    let mut own = b"\0\0\0\x20\x01\x01\0\x02KBXf\0\0\0\0".to_vec();
    own.extend(time);
    own.extend(time);
    own.resize(32, 0);
    own
}

/// A file that nobody else changes for now.
pub struct Lock(File);
impl Lock {
    /// The file itself, open at its first byte.
    pub fn file(&self) -> &File {
        &self.0
    }
    /// Wait for the lock of a file. The lock is on the file itself, so one that has taken its
    /// place in the meantime needs a new one.
    pub fn new(path: &Path) -> io::Result<Self> {
        Self::held(path, OpenOptions::new().read(true).write(true))
    }
    /// The same for a folder, for whoever changes files in it.
    pub fn folder(path: &Path) -> io::Result<Self> {
        Self::held(path, OpenOptions::new().read(true))
    }
    fn held(path: &Path, how: &OpenOptions) -> io::Result<Self> {
        let mut waits = Duration::from_millis(5);
        loop {
            let file = how.open(path)?;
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
/// Give a file a new content at once. What was there stays until all of the new one is on disk, and
/// its owner, its group, and its mode stay in any case.
pub fn replace(path: &Path, raw: &[u8]) -> io::Result<Metadata> {
    // The file that a link points to is the one to change.
    let path = std::fs::canonicalize(path)?;
    let old = std::fs::metadata(&path)?;
    let beside = beside(&path)?;
    let (scratch, mut file) = bu_sys::ScratchFile::create(beside.clone())?;
    file.write_all(raw)?;
    belongs_as(&file, &old)?;
    file.sync_all()?;
    let new = file.metadata()?;
    drop(file);
    std::fs::rename(&beside, &path)?;
    scratch.keep()?;
    if let Some(folder) = path.parent() {
        // Not every system can sync a folder.
        let _ = File::open(folder).and_then(|own| own.sync_all());
    }
    Ok(new)
}
/// The name of a new file until it takes the place of another one. It is random, so that two
/// threads never have the same one.
pub fn beside(path: &Path) -> io::Result<PathBuf> {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    let own = u64::from_ne_bytes(bu_cipher::random()?);
    name.push(format!(".new-{own:016x}"));
    Ok(path.with_file_name(name))
}
/// Give a file the owner, the group, and the mode of another one.
pub fn belongs_as(file: &File, old: &Metadata) -> io::Result<()> {
    let new = file.metadata()?;
    if (new.uid(), new.gid()) != (old.uid(), old.gid()) {
        let done = fchown(file, Some(old.uid()), Some(old.gid()));
        done.map_err(|_| Failure::new("the owner of the file cannot be kept", 0))?;
    }
    if file.metadata()?.mode() != old.mode() {
        file.set_permissions(old.permissions())?;
    }
    Ok(())
}

/// All files with keys that a program looks into.
#[derive(Default)]
pub struct Rings(pub Vec<Ring>);
impl Rings {
    /// Whether the files are still those that were read.
    pub fn are_current(&self) -> bool {
        self.0.iter().all(|own| {
            let now = std::fs::metadata(&own.path).ok();
            now.map(|own| Stamp::of(&own)) == own.stamp
        })
    }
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
