//! SFTP version 3 (draft-ietf-secsh-filexfer-02). Requests go out without a wait for
//! the answers to the ones ahead of them, so that a file moves as fast as the way
//! to the server allows.
use super::{
    wire::{Fields, Put},
    Session,
};
use std::{
    collections::{HashMap, VecDeque},
    fmt,
    io::{Read, Write},
};

pub(crate) mod number {
    //! The numbers of the messages (section 3).
    pub(crate) const INIT: u8 = 1;
    pub(crate) const VERSION: u8 = 2;
    pub(crate) const OPEN: u8 = 3;
    pub(crate) const CLOSE: u8 = 4;
    pub(crate) const READ: u8 = 5;
    pub(crate) const WRITE: u8 = 6;
    pub(crate) const LSTAT: u8 = 7;
    pub(crate) const FSTAT: u8 = 8;
    pub(crate) const SETSTAT: u8 = 9;
    pub(crate) const OPENDIR: u8 = 11;
    pub(crate) const READDIR: u8 = 12;
    pub(crate) const REMOVE: u8 = 13;
    pub(crate) const MKDIR: u8 = 14;
    pub(crate) const RMDIR: u8 = 15;
    pub(crate) const REALPATH: u8 = 16;
    pub(crate) const STAT: u8 = 17;
    pub(crate) const RENAME: u8 = 18;
    pub(crate) const READLINK: u8 = 19;
    pub(crate) const SYMLINK: u8 = 20;
    pub(crate) const STATUS: u8 = 101;
    pub(crate) const HANDLE: u8 = 102;
    pub(crate) const DATA: u8 = 103;
    pub(crate) const NAME: u8 = 104;
    pub(crate) const ATTRS: u8 = 105;
    pub(crate) const EXTENDED: u8 = 200;
    pub(crate) const EXTENDED_REPLY: u8 = 201;
}
use number::*;

/// How to open a file (section 6.3).
pub const READS: u32 = 1;
pub const WRITES: u32 = 2;
pub const APPENDS: u32 = 4;
pub const CREATES: u32 = 8;
pub const EMPTIES: u32 = 16;

/// The status that says that there is no more, and the one for a file that is
/// not there (section 7).
const END: u32 = 1;
pub const MISSING: u32 = 2;

/// An extension that servers name, and the numbers that they answer with, called as
/// POSIX has them for statvfs().
const SPACE: &[u8] = b"statvfs@openssh.com";
pub const SPACES: [&str; 11] = [
    "f_bsize",
    "f_frsize",
    "f_blocks",
    "f_bfree",
    "f_bavail",
    "f_files",
    "f_ffree",
    "f_favail",
    "f_fsid",
    "f_flag",
    "f_namemax",
];

/// What one request reads or writes. Each server has to take this much.
const PIECE: usize = 32 << 10;
/// How many requests can be on their way.
const AHEAD: usize = 128;
/// The most that a message can have.
const MOST: usize = 1 << 20;
/// The most that answers ahead of their turn can have together.
const EARLY: usize = 2 * AHEAD * PIECE;

/// Why a request failed.
#[derive(Debug)]
pub enum Error {
    Ssh(super::Error),
    /// The server said no, with one of the codes of section 7.
    Status(u32),
}
impl From<super::Error> for Error {
    fn from(error: super::Error) -> Self {
        Self::Ssh(error)
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ssh(error) => error.fmt(f),
            Self::Status(code) => f.write_str(text(*code)),
        }
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;

/// What a code stands for.
pub fn text(code: u32) -> &'static str {
    match code {
        0 => "No error",
        END => "End of file",
        MISSING => "No such file or directory",
        3 => "Permission denied",
        5 => "Bad message",
        6 => "No connection",
        7 => "Connection lost",
        8 => "Operation not supported by SFTP server",
        _ => "Operation failed",
    }
}
const WRONG: super::Error = super::Error::Wrong("something that is not the answer to a request");

/// What is known of a file (section 5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Attributes {
    pub size: Option<u64>,
    /// The numbers of the user and the group.
    pub owner: Option<(u32, u32)>,
    pub mode: Option<u32>,
    /// The times of access and of change.
    pub times: Option<(u32, u32)>,
}
impl Attributes {
    pub(crate) fn read(fields: &mut Fields) -> super::Result<Self> {
        let flags = fields.number()?;
        let mut this = Self::default();
        if flags & 1 != 0 {
            this.size = Some(fields.long()?);
        }
        if flags & 2 != 0 {
            this.owner = Some((fields.number()?, fields.number()?));
        }
        if flags & 4 != 0 {
            this.mode = Some(fields.number()?);
        }
        if flags & 8 != 0 {
            this.times = Some((fields.number()?, fields.number()?));
        }
        if flags >> 31 != 0 {
            for _ in 0..fields.number()? {
                fields.string()?;
                fields.string()?;
            }
        }
        Ok(this)
    }
    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        let flags = [
            self.size.is_some(),
            self.owner.is_some(),
            self.mode.is_some(),
            self.times.is_some(),
        ];
        let bits = flags.iter().enumerate();
        out.number(bits.map(|(i, on)| u32::from(*on) << i).sum());
        if let Some(size) = self.size {
            out.long(size);
        }
        let pairs = [self.owner, None, self.times];
        for (i, pair) in pairs.into_iter().enumerate() {
            if let Some((one, two)) = pair {
                out.number(one);
                out.number(two);
            }
            if let Some(mode) = self.mode.filter(|_| i == 1) {
                out.number(mode);
            }
        }
    }
    pub fn is_dir(&self) -> bool {
        self.kind() == Some(0o040000)
    }
    pub fn is_link(&self) -> bool {
        self.kind() == Some(0o120000)
    }
    fn kind(&self) -> Option<u32> {
        self.mode.map(|mode| mode & 0o170000)
    }
}

/// An entry of a directory.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: Vec<u8>,
    /// The line for it in a long listing.
    pub long: Vec<u8>,
    pub attributes: Attributes,
}

/// The answer to a request: its kind, and what comes after the number.
struct Answer(Vec<u8>);
impl Answer {
    fn fields(&self) -> Fields<'_> {
        Fields(&self.0[5..])
    }
    /// The code, if this is a status.
    fn status(&self) -> Result<Option<u32>> {
        Ok(match self.0[0] {
            STATUS => Some(self.fields().number()?),
            _ => None,
        })
    }
    /// The fields of an answer of this kind.
    fn of(&self, kind: u8) -> Result<Fields<'_>> {
        match self.status()? {
            _ if self.0[0] == kind => Ok(self.fields()),
            Some(code) if code != 0 => Err(Error::Status(code)),
            _ => Err(WRONG.into()),
        }
    }
    fn fine(&self) -> Result<()> {
        match self.status()? {
            Some(0) => Ok(()),
            Some(code) => Err(Error::Status(code)),
            None => Err(WRONG.into()),
        }
    }
}

/// An open file or directory.
#[derive(Clone, Debug)]
pub struct Handle(Vec<u8>);

pub struct Sftp<S> {
    session: Session<S>,
    last: u32,
    /// The answers that came ahead of the one that something waits for.
    early: HashMap<u32, Answer>,
    /// The bytes of these.
    waiting: usize,
    /// Whether the server takes the names of a new link the other way round than the
    /// draft has them. Those of OpenSSH do: the bytes that Debian 13's sftp sent, and what
    /// its sftp-server made of them, show it (`sshd/src/sftp.rs`).
    swapped: bool,
    /// Whether it tells about file systems.
    spacious: bool,
}
impl<S: Read + Write> Sftp<S> {
    pub fn new(mut session: Session<S>) -> Result<Self> {
        session.subsystem("sftp")?;
        let mut hello = vec![INIT];
        hello.number(3);
        let mut message = Vec::new();
        message.string(&hello);
        session.write(&message)?;
        let swapped = session.server().windows(7).any(|part| part == b"OpenSSH");
        let mut this = Self {
            session,
            last: 0,
            early: HashMap::new(),
            waiting: 0,
            swapped,
            spacious: false,
        };
        let reply = this.message()?;
        let mut fields = Fields(&reply[1..]);
        if reply[0] != VERSION || fields.number()? < 3 {
            return Err(super::Error::Wrong("no version of SFTP that is known here").into());
        }
        // The extensions come as pairs of names and what goes with them (section 4).
        while !fields.0.is_empty() {
            let pair = (fields.string()?, fields.string()?);
            this.spacious |= pair == (SPACE, b"2");
        }
        Ok(this)
    }
    pub fn session(&mut self) -> &mut Session<S> {
        &mut self.session
    }
    /// The next message, which has at least a kind and a number.
    fn message(&mut self) -> Result<Vec<u8>> {
        let start = self.session.wait(4)?;
        let head = start.first_chunk::<4>().ok_or(super::Error::Cut)?;
        let size = u32::from_be_bytes(*head) as usize;
        if !(5..=MOST).contains(&size) {
            return Err(super::Error::Wrong("a message of SFTP of a wrong size").into());
        }
        let there = self.session.wait(4 + size)?;
        let message = there.get(4..4 + size).ok_or(super::Error::Cut)?.to_vec();
        self.session.done(4 + size)?;
        Ok(message)
    }
    /// Send a request, and give its number.
    fn send(&mut self, kind: u8, fill: impl FnOnce(&mut Vec<u8>)) -> Result<u32> {
        self.last = self.last.wrapping_add(1);
        let mut message = vec![0; 4];
        message.push(kind);
        message.number(self.last);
        fill(&mut message);
        let size = message.len() as u32 - 4;
        message[..4].copy_from_slice(&size.to_be_bytes());
        self.session.write(&message)?;
        Ok(self.last)
    }
    fn answer(&mut self, id: u32) -> Result<Answer> {
        if let Some(answer) = self.early.remove(&id) {
            self.waiting -= answer.0.len();
            return Ok(answer);
        }
        loop {
            let message = self.message()?;
            let number = Fields(&message[1..]).number()?;
            if number == id {
                return Ok(Answer(message));
            }
            // No more can be early than are on their way, and none comes twice.
            self.waiting += message.len();
            let much = self.early.len() > 2 * AHEAD || self.waiting > EARLY;
            if much || self.early.insert(number, Answer(message)).is_some() {
                return Err(WRONG.into());
            }
        }
    }
    fn ask(&mut self, kind: u8, fill: impl FnOnce(&mut Vec<u8>)) -> Result<Answer> {
        let id = self.send(kind, fill)?;
        self.answer(id)
    }

    pub fn open(&mut self, path: &[u8], how: u32, mode: Option<u32>) -> Result<Handle> {
        let answer = self.ask(OPEN, |message| {
            message.string(path);
            message.number(how);
            let attributes = Attributes {
                mode,
                ..Attributes::default()
            };
            attributes.write(message);
        })?;
        let handle = answer.of(HANDLE)?.string()?.to_vec();
        Ok(Handle(handle))
    }
    /// What the server tells about an open file, which can be nothing. The path of it
    /// can lead to another file by now, and counts only for what the server does not
    /// tell about an open one, if that is the size. The second value says whether it did.
    pub fn known(&mut self, handle: &Handle, path: &[u8]) -> Result<(Attributes, bool)> {
        let id = self.send(FSTAT, |message| message.string(&handle.0))?;
        self.told(id, path)
    }
    fn told(&mut self, id: u32, path: &[u8]) -> Result<(Attributes, bool)> {
        let own = match self.answer(id)?.of(ATTRS) {
            Ok(mut fields) => Attributes::read(&mut fields)?,
            Err(Error::Status(_)) => Attributes::default(),
            Err(error) => return Err(error),
        };
        if own.size.is_some() {
            return Ok((own, false));
        }
        let there = match self.stat(path, true) {
            Err(Error::Status(_)) => Attributes::default(),
            known => known?,
        };
        let known = Attributes {
            size: there.size,
            owner: own.owner.or(there.owner),
            mode: own.mode.or(there.mode),
            times: own.times.or(there.times),
        };
        Ok((known, true))
    }
    pub fn open_dir(&mut self, path: &[u8]) -> Result<Handle> {
        let answer = self.ask(OPENDIR, |message| message.string(path))?;
        let handle = answer.of(HANDLE)?.string()?.to_vec();
        Ok(Handle(handle))
    }
    pub fn close(&mut self, handle: Handle) -> Result<()> {
        self.ask(CLOSE, |message| message.string(&handle.0))?.fine()
    }
    /// The next entries of a directory, or none at the end.
    pub fn entries(&mut self, handle: &Handle) -> Result<Vec<Entry>> {
        let answer = self.ask(READDIR, |message| message.string(&handle.0))?;
        if answer.status()? == Some(END) {
            return Ok(Vec::new());
        }
        list(&answer)
    }
    /// What is known of a file, or of a link itself.
    pub fn stat(&mut self, path: &[u8], follow: bool) -> Result<Attributes> {
        let kind = if follow { STAT } else { LSTAT };
        let answer = self.ask(kind, |message| message.string(path))?;
        let mut fields = answer.of(ATTRS)?;
        Ok(Attributes::read(&mut fields)?)
    }
    pub fn set(&mut self, path: &[u8], attributes: &Attributes) -> Result<()> {
        let answer = self.ask(SETSTAT, |message| {
            message.string(path);
            attributes.write(message);
        });
        answer?.fine()
    }
    pub fn remove(&mut self, path: &[u8]) -> Result<()> {
        self.ask(REMOVE, |message| message.string(path))?.fine()
    }
    pub fn make_dir(&mut self, path: &[u8], mode: u32) -> Result<()> {
        let answer = self.ask(MKDIR, |message| {
            message.string(path);
            let attributes = Attributes {
                mode: Some(mode),
                ..Attributes::default()
            };
            attributes.write(message);
        });
        answer?.fine()
    }
    pub fn remove_dir(&mut self, path: &[u8]) -> Result<()> {
        self.ask(RMDIR, |message| message.string(path))?.fine()
    }
    /// Whether the server says that it can put a file in the place of another is an
    /// extension of version 3. This one keeps to the draft, where the new name
    /// must be free.
    pub fn rename(&mut self, from: &[u8], to: &[u8]) -> Result<()> {
        let answer = self.ask(RENAME, |message| {
            message.string(from);
            message.string(to);
        });
        answer?.fine()
    }
    /// Make a link with this name to a target.
    pub fn link(&mut self, target: &[u8], name: &[u8]) -> Result<()> {
        let swapped = self.swapped;
        let answer = self.ask(SYMLINK, |message| {
            let (first, second) = if swapped {
                (target, name)
            } else {
                (name, target)
            };
            message.string(first);
            message.string(second);
        });
        answer?.fine()
    }
    pub fn read_link(&mut self, path: &[u8]) -> Result<Vec<u8>> {
        let answer = self.ask(READLINK, |message| message.string(path))?;
        one(&answer)
    }
    /// The whole name of a path. An empty one is the directory after the login.
    pub fn real(&mut self, path: &[u8]) -> Result<Vec<u8>> {
        let answer = self.ask(REALPATH, |message| message.string(path))?;
        one(&answer)
    }

    /// What is known of the file system that a path is on, in the order of `SPACES`.
    pub fn space(&mut self, path: &[u8]) -> Result<Vec<u64>> {
        if !self.spacious {
            return Err(Error::Status(8));
        }
        let answer = self.ask(EXTENDED, |message| {
            message.string(SPACE);
            message.string(path);
        })?;
        let mut fields = answer.of(EXTENDED_REPLY)?;
        let numbers = SPACES.iter().map(|_| Ok(fields.long()?));
        numbers.collect()
    }

    /// Open a file, and learn what is known of it. The first bytes from here on are
    /// on their way then, so that a small file takes no longer for it.
    pub fn look(&mut self, path: &[u8], from: u64) -> Result<(Download<'_, S>, Attributes)> {
        let handle = self.open(path, READS, None)?;
        let id = self.send(FSTAT, |message| message.string(&handle.0))?;
        let mut file = Download {
            sftp: self,
            handle,
            next: from,
            left: None,
            asked: VecDeque::new(),
            ahead: 1,
            over: false,
            guessed: false,
        };
        file.request(from, PIECE, false)?;
        let (known, guessed) = file.sftp.told(id, path)?;
        file.guessed = guessed;
        Ok((file, known))
    }
    /// Write a file from here on.
    pub fn upload(&mut self, handle: Handle, from: u64) -> Upload<'_, S> {
        Upload {
            sftp: self,
            handle,
            next: from,
            sent: VecDeque::new(),
        }
    }
    /// End the session.
    pub fn bye(&mut self) {
        self.session.bye();
    }
}
fn list(answer: &Answer) -> Result<Vec<Entry>> {
    let mut fields = answer.of(NAME)?;
    let mut entries = Vec::new();
    for _ in 0..fields.number()? {
        entries.push(Entry {
            name: fields.string()?.to_vec(),
            long: fields.string()?.to_vec(),
            attributes: Attributes::read(&mut fields)?,
        });
    }
    Ok(entries)
}
/// The name in an answer that has one.
fn one(answer: &Answer) -> Result<Vec<u8>> {
    let first = list(answer)?.into_iter().next();
    Ok(first.ok_or(WRONG)?.name)
}

/// A file on its way here.
pub struct Download<'a, S> {
    sftp: &'a mut Sftp<S>,
    handle: Handle,
    /// Where the next request reads, and how much is left to ask for.
    next: u64,
    left: Option<u64>,
    /// The requests on their way: the number, the place, and the size.
    asked: VecDeque<(u32, u64, usize)>,
    /// How many can be, which grows as the answers come.
    ahead: usize,
    over: bool,
    /// Whether the size that is known of the file is that of its path, where another
    /// one can be by now.
    pub guessed: bool,
}
impl<S: Read + Write> Download<'_, S> {
    fn request(&mut self, from: u64, size: usize, first: bool) -> Result<()> {
        let handle = &self.handle.0;
        let id = self.sftp.send(READ, |message| {
            message.string(handle);
            message.long(from);
            message.number(size as u32);
        })?;
        match first {
            true => self.asked.push_front((id, from, size)),
            false => self.asked.push_back((id, from, size)),
        }
        Ok(())
    }
    /// Whether the open file ends here.
    pub fn ends(&mut self, place: u64) -> Result<bool> {
        let handle = &self.handle.0;
        // It can also end earlier. The byte in front tells.
        for (from, there) in [(place.checked_sub(1), true), (Some(place), false)] {
            let Some(from) = from else { continue };
            let answer = self.sftp.ask(READ, |message| {
                message.string(handle);
                message.long(from);
                message.number(1);
            })?;
            let more = match answer.status()? {
                Some(END) => false,
                _ => answer.of(DATA).map(|_| true)?,
            };
            if there != more {
                return Ok(false);
            }
        }
        Ok(true)
    }
    /// Read from here on, up to `size` bytes, or to the end. This comes ahead of the
    /// first piece.
    pub fn choose(&mut self, from: u64, size: Option<u64>) -> Result<()> {
        let first = size.map_or(PIECE, |size| size.min(PIECE as u64) as usize);
        (self.next, self.left) = (from, size);
        match self.asked.front_mut() {
            Some((_, place, asked)) if *place == from && first > 0 => {
                *asked = first;
                self.next += first as u64;
                self.left = size.map(|size| size - first as u64);
                Ok(())
            }
            _ => self.drain(),
        }
    }
    /// Wait for what is on its way, for which no one has a use.
    fn drain(&mut self) -> Result<()> {
        while let Some((id, ..)) = self.asked.pop_front() {
            self.sftp.answer(id)?;
        }
        Ok(())
    }
    /// The next bytes, or none at the end.
    pub fn piece(&mut self) -> Result<Vec<u8>> {
        if !self.over {
            while self.asked.len() < self.ahead && self.left != Some(0) {
                let size = self
                    .left
                    .map_or(PIECE, |left| left.min(PIECE as u64) as usize);
                self.request(self.next, size, false)?;
                self.next += size as u64;
                self.left = self.left.map(|left| left - size as u64);
            }
            let Some((id, from, size)) = self.asked.pop_front() else {
                self.over = true;
                return Ok(Vec::new());
            };
            self.ahead = (self.ahead * 2).min(AHEAD);
            let answer = self.sftp.answer(id)?;
            if answer.status()? == Some(END) {
                self.over = true;
                return Ok(Vec::new());
            }
            let mut bytes = answer.of(DATA)?;
            let bytes = bytes.string()?;
            if bytes.is_empty() || bytes.len() > PIECE {
                return Err(WRONG.into());
            }
            // The first request can have been for more than what was chosen.
            let bytes = &bytes[..bytes.len().min(size)];
            if bytes.len() < size {
                // The rest of a short answer comes ahead of what follows it.
                self.request(from + bytes.len() as u64, size - bytes.len(), true)?;
            }
            return Ok(bytes.to_vec());
        }
        Ok(Vec::new())
    }
    /// Leave what is on its way, and close the file.
    pub fn close(mut self) -> Result<()> {
        self.drain()?;
        self.sftp.close(self.handle)
    }
}

/// A file on its way to the server.
pub struct Upload<'a, S> {
    sftp: &'a mut Sftp<S>,
    handle: Handle,
    next: u64,
    /// The numbers of the requests on their way.
    sent: VecDeque<u32>,
}
impl<S: Read + Write> Upload<'_, S> {
    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        for piece in bytes.chunks(PIECE) {
            if self.sent.len() >= AHEAD {
                // Half of them at once, so that few packets carry them.
                self.settle(AHEAD / 2)?;
            }
            let (handle, from) = (&self.handle.0, self.next);
            let id = self.sftp.send(WRITE, |message| {
                message.string(handle);
                message.long(from);
                message.string(piece);
            })?;
            self.sent.push_back(id);
            self.next += piece.len() as u64;
        }
        Ok(())
    }
    /// Send all of it now, as when the next bytes can take their time.
    pub fn flush(&mut self) -> Result<()> {
        Ok(self.sftp.session.flush()?)
    }
    /// Wait until no more than `most` requests are on their way.
    fn settle(&mut self, most: usize) -> Result<()> {
        while self.sent.len() > most {
            if let Some(id) = self.sent.pop_front() {
                self.sftp.answer(id)?.fine()?;
            }
        }
        Ok(())
    }
    /// Wait until the server has all of it, and close the file.
    pub fn close(mut self) -> Result<()> {
        let mut result = Ok(());
        while let Some(id) = self.sent.pop_front() {
            let one = self.sftp.answer(id)?.fine();
            result = result.and(one);
        }
        let closed = self.sftp.close(self.handle);
        result.and(closed)
    }
}

#[test]
fn attributes() {
    let all = Attributes {
        size: Some(1 << 40),
        owner: Some((1, 2)),
        mode: Some(0o100644),
        times: Some((3, 4)),
    };
    let mode = Attributes {
        mode: Some(0o40755),
        ..Attributes::default()
    };
    for one in [Attributes::default(), all, mode] {
        let mut out = Vec::new();
        one.write(&mut out);
        let mut fields = Fields(&out);
        assert_eq!(Attributes::read(&mut fields).unwrap(), one);
        assert!(fields.0.is_empty());
    }
    assert!(mode.is_dir() && !all.is_dir());
}
