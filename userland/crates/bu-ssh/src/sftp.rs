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
    ops::Range,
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
    pub(crate) const FSETSTAT: u8 = 10;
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

/// What a server can do beyond version 3, if it says so. The fields and answers are those of
/// `sftp-server/src/codec.rs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extra {
    /// Rename to a name that is taken.
    Replace,
    /// Tell about file systems.
    Space,
    Hardlink,
    /// Put an open file on the disk.
    Sync,
    /// Set attributes of a link itself.
    Setlink,
    /// Tell how much a request can have.
    Limits,
    /// Find the home folder that ~ or ~NAME stands for.
    Expand,
    /// Copy between two of its files.
    Copy,
    /// Tell the names of users and groups.
    Names,
}
impl Extra {
    /// Its name and version.
    pub fn name(self) -> (&'static str, &'static str) {
        match self {
            Self::Replace => ("posix-rename@openssh.com", "1"),
            Self::Space => ("statvfs@openssh.com", "2"),
            Self::Hardlink => ("hardlink@openssh.com", "1"),
            Self::Sync => ("fsync@openssh.com", "1"),
            Self::Setlink => ("lsetstat@openssh.com", "1"),
            Self::Limits => ("limits@openssh.com", "1"),
            Self::Expand => ("expand-path@openssh.com", "1"),
            Self::Copy => ("copy-data", "1"),
            Self::Names => ("users-groups-by-id@openssh.com", "1"),
        }
    }
}
/// The numbers that servers answer with about a file system, called as POSIX has them for
/// statvfs().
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

/// The most that a message can have.
const MOST: usize = 1 << 20;

/// The most bytes of an upload that are on their way at once, whatever `Pace` says. A server can refuse a
/// write and take those behind it, so this is also how far in front of the end of a file the gap can
/// be that a broken upload leaves. Who goes on with such a file compares that much of it.
pub const UNSURE: u64 = 4 << 20;

/// How much is on its way at once.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// What one request reads or writes, below 1 MB.
    pub piece: usize,
    /// How many requests can be on their way.
    pub ahead: usize,
}
impl Default for Pace {
    /// Each server has to take pieces of this size.
    fn default() -> Self {
        Self {
            piece: 32 << 10,
            ahead: 128,
        }
    }
}

/// What the messages go through: a session of SSH, or the pipes of a program.
pub trait Carrier {
    /// What came in and is not read, after at least `least` bytes of it are there. It has fewer
    /// only at the end.
    fn wait(&mut self, least: usize) -> super::Result<&[u8]>;
    /// So many bytes are read.
    fn done(&mut self, size: usize) -> super::Result<()>;
    /// Send bytes, or keep them for `flush` or for the next wait.
    fn write(&mut self, bytes: &[u8]) -> super::Result<()>;
    /// The same with what follows it, which can be large.
    fn write_both(&mut self, bytes: &[u8], more: &[u8]) -> super::Result<()> {
        self.write(&[bytes, more].concat())
    }
    fn flush(&mut self) -> super::Result<()>;
}
impl<S: Read + Write> Carrier for Session<S> {
    fn wait(&mut self, least: usize) -> super::Result<&[u8]> {
        self.wait(least)
    }
    fn done(&mut self, size: usize) -> super::Result<()> {
        self.done(size)
    }
    fn write(&mut self, bytes: &[u8]) -> super::Result<()> {
        self.write(bytes)
    }
    fn flush(&mut self) -> super::Result<()> {
        self.flush()
    }
}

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

pub struct Sftp<C> {
    carrier: C,
    pub pace: Pace,
    last: u32,
    /// The answers that came ahead of the one that something waits for.
    early: HashMap<u32, Answer>,
    /// The bytes of these.
    waiting: usize,
    /// The requests whose answers nothing waits for.
    left: Vec<u32>,
    /// Whether the server takes the names of a new link the other way round than the
    /// draft has them. Those of OpenSSH do: the bytes that Debian 13's sftp sent, and what
    /// its sftp-server made of them, show it (`sftp-server/src/serve.rs`).
    swapped: bool,
    /// The version of the protocol that it named.
    pub version: u32,
    extras: Vec<Extra>,
}
impl<S: Read + Write> Sftp<Session<S>> {
    pub fn new(mut session: Session<S>) -> Result<Self> {
        session.subsystem("sftp")?;
        let swapped = session.server().windows(7).any(|part| part == b"OpenSSH");
        Self::over(session, swapped)
    }
    pub fn session(&mut self) -> &mut Session<S> {
        &mut self.carrier
    }
    /// End the session.
    pub fn bye(&mut self) {
        self.carrier.bye();
    }
}
impl<C: Carrier> Sftp<C> {
    /// Begin with a server that waits for the first message. `swapped` says that it takes the
    /// names of a new link as OpenSSH does.
    pub fn over(mut carrier: C, swapped: bool) -> Result<Self> {
        let mut hello = vec![INIT];
        hello.number(3);
        let mut message = Vec::new();
        message.string(&hello);
        carrier.write(&message)?;
        let mut this = Self {
            carrier,
            pace: Pace::default(),
            last: 0,
            early: HashMap::new(),
            waiting: 0,
            left: Vec::new(),
            swapped,
            version: 0,
            extras: Vec::new(),
        };
        let reply = this.message()?;
        let mut fields = Fields(&reply[1..]);
        this.version = fields.number()?;
        if reply[0] != VERSION || this.version < 3 {
            return Err(super::Error::Wrong("no version of SFTP that is known here").into());
        }
        // The extensions come as pairs of names and what goes with them (section 4).
        while !fields.0.is_empty() {
            let pair = (fields.string()?, fields.string()?);
            let known = [
                Extra::Replace,
                Extra::Space,
                Extra::Hardlink,
                Extra::Sync,
                Extra::Setlink,
                Extra::Limits,
                Extra::Expand,
                Extra::Copy,
                Extra::Names,
            ];
            this.extras.extend(known.into_iter().filter(|extra| {
                let (name, version) = extra.name();
                pair == (name.as_bytes(), version.as_bytes())
            }));
        }
        Ok(this)
    }
    pub fn has(&self, extra: Extra) -> bool {
        self.extras.contains(&extra)
    }
    pub fn carrier(&mut self) -> &mut C {
        &mut self.carrier
    }
    /// The next message, which has at least a kind and a number.
    fn message(&mut self) -> Result<Vec<u8>> {
        let mut message = Vec::new();
        self.read(&mut message)?;
        Ok(message)
    }
    /// The same, with the memory of an earlier one.
    fn read(&mut self, message: &mut Vec<u8>) -> Result<()> {
        let start = self.carrier.wait(4)?;
        let head = start.first_chunk::<4>().ok_or(super::Error::Cut)?;
        let size = u32::from_be_bytes(*head) as usize;
        if !(5..=MOST).contains(&size) {
            return Err(super::Error::Wrong("a message of SFTP of a wrong size").into());
        }
        let there = self.carrier.wait(4 + size)?;
        message.clear();
        message.extend_from_slice(there.get(4..4 + size).ok_or(super::Error::Cut)?);
        self.carrier.done(4 + size)?;
        Ok(())
    }
    /// Send a request, and give its number.
    fn send(&mut self, kind: u8, fill: impl FnOnce(&mut Vec<u8>)) -> Result<u32> {
        self.send_with(kind, fill, &[])
    }
    /// The same, with bytes that end it.
    fn send_with(&mut self, kind: u8, fill: impl FnOnce(&mut Vec<u8>), end: &[u8]) -> Result<u32> {
        self.last = self.last.wrapping_add(1);
        let mut message = vec![0; 4];
        message.push(kind);
        message.number(self.last);
        fill(&mut message);
        let size = (message.len() + end.len()) as u32 - 4;
        message[..4].copy_from_slice(&size.to_be_bytes());
        match end {
            [] => self.carrier.write(&message)?,
            end => self.carrier.write_both(&message, end)?,
        }
        Ok(self.last)
    }
    fn answer(&mut self, id: u32) -> Result<Answer> {
        self.answer_in(id, Vec::new())
    }
    /// The same, with the memory of an earlier one.
    fn answer_in(&mut self, id: u32, mut memory: Vec<u8>) -> Result<Answer> {
        if let Some(answer) = self.early.remove(&id) {
            self.waiting -= answer.0.len();
            return Ok(answer);
        }
        loop {
            let mut message = std::mem::take(&mut memory);
            self.read(&mut message)?;
            let number = Fields(&message[1..]).number()?;
            if number == id {
                return Ok(Answer(message));
            }
            if let Some(at) = self.left.iter().position(|left| *left == number) {
                self.left.swap_remove(at);
                continue;
            }
            // No more can be early than are on their way, and none comes twice.
            self.waiting += message.len();
            let most = 2 * self.pace.ahead.max(1);
            let much = self.early.len() > most || self.waiting > most * self.pace.piece + MOST;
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
    /// Open a file to write to it, and say whether it is a new one. The question for that takes no
    /// time of its own. A server that does not answer it leaves the file one that was there.
    pub fn create(&mut self, path: &[u8], mode: Option<u32>) -> Result<(Handle, bool)> {
        let id = self.send(STAT, |message| message.string(path))?;
        let opened = self.open(path, WRITES | CREATES, mode);
        let there = self.answer(id)?.of(ATTRS).map(drop);
        Ok((opened?, matches!(there, Err(Error::Status(MISSING)))))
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
    /// Close a file that was only read, without a wait for the answer, which nobody needs.
    pub fn leave(&mut self, handle: Handle) -> Result<()> {
        let id = self.send(CLOSE, |message| message.string(&handle.0))?;
        self.left.push(id);
        Ok(())
    }
    fn ask_read(&mut self, handle: &Handle, from: u64, size: usize) -> Result<u32> {
        self.send(READ, |message| {
            message.string(&handle.0);
            message.long(from);
            message.number(size as u32);
        })
    }
    /// Read these places of an open file, each with its size, and all asked for at once. That is for no
    /// more of them, and no larger ones, than `pace` says. What comes of one is shorter only where
    /// the file ends.
    pub fn read_places(
        &mut self,
        handle: &Handle,
        places: &[(u64, usize)],
    ) -> Result<Vec<Vec<u8>>> {
        let mut asked = Vec::new();
        for (from, size) in places {
            asked.push(self.ask_read(handle, *from, *size)?);
        }
        // All of them, also when one is an error, so that none comes when something else is asked.
        let answers = asked.into_iter().map(|id| self.answer(id));
        let answers = answers.collect::<Result<Vec<_>>>()?;
        let mut pieces = Vec::new();
        for (mut answer, (from, size)) in answers.into_iter().zip(places) {
            let mut piece = Vec::new();
            while answer.status()? != Some(END) {
                let there = answer.of(DATA)?.string()?;
                if there.is_empty() || there.len() > size - piece.len() {
                    return Err(WRONG.into());
                }
                piece.extend_from_slice(there);
                if piece.len() == *size {
                    break;
                }
                let id = self.ask_read(handle, from + piece.len() as u64, size - piece.len())?;
                answer = self.answer(id)?;
            }
            pieces.push(piece);
        }
        Ok(pieces)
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
    /// The same for an open file.
    pub fn set_open(&mut self, handle: &Handle, attributes: &Attributes) -> Result<()> {
        let answer = self.ask(FSETSTAT, |message| {
            message.string(&handle.0);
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

    fn extra(&mut self, extra: Extra, fill: impl FnOnce(&mut Vec<u8>)) -> Result<Answer> {
        if !self.has(extra) {
            return Err(Error::Status(8));
        }
        self.ask(EXTENDED, |message| {
            message.string(extra.name().0.as_bytes());
            fill(message);
        })
    }
    /// The path that one with ~ or ~NAME at its start stands for.
    pub fn expand(&mut self, path: &[u8]) -> Result<Vec<u8>> {
        one(&self.extra(Extra::Expand, |message| message.string(path))?)
    }
    /// Rename, and replace what has the new name.
    pub fn replace(&mut self, from: &[u8], to: &[u8]) -> Result<()> {
        let answer = self.extra(Extra::Replace, |message| {
            message.string(from);
            message.string(to);
        });
        answer?.fine()
    }
    pub fn hard_link(&mut self, from: &[u8], to: &[u8]) -> Result<()> {
        let answer = self.extra(Extra::Hardlink, |message| {
            message.string(from);
            message.string(to);
        });
        answer?.fine()
    }
    /// Set the attributes of a link, and not of what it leads to.
    pub fn set_link(&mut self, path: &[u8], attributes: &Attributes) -> Result<()> {
        let answer = self.extra(Extra::Setlink, |message| {
            message.string(path);
            attributes.write(message);
        });
        answer?.fine()
    }
    /// Copy all of an open file into another one.
    pub fn copy(&mut self, from: &Handle, to: &Handle) -> Result<()> {
        let answer = self.extra(Extra::Copy, |message| {
            message.string(&from.0);
            message.long(0);
            message.long(0);
            message.string(&to.0);
            message.long(0);
        });
        answer?.fine()
    }
    /// The most that a message, a read, and a write can have, and the most open files. 0 is
    /// for what the server does not know.
    pub fn limits(&mut self) -> Result<[u64; 4]> {
        let answer = self.extra(Extra::Limits, |_| {})?;
        let mut fields = answer.of(EXTENDED_REPLY)?;
        let mut limits = [0; 4];
        for limit in &mut limits {
            *limit = fields.long()?;
        }
        Ok(limits)
    }
    /// The names of users and of groups, which are empty for those without one.
    pub fn names(&mut self, users: &[u32], groups: &[u32]) -> Result<[Vec<Vec<u8>>; 2]> {
        let answer = self.extra(Extra::Names, |message| {
            for ids in [users, groups] {
                message.string(
                    &ids.iter()
                        .flat_map(|id| id.to_be_bytes())
                        .collect::<Vec<_>>(),
                );
            }
        })?;
        let mut fields = answer.of(EXTENDED_REPLY)?;
        let mut lists = [Vec::new(), Vec::new()];
        for list in &mut lists {
            let mut names = Fields(fields.string()?);
            while !names.0.is_empty() {
                list.push(names.string()?.to_vec());
            }
        }
        if lists[0].len() != users.len() || lists[1].len() != groups.len() {
            return Err(WRONG.into());
        }
        Ok(lists)
    }

    /// What is known of the file system that a path is on, in the order of `SPACES`.
    pub fn space(&mut self, path: &[u8]) -> Result<Vec<u64>> {
        let answer = self.extra(Extra::Space, |message| message.string(path))?;
        let mut fields = answer.of(EXTENDED_REPLY)?;
        let numbers = SPACES.iter().map(|_| Ok(fields.long()?));
        numbers.collect()
    }

    /// Open a file, and learn what is known of it. The first bytes from here on are
    /// on their way then, so that a small file takes no longer for it.
    pub fn look(&mut self, path: &[u8], from: u64) -> Result<(Download<'_, C>, Attributes)> {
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
            early: true,
            guessed: false,
        };
        let piece = file.sftp.pace.piece;
        file.request(from, piece, false)?;
        file.next += piece as u64;
        let (known, guessed) = file.sftp.told(id, path)?;
        file.guessed = guessed;
        Ok((file, known))
    }
    /// Write a file from here on.
    pub fn upload(&mut self, handle: Handle, from: u64) -> Upload<'_, C> {
        Upload {
            sftp: self,
            handle,
            next: from,
            sent: VecDeque::new(),
            arrived: from,
            failed: None,
            trimmed: false,
            size: None,
            began: None,
        }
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
pub struct Download<'a, C> {
    sftp: &'a mut Sftp<C>,
    handle: Handle,
    /// Where the next request reads, and how much is left to ask for.
    next: u64,
    left: Option<u64>,
    /// The requests on their way: the number, the place, and the size.
    asked: VecDeque<(u32, u64, usize)>,
    /// How many can be, which grows as the answers come.
    ahead: usize,
    over: bool,
    /// Whether nothing came yet but the answer to the request of `look`.
    early: bool,
    /// Whether the size that is known of the file is that of its path, where another
    /// one can be by now.
    pub guessed: bool,
}
impl<C: Carrier> Download<'_, C> {
    fn request(&mut self, from: u64, size: usize, first: bool) -> Result<()> {
        let id = self.sftp.ask_read(&self.handle, from, size)?;
        match first {
            true => self.asked.push_front((id, from, size)),
            false => self.asked.push_back((id, from, size)),
        }
        Ok(())
    }
    pub fn pace(&self) -> Pace {
        self.sftp.pace
    }
    /// Places of the file, as with `Sftp::read_places`. What comes next stays the same.
    pub fn read_places(&mut self, places: &[(u64, usize)]) -> Result<Vec<Vec<u8>>> {
        self.sftp.read_places(&self.handle, places)
    }
    /// How long the server says the open file is now, if it says that.
    pub fn size_now(&mut self) -> Result<Option<u64>> {
        let handle = &self.handle.0;
        let answer = self.sftp.ask(FSTAT, |message| message.string(handle))?;
        match answer.of(ATTRS) {
            Ok(mut fields) => Ok(Attributes::read(&mut fields)?.size),
            Err(Error::Status(_)) => Ok(None),
            Err(error) => Err(error),
        }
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
        let first = self.size(size);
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
    /// What the next request reads, with so much left.
    fn size(&self, left: Option<u64>) -> usize {
        let piece = self.sftp.pace.piece;
        left.map_or(piece, |left| left.min(piece as u64) as usize)
    }
    /// Wait for what is on its way, for which no one has a use.
    fn drain(&mut self) -> Result<()> {
        self.early = false;
        while let Some((id, ..)) = self.asked.pop_front() {
            self.sftp.answer(id)?;
        }
        Ok(())
    }
    /// The next bytes, or none at the end.
    pub fn piece(&mut self) -> Result<Vec<u8>> {
        let mut memory = Vec::new();
        let place = self.next(&mut memory)?;
        memory.truncate(place.end);
        memory.drain(..place.start);
        Ok(memory)
    }
    /// The same as a part of `memory`, which holds the message then.
    pub fn next(&mut self, memory: &mut Vec<u8>) -> Result<Range<usize>> {
        while !self.over {
            while self.asked.len() < self.ahead && self.left != Some(0) {
                let size = self.size(self.left);
                self.request(self.next, size, false)?;
                self.next += size as u64;
                self.left = self.left.map(|left| left - size as u64);
            }
            let Some((id, from, size)) = self.asked.pop_front() else {
                self.over = true;
                return Ok(0..0);
            };
            self.ahead = (self.ahead * 2).min(self.sftp.pace.ahead);
            let answer = self.sftp.answer_in(id, std::mem::take(memory))?;
            let early = std::mem::take(&mut self.early);
            if answer.status()? == Some(END) {
                if early {
                    // That was the end before the caller looked at the target, which can be the same
                    // file, and can have something by now.
                    self.request(from, size, true)?;
                    continue;
                }
                self.over = true;
                return Ok(0..0);
            }
            let there = answer.of(DATA)?.string()?.len();
            if there == 0 || there > self.sftp.pace.piece {
                return Err(WRONG.into());
            }
            *memory = answer.0;
            // The first request can have been for more than what was chosen.
            let there = there.min(size);
            if there < size {
                // The rest of a short answer comes ahead of what follows it.
                self.request(from + there as u64, size - there, true)?;
            }
            // In front of the bytes are the kind, the number, and their size.
            return Ok(9..9 + there);
        }
        Ok(0..0)
    }
    /// Leave what is on its way, and close the file.
    pub fn close(mut self) -> Result<()> {
        self.drain()?;
        self.sftp.close(self.handle)
    }
}

/// A file on its way to the server.
pub struct Upload<'a, C> {
    sftp: &'a mut Sftp<C>,
    handle: Handle,
    next: u64,
    /// The numbers of the requests on their way, and what each is for.
    sent: VecDeque<(u32, Job)>,
    /// The end of what the server has without a gap, and of the first write that it refused.
    arrived: u64,
    failed: Option<u64>,
    trimmed: bool,
    size: Option<u64>,
    /// How long the file was before anything was written, if the server told that.
    began: Option<u64>,
}
enum Job {
    /// Write what ends here.
    Write(u64),
    Trim,
    Size,
    Began,
    Other,
}
impl<C: Carrier> Upload<'_, C> {
    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        let Pace { piece, ahead } = self.sftp.pace;
        let ahead = ahead.min(UNSURE as usize / piece).max(1);
        for piece in bytes.chunks(piece) {
            if self.sent.len() >= ahead {
                // Half of them at once, so that few packets carry them.
                self.settle(ahead / 2)?;
            }
            let (handle, from) = (&self.handle.0, self.next);
            let start = |message: &mut Vec<u8>| {
                message.string(handle);
                message.long(from);
                message.number(piece.len() as u32);
            };
            let id = self.sftp.send_with(WRITE, start, piece)?;
            self.next += piece.len() as u64;
            self.sent.push_back((id, Job::Write(self.next)));
        }
        Ok(())
    }
    /// Send all of it now, as when the next bytes can take their time.
    pub fn flush(&mut self) -> Result<()> {
        Ok(self.sftp.carrier.flush()?)
    }
    /// Wait until no more than `most` requests are on their way.
    fn settle(&mut self, most: usize) -> Result<()> {
        while self.sent.len() > most {
            self.take()?;
        }
        Ok(())
    }
    /// Take the answer to the first request on its way.
    fn take(&mut self) -> Result<()> {
        let Some((id, job)) = self.sent.pop_front() else {
            return Ok(());
        };
        let answer = self.sftp.answer(id)?;
        if let Job::Size | Job::Began = job {
            let size = match answer.of(ATTRS) {
                Ok(mut fields) => Attributes::read(&mut fields)?.size,
                Err(Error::Status(_)) => None,
                Err(error) => return Err(error),
            };
            match job {
                Job::Size => self.size = size,
                _ => self.began = size,
            }
            return Ok(());
        }
        let done = answer.fine();
        match (job, &done) {
            (Job::Write(end), Ok(())) if self.failed.is_none() => self.arrived = end,
            (Job::Write(end), Err(_)) => self.failed = self.failed.or(Some(end)),
            (Job::Trim, Ok(())) => self.trimmed = true,
            // The caller asks for this.
            (Job::Trim, Err(Error::Status(_))) => return Ok(()),
            _ => {}
        }
        done
    }
    /// Ask how long the file is before anything is written. If the copy covers all of that, what is
    /// behind the copy at its end came from another program, or the file is a device, and then
    /// `trim` leaves it alone. That holds only for a copy whose source came to its end after the
    /// answer, because the source can be the same file: see `measured`.
    pub fn measure(&mut self) -> Result<()> {
        self.ask_size(Job::Began)
    }
    /// Wait for the answer to `measure`. The answer here is whether there was one to wait for, and
    /// then the source can have more by now.
    pub fn measured(&mut self) -> Result<bool> {
        let waits = |this: &Self| this.sent.iter().any(|(_, job)| matches!(job, Job::Began));
        let waited = waits(self);
        while waits(self) {
            self.take()?;
        }
        Ok(waited)
    }
    /// What the server answered to that, if it is known.
    pub fn began(&self) -> Option<u64> {
        self.began
    }
    fn ask_size(&mut self, job: Job) -> Result<()> {
        let handle = &self.handle.0;
        let id = self.sftp.send(FSTAT, |message| message.string(handle))?;
        self.sent.push_back((id, job));
        Ok(())
    }
    /// Whether nothing older than the copy can be behind its end.
    fn covers(&self) -> bool {
        self.began.is_some_and(|size| size <= self.arrived) && self.failed.is_none()
    }
    /// Set attributes of the file.
    pub fn set(&mut self, attributes: &Attributes) -> Result<()> {
        let handle = &self.handle.0;
        let id = self.sftp.send(FSETSTAT, |message| {
            message.string(handle);
            attributes.write(message);
        })?;
        self.sent.push_back((id, Job::Other));
        Ok(())
    }
    /// Have the file end here, when there was one that can have been longer. That waits until the
    /// server has all that was written, and fails if it does not. It is only for a whole copy: what
    /// is behind an unfinished one can be the only copy of the source, or come from another program.
    pub fn trim(&mut self) -> Result<()> {
        self.settle(0)?;
        if self.covers() {
            return Ok(());
        }
        self.set(&Attributes {
            size: Some(self.next),
            ..Attributes::default()
        })?;
        if let Some((_, job)) = self.sent.back_mut() {
            *job = Job::Trim;
        }
        // Only a server that refuses this has a use for the answer, but it costs no wait.
        self.ask_size(Job::Size)
    }
    /// The end of what the server has without a gap.
    pub fn arrived(&self) -> u64 {
        self.arrived
    }
    /// Where the first write ended that the server refused, if more came behind it, which can be in
    /// the file. One that is no longer than this has no gap: a server can write a part and refuse the rest.
    pub fn gap(&self) -> Option<u64> {
        self.failed.filter(|end| *end < self.next)
    }
    /// Whether nothing of an older file is behind the copy.
    pub fn trimmed(&self) -> bool {
        self.trimmed || self.covers()
    }
    /// The size that the server told in `trim`.
    pub fn size(&self) -> Option<u64> {
        self.size
    }
    /// Have the server put it on its disk.
    pub fn sync(&mut self) -> Result<()> {
        let handle = &self.handle.0;
        let id = self.sftp.send(EXTENDED, |message| {
            message.string(Extra::Sync.name().0.as_bytes());
            message.string(handle);
        })?;
        self.sent.push_back((id, Job::Other));
        Ok(())
    }
    /// Close the file, and wait until the server has all of it.
    pub fn close(mut self) -> Result<()> {
        self.end()
    }
    /// The same for a caller who asks what became of the file. Nothing can be written after it.
    pub fn end(&mut self) -> Result<()> {
        let handle = &self.handle.0;
        let id = self.sftp.send(CLOSE, |message| message.string(handle))?;
        self.sent.push_back((id, Job::Other));
        let mut result = Ok(());
        while !self.sent.is_empty() {
            match self.take() {
                Err(error @ Error::Ssh(_)) => return Err(error),
                one => result = result.and(one),
            }
        }
        result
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
