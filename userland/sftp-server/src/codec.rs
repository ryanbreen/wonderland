//! SFTP version 3 framing and fields (draft-ietf-secsh-filexfer-02).
use std::io::{self, Read, Write};

const VERSION: u32 = 3;
pub(super) const MAX_BODY: usize = 256 * 1024;
pub(super) const MAX_READ: usize = MAX_BODY - 9;
/// What a client is told to read and write at most at once, with room for the other fields.
pub(super) const MAX_DATA: usize = MAX_BODY - 1024;

const SIZE: u32 = 1;
const UID_GID: u32 = 2;
const MODE: u32 = 4;
const TIMES: u32 = 8;
const EXTENDED_ATTRS: u32 = 0x8000_0000;

pub(super) const READ: u32 = 1;
pub(super) const WRITE: u32 = 2;
pub(super) const APPEND: u32 = 4;
pub(super) const CREATE: u32 = 8;
pub(super) const TRUNCATE: u32 = 16;
pub(super) const EXCLUSIVE: u32 = 32;

#[derive(Default)]
pub(super) struct Attrs {
    pub size: Option<u64>,
    pub owner: Option<(u32, u32)>,
    pub mode: Option<u32>,
    pub times: Option<(u32, u32)>,
}

pub(super) enum Request<'a> {
    Open(&'a [u8], u32, Attrs),
    Close(&'a [u8]),
    Read(&'a [u8], u64, u32),
    Write(&'a [u8], u64, &'a [u8]),
    Stat(&'a [u8], bool),
    Fstat(&'a [u8]),
    Setstat(&'a [u8], Attrs),
    Fsetstat(&'a [u8], Attrs),
    Opendir(&'a [u8]),
    Readdir(&'a [u8]),
    Remove(&'a [u8]),
    Mkdir(&'a [u8], Attrs),
    Rmdir(&'a [u8]),
    Realpath(&'a [u8]),
    Rename(&'a [u8], &'a [u8]),
    Readlink(&'a [u8]),
    Symlink(&'a [u8], &'a [u8]),
    More(Extension<'a>),
    Unsupported,
}

/// What version 3 does not have, under the names that clients know. The fields and the answers
/// are those that they send and understand.
pub(super) enum Extension<'a> {
    /// A rename that replaces what is there, as rename(2) does.
    Replace(&'a [u8], &'a [u8]),
    Space(&'a [u8]),
    SpaceOf(&'a [u8]),
    Hardlink(&'a [u8], &'a [u8]),
    Sync(&'a [u8]),
    /// SETSTAT for a symbolic link itself.
    Setlink(&'a [u8], Attrs),
    Limits,
    /// REALPATH for a path that can begin with ~ or ~USER.
    Expand(&'a [u8]),
    /// From a handle, an offset, and a length, to a handle and an offset.
    Copy(&'a [u8], u64, u64, &'a [u8], u64),
    Home(&'a [u8]),
    /// The names of users and of groups, whose numbers stand one after the other.
    Names(&'a [u8], &'a [u8]),
}
/// The requests as -P and -p name them, and whether each changes something. An open does with
/// the flags for it alone.
pub(super) const REQUESTS: [(&str, bool); 29] = [
    ("open", false),
    ("close", false),
    ("read", false),
    ("write", true),
    ("lstat", false),
    ("fstat", false),
    ("setstat", true),
    ("fsetstat", true),
    ("opendir", false),
    ("readdir", false),
    ("remove", true),
    ("mkdir", true),
    ("rmdir", true),
    ("realpath", false),
    ("stat", false),
    ("rename", true),
    ("readlink", false),
    ("symlink", true),
    ("posix-rename", true),
    ("statvfs", false),
    ("fstatvfs", false),
    ("hardlink", true),
    ("fsync", true),
    ("lsetstat", true),
    ("limits", false),
    ("expand-path", false),
    ("copy-data", true),
    ("home-directory", false),
    ("users-groups-by-id", false),
];
impl Request<'_> {
    /// Its name, and whether it changes something. Nothing for one that is not known.
    pub(super) fn name(&self) -> Option<(&'static str, bool)> {
        let at = match self {
            Self::Open(_, flags, _) => return Some(("open", flags & WRITE != 0)),
            Self::Close(_) => 1,
            Self::Read(..) => 2,
            Self::Write(..) => 3,
            Self::Stat(_, false) => 4,
            Self::Fstat(_) => 5,
            Self::Setstat(..) => 6,
            Self::Fsetstat(..) => 7,
            Self::Opendir(_) => 8,
            Self::Readdir(_) => 9,
            Self::Remove(_) => 10,
            Self::Mkdir(..) => 11,
            Self::Rmdir(_) => 12,
            Self::Realpath(_) => 13,
            Self::Stat(_, true) => 14,
            Self::Rename(..) => 15,
            Self::Readlink(_) => 16,
            Self::Symlink(..) => 17,
            Self::More(more) => match more {
                Extension::Replace(..) => 18,
                Extension::Space(_) => 19,
                Extension::SpaceOf(_) => 20,
                Extension::Hardlink(..) => 21,
                Extension::Sync(_) => 22,
                Extension::Setlink(..) => 23,
                Extension::Limits => 24,
                Extension::Expand(_) => 25,
                Extension::Copy(..) => 26,
                Extension::Home(_) => 27,
                Extension::Names(..) => 28,
            },
            Self::Unsupported => return None,
        };
        Some(REQUESTS[at])
    }
}
/// Their names and versions.
const EXTENSIONS: [(&str, &str); 11] = [
    ("posix-rename@openssh.com", "1"),
    ("statvfs@openssh.com", "2"),
    ("fstatvfs@openssh.com", "2"),
    ("hardlink@openssh.com", "1"),
    ("fsync@openssh.com", "1"),
    ("lsetstat@openssh.com", "1"),
    ("limits@openssh.com", "1"),
    ("expand-path@openssh.com", "1"),
    ("copy-data", "1"),
    ("home-directory", "1"),
    ("users-groups-by-id@openssh.com", "1"),
];
/// An extension by its name. None for one that is not known, and Some(None) for fields that are
/// not its own.
fn extension<'a>(name: &[u8], fields: &mut &'a [u8]) -> Option<Option<Extension<'a>>> {
    let at = EXTENSIONS
        .iter()
        .position(|(own, _)| own.as_bytes() == name)?;
    let mut read = || {
        Some(match at {
            0 => Extension::Replace(fields.path()?, fields.path()?),
            1 => Extension::Space(fields.path()?),
            2 => Extension::SpaceOf(fields.handle()?),
            3 => Extension::Hardlink(fields.path()?, fields.path()?),
            4 => Extension::Sync(fields.handle()?),
            5 => Extension::Setlink(fields.path()?, fields.attrs()?),
            6 => Extension::Limits,
            7 => Extension::Expand(fields.path()?),
            8 => {
                let from = (fields.handle()?, fields.u64()?, fields.u64()?);
                Extension::Copy(from.0, from.1, from.2, fields.handle()?, fields.u64()?)
            }
            9 => Extension::Home(fields.path()?),
            _ => Extension::Names(fields.string()?, fields.string()?),
        })
    };
    Some(read())
}

#[derive(Clone, Copy)]
pub(super) enum Status {
    Ok = 0,
    Eof = 1,
    NoSuchFile = 2,
    PermissionDenied = 3,
    Failure = 4,
    BadMessage = 5,
    Unsupported = 8,
}
impl Status {
    pub fn text(self) -> &'static str {
        match self {
            Self::Ok => "Success",
            Self::Eof => "End of file",
            Self::NoSuchFile => "No such file",
            Self::PermissionDenied => "Permission denied",
            Self::Failure => "Failure",
            Self::BadMessage => "Bad message",
            Self::Unsupported => "Operation unsupported",
        }
    }
}

pub(super) struct Name {
    pub short: Vec<u8>,
    pub long: Vec<u8>,
    pub attrs: Attrs,
}

pub(super) enum Reply {
    Status(Status),
    Handle(u64),
    Data(Vec<u8>),
    Name(Vec<Name>),
    Attrs(Attrs),
    /// The numbers, or the names, that answer an extension.
    Numbers(Vec<u64>),
    Names([Vec<Vec<u8>>; 2]),
    /// The words for an extension's failure.
    Missing(&'static str),
}

pub(super) fn read_frame(stream: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut length = [0; 4];
    match stream.read_exact(&mut length[..1]) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        result => result?,
    }
    stream.read_exact(&mut length[1..])?;
    let length = u32::from_be_bytes(length) as usize;
    if !(1..=MAX_BODY).contains(&length) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid SFTP packet length",
        ));
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body)?;
    Ok(Some(body))
}

fn write_frame(stream: &mut impl Write, mut frame: Vec<u8>) -> io::Result<()> {
    let length = frame.len() - 4;
    if length > MAX_BODY {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "SFTP reply too large",
        ));
    }
    frame[..4].copy_from_slice(&(length as u32).to_be_bytes());
    stream.write_all(&frame)?;
    stream.flush()
}

/// The version in the client's INIT.
pub(super) fn version(frame: &[u8]) -> io::Result<u32> {
    let offer = || {
        let (&1, mut fields) = frame.split_first()? else {
            return None;
        };
        let version = fields.u32()?;
        while !fields.is_empty() {
            fields.string()?;
            fields.string()?;
        }
        (version >= VERSION).then_some(version)
    };
    offer().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "expected SFTP v3 INIT"))
}
/// Answer it with the extensions that the client may use.
pub(super) fn negotiate(
    stream: &mut impl Write,
    may: impl Fn(&str, bool) -> bool,
) -> io::Result<()> {
    let mut version = vec![0, 0, 0, 0, 2];
    put_u32(&mut version, VERSION);
    for (name, value) in EXTENSIONS {
        let own = name.split('@').next();
        let request = REQUESTS.iter().find(|(known, _)| Some(*known) == own);
        if !request.is_some_and(|(known, writes)| may(known, *writes)) {
            continue;
        }
        put_string(&mut version, name.as_bytes());
        put_string(&mut version, value.as_bytes());
    }
    write_frame(stream, version)
}

pub(super) fn request_header(frame: &[u8]) -> io::Result<(u8, u32, &[u8])> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "missing SFTP request header");
    let (&kind, mut fields) = frame.split_first().ok_or_else(invalid)?;
    if kind == 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "duplicate SFTP INIT",
        ));
    }
    let id = fields.u32().ok_or_else(invalid)?;
    Ok((kind, id, fields))
}

pub(super) fn decode(kind: u8, mut fields: &[u8]) -> Option<Request<'_>> {
    let request = match kind {
        3 => {
            let path = fields.path()?;
            let flags = fields.u32()?;
            let writing = flags & WRITE != 0;
            let creating = flags & CREATE != 0;
            if flags & !0x3f != 0
                || flags & (READ | WRITE) == 0
                || (!writing && flags & (APPEND | CREATE | TRUNCATE) != 0)
                || (!creating && flags & EXCLUSIVE != 0)
            {
                return None;
            }
            Request::Open(path, flags, fields.attrs()?)
        }
        4 => Request::Close(fields.handle()?),
        5 => Request::Read(fields.handle()?, fields.u64()?, fields.u32()?),
        6 => Request::Write(fields.handle()?, fields.u64()?, fields.string()?),
        7 | 17 => Request::Stat(fields.path()?, kind == 17),
        8 => Request::Fstat(fields.handle()?),
        9 => Request::Setstat(fields.path()?, fields.attrs()?),
        10 => Request::Fsetstat(fields.handle()?, fields.attrs()?),
        11 => Request::Opendir(fields.path()?),
        12 => Request::Readdir(fields.handle()?),
        13 => Request::Remove(fields.path()?),
        14 => Request::Mkdir(fields.path()?, fields.attrs()?),
        15 => Request::Rmdir(fields.path()?),
        16 => Request::Realpath(fields.path()?),
        18 => Request::Rename(fields.path()?, fields.path()?),
        19 => Request::Readlink(fields.path()?),
        20 => Request::Symlink(fields.path()?, fields.path()?),
        200 => {
            let name = fields.string()?;
            match extension(name, &mut fields) {
                Some(request) => Request::More(request?),
                // The rest is for those who know the extension.
                None => return Some(Request::Unsupported),
            }
        }
        // VERSION and the response packet types are invalid as client requests.
        2 | 101..=105 | 201 => return None,
        _ => return Some(Request::Unsupported),
    };
    fields.is_empty().then_some(request)
}

trait Fields<'a> {
    fn u32(&mut self) -> Option<u32>;
    fn u64(&mut self) -> Option<u64>;
    fn string(&mut self) -> Option<&'a [u8]>;
    fn path(&mut self) -> Option<&'a [u8]>;
    fn handle(&mut self) -> Option<&'a [u8]>;
    fn attrs(&mut self) -> Option<Attrs>;
}

impl<'a> Fields<'a> for &'a [u8] {
    fn u32(&mut self) -> Option<u32> {
        let (bytes, tail) = self.split_first_chunk()?;
        *self = tail;
        Some(u32::from_be_bytes(*bytes))
    }

    fn u64(&mut self) -> Option<u64> {
        let (bytes, tail) = self.split_first_chunk()?;
        *self = tail;
        Some(u64::from_be_bytes(*bytes))
    }

    fn string(&mut self) -> Option<&'a [u8]> {
        let length = self.u32()? as usize;
        let (value, tail) = self.split_at_checked(length)?;
        *self = tail;
        Some(value)
    }

    fn path(&mut self) -> Option<&'a [u8]> {
        let path = self.string()?;
        // POSIX paths are NUL-terminated. Reject a byte string that would
        // designate a different path at the kernel boundary.
        (!path.contains(&0)).then_some(path)
    }

    fn handle(&mut self) -> Option<&'a [u8]> {
        let handle = self.string()?;
        (handle.len() <= 256).then_some(handle)
    }

    fn attrs(&mut self) -> Option<Attrs> {
        let flags = self.u32()?;
        if flags & !(SIZE | UID_GID | MODE | TIMES | EXTENDED_ATTRS) != 0 {
            return None;
        }
        let mut attrs = Attrs::default();
        if flags & SIZE != 0 {
            attrs.size = Some(self.u64()?);
        }
        if flags & UID_GID != 0 {
            attrs.owner = Some((self.u32()?, self.u32()?));
        }
        if flags & MODE != 0 {
            attrs.mode = Some(self.u32()?);
        }
        if flags & TIMES != 0 {
            attrs.times = Some((self.u32()?, self.u32()?));
        }
        if flags & EXTENDED_ATTRS != 0 {
            let count = self.u32()?;
            for _ in 0..count {
                self.string()?;
                self.string()?;
            }
        }
        Some(attrs)
    }
}

fn put_u32(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_be_bytes());
}

fn put_string(bytes: &mut Vec<u8>, value: &[u8]) {
    put_u32(bytes, value.len() as u32);
    bytes.extend_from_slice(value);
}

impl Attrs {
    fn encode(&self, bytes: &mut Vec<u8>) {
        let flags = (if self.size.is_some() { SIZE } else { 0 })
            | (if self.owner.is_some() { UID_GID } else { 0 })
            | (if self.mode.is_some() { MODE } else { 0 })
            | (if self.times.is_some() { TIMES } else { 0 });
        put_u32(bytes, flags);
        if let Some(size) = self.size {
            bytes.extend_from_slice(&size.to_be_bytes());
        }
        if let Some((uid, gid)) = self.owner {
            put_u32(bytes, uid);
            put_u32(bytes, gid);
        }
        if let Some(mode) = self.mode {
            put_u32(bytes, mode);
        }
        if let Some((accessed, modified)) = self.times {
            put_u32(bytes, accessed);
            put_u32(bytes, modified);
        }
    }
}

impl Reply {
    pub(super) fn send(&self, stream: &mut impl Write, id: u32) -> io::Result<()> {
        let kind = match self {
            Self::Status(_) | Self::Missing(_) => 101,
            Self::Handle(_) => 102,
            Self::Data(_) => 103,
            Self::Name(_) => 104,
            Self::Attrs(_) => 105,
            Self::Numbers(_) | Self::Names(_) => 201,
        };
        let mut body = vec![0, 0, 0, 0, kind];
        put_u32(&mut body, id);
        match self {
            Self::Status(status) => {
                put_u32(&mut body, *status as u32);
                put_string(&mut body, status.text().as_bytes());
                put_string(&mut body, b"");
            }
            Self::Missing(why) => {
                put_u32(&mut body, Status::NoSuchFile as u32);
                put_string(&mut body, why.as_bytes());
                put_string(&mut body, b"");
            }
            Self::Numbers(numbers) => {
                body.extend(numbers.iter().flat_map(|number| number.to_be_bytes()));
            }
            Self::Names(lists) => {
                for list in lists {
                    let mut names = Vec::new();
                    list.iter().for_each(|name| put_string(&mut names, name));
                    put_string(&mut body, &names);
                }
            }
            Self::Handle(handle) => put_string(&mut body, &handle.to_be_bytes()),
            Self::Data(data) => put_string(&mut body, data),
            Self::Name(names) => {
                put_u32(&mut body, names.len() as u32);
                for name in names {
                    put_string(&mut body, &name.short);
                    put_string(&mut body, &name.long);
                    name.attrs.encode(&mut body);
                }
            }
            Self::Attrs(attrs) => attrs.encode(&mut body),
        }
        write_frame(stream, body)
    }
}
