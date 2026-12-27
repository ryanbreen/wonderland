//! File operations for the SSH "sftp" subsystem.
//!
//! The caller enters the authenticated account before reading SFTP data.
//! File operations run under the worker's process credentials.

use crate::{
    codec::{
        self, Attrs, Extension, Name, Reply, Request, Status, APPEND, CREATE, EXCLUSIVE, READ,
        TRUNCATE, WRITE,
    },
    Log, Terms,
};
use bu_ssh::{config::shown, log::Level};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, File, FileTimes, Metadata, OpenOptions, ReadDir};
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{
    self as unix, DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt,
};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

const MAX_HANDLES: usize = 1000;
const READDIR_BATCH: usize = 100;

/// Serve sequential requests over the single byte stream.
pub fn serve(stream: &mut (impl Read + Write), terms: &Terms) -> io::Result<()> {
    let Some(init) = codec::read_frame(stream)? else {
        return Ok(());
    };
    let version = codec::version(&init)?;
    terms.log.at(Level::Verbose, || {
        format!("received client version {version}")
    });
    let refuses = |name: &str, writes| {
        let why = terms.refuses(name, writes);
        if let Some(why) = &why {
            terms.log.at(Level::Verbose, || why.clone());
        }
        why.is_some()
    };
    codec::negotiate(stream, |name, writes| !refuses(name, writes))?;

    let mut session = Session {
        log: &terms.log,
        owners: Owners::default(),
        handles: BTreeMap::new(),
        next_handle: 1,
    };
    while let Some(frame) = codec::read_frame(stream)? {
        let (kind, id, fields) = codec::request_header(&frame)?;
        let request = codec::decode(kind, fields);
        let name = request.as_ref().and_then(Request::name);
        let reply = match request {
            Some(_) if name.is_some_and(|(name, writes)| refuses(name, writes)) => {
                Reply::Status(Status::PermissionDenied)
            }
            Some(request) => session
                .handle(request)
                .unwrap_or_else(|error| Reply::Status(fs_status(&error))),
            None => Reply::Status(Status::BadMessage),
        };
        if let Reply::Status(status) = reply {
            if !matches!(status, Status::Ok | Status::Eof) {
                terms
                    .log
                    .at(Level::Info, || format!("sent status {}", status.text()));
            }
        }
        reply.send(stream, id)?;
    }
    for handle in session.handles.values() {
        session.tell_close("forced ", handle);
    }
    Ok(())
}

enum Handle {
    File(Opened),
    Directory(Directory),
}
/// A file, and how much went through it.
struct Opened {
    file: File,
    append: bool,
    path: PathBuf,
    read: u64,
    written: u64,
}
/// A directory that is read, and which of its own two names are still to come.
struct Directory {
    path: PathBuf,
    entries: ReadDir,
    own: std::array::IntoIter<&'static str, 2>,
}
/// The names of the users and groups that were looked up.
#[derive(Default)]
pub(crate) struct Owners(pub(crate) [BTreeMap<u32, Vec<u8>>; 2]);
impl Owners {
    /// The name of a user (0) or of a group (1), and nothing for one without a name.
    fn name(&mut self, kind: usize, id: u32) -> &[u8] {
        self.0[kind].entry(id).or_insert_with(|| {
            let name = match kind {
                0 => bu_sys::owner_name(id),
                _ => bu_sys::group_name(id),
            };
            name.map_or_else(Vec::new, |name| name.as_bytes().to_vec())
        })
    }
}

struct Session<'a> {
    log: &'a Log,
    handles: BTreeMap<u64, Handle>,
    next_handle: u64,
    owners: Owners,
}

/// A path as the log has it.
fn name(path: &Path) -> String {
    shown(path.as_os_str().as_bytes())
}

impl Session<'_> {
    fn tell(&self, line: impl FnOnce() -> String) {
        self.log.at(Level::Info, line);
    }
    fn tell_close(&self, how: &str, handle: &Handle) {
        self.tell(|| match handle {
            Handle::File(own) => format!(
                "{how}close \"{}\" bytes read {} written {}",
                name(&own.path),
                own.read,
                own.written
            ),
            Handle::Directory(own) => format!("{how}closedir \"{}\"", name(&own.path)),
        });
    }
    /// Each of the attributes that are set has a line.
    fn tell_set(&self, path: &Path, attrs: &Attrs) {
        let path = name(path);
        if let Some(size) = attrs.size {
            self.tell(|| format!("set \"{path}\" size {size}"));
        }
        if let Some(mode) = attrs.mode {
            self.tell(|| format!("set \"{path}\" mode {:04o}", mode & 0o7777));
        }
        if let Some((_, modified)) = attrs.times {
            self.tell(|| {
                let time = bu_utmp::date(&bu_utmp::zone(), modified.into(), "%Y%m%d-%H:%M:%S");
                format!("set \"{path}\" modtime {time}")
            });
        }
        if let Some((user, group)) = attrs.owner {
            self.tell(|| format!("set \"{path}\" owner {user} group {group}"));
        }
    }
    /// A line for a request with two paths.
    fn tell_two(&self, what: &str, old: &[u8], new: &[u8]) {
        self.tell(|| format!("{what} old \"{}\" new \"{}\"", shown(old), shown(new)));
    }
    /// A line for one that only looks at a path.
    fn tell_look(&self, what: &str, path: &[u8]) {
        self.log
            .at(Level::Verbose, || format!("{what} \"{}\"", shown(path)));
    }
    fn handle(&mut self, request: Request<'_>) -> io::Result<Reply> {
        match request {
            Request::Open(name, flags, attrs) => {
                self.tell(|| {
                    let kinds = [
                        (READ, "READ"),
                        (WRITE, "WRITE"),
                        (APPEND, "APPEND"),
                        (CREATE, "CREATE"),
                        (TRUNCATE, "TRUNCATE"),
                        (EXCLUSIVE, "EXCL"),
                    ];
                    let kinds = kinds.into_iter().filter(|(flag, _)| flags & flag != 0);
                    let kinds: Vec<_> = kinds.map(|(_, kind)| kind).collect();
                    let mode = attrs.mode.unwrap_or(0o666) & 0o7777;
                    let kinds = kinds.join(",");
                    format!("open \"{}\" flags {kinds} mode {mode:04o}", shown(name))
                });
                self.allocate(|| {
                    Ok(Handle::File(Opened {
                        file: open(path(name), flags, attrs)?,
                        append: flags & APPEND != 0,
                        path: path(name).to_owned(),
                        read: 0,
                        written: 0,
                    }))
                })
            }
            Request::Close(id) => {
                let handle = self
                    .handles
                    .remove(&handle_id(id)?)
                    .ok_or_else(invalid_handle)?;
                self.tell_close("", &handle);
                if let Handle::File(own) = handle {
                    bu_sys::server::close_checked(own.file)?;
                }
                Ok(Reply::Status(Status::Ok))
            }
            Request::Read(id, offset, length) => {
                let own = self.file(id)?;
                let reply = read_file(&own.file, offset, length)?;
                if let Reply::Data(data) = &reply {
                    own.read += data.len() as u64;
                }
                Ok(reply)
            }
            Request::Write(id, offset, data) => {
                let own = self.file(id)?;
                if own.append {
                    // Use the open file's O_APPEND semantics for each write.
                    own.file.write_all(data)?;
                } else {
                    check_range(offset, data.len())?;
                    own.file.write_all_at(data, offset)?;
                }
                own.written += data.len() as u64;
                Ok(Reply::Status(Status::Ok))
            }
            Request::Stat(name, follow) => {
                let what = if follow { "stat name" } else { "lstat name" };
                self.tell_look(what, name);
                let metadata = if follow {
                    fs::metadata(path(name))?
                } else {
                    fs::symlink_metadata(path(name))?
                };
                Ok(Reply::Attrs(attributes(&metadata)))
            }
            Request::Fstat(id) => Ok(Reply::Attrs(attributes(&self.file(id)?.file.metadata()?))),
            Request::Setstat(name, attrs) => {
                self.tell_set(path(name), &attrs);
                set_path_attributes(path(name), attrs)?;
                Ok(Reply::Status(Status::Ok))
            }
            Request::Fsetstat(id, attrs) => {
                let path = self.file(id)?.path.clone();
                self.tell_set(&path, &attrs);
                set_file_attributes(&self.file(id)?.file, attrs)?;
                Ok(Reply::Status(Status::Ok))
            }
            Request::Opendir(name) => {
                self.tell(|| format!("opendir \"{}\"", shown(name)));
                self.allocate(|| {
                    let path = path(name).to_owned();
                    Ok(Handle::Directory(Directory {
                        entries: fs::read_dir(&path)?,
                        path,
                        own: [".", ".."].into_iter(),
                    }))
                })
            }
            Request::Readdir(id) => {
                let Some(Handle::Directory(directory)) = self.handles.get_mut(&handle_id(id)?)
                else {
                    return Err(invalid_handle());
                };
                read_directory(directory, &mut self.owners)
            }
            Request::Remove(name) => {
                self.tell(|| format!("remove name \"{}\"", shown(name)));
                fs::remove_file(path(name))?;
                Ok(Reply::Status(Status::Ok))
            }
            Request::Mkdir(name, mut attrs) => {
                if attrs.size.is_some() {
                    return Err(ErrorKind::InvalidInput.into());
                }
                let mode = attrs.mode.take().unwrap_or(0o777) & 0o7777;
                self.tell(|| format!("mkdir name \"{}\" mode {mode:04o}", shown(name)));
                let name = path(name);
                fs::DirBuilder::new().mode(mode).create(name)?;
                set_path_attributes(name, attrs)?;
                Ok(Reply::Status(Status::Ok))
            }
            Request::Rmdir(name) => {
                self.tell(|| format!("rmdir name \"{}\"", shown(name)));
                fs::remove_dir(path(name))?;
                Ok(Reply::Status(Status::Ok))
            }
            Request::Realpath(name) => {
                self.tell_look("realpath", name);
                Ok(path_reply(&resolve(path(name))?))
            }
            Request::More(more) => self.more(more),
            Request::Rename(old, new) => {
                self.tell_two("rename", old, new);
                bu_sys::server::rename_exclusive(path(old), path(new))?;
                Ok(Reply::Status(Status::Ok))
            }
            Request::Readlink(name) => {
                self.tell_look("readlink", name);
                Ok(path_reply(&fs::read_link(path(name))?))
            }
            // The draft has the link first. OpenSSH has the target first. We found that with
            // Debian 13's sftp and sftp-server (10.0p1), run as black boxes: for `ln -s TARGET
            // NAME`, sftp sent 20, the request's number, and the strings `TARGET` and
            // `/work/d/NAME`, and sftp-server made a link `second` to `first` for a request
            // with the strings `first` and `second`. Clients go by the name of the server,
            // which begins like theirs here.
            Request::Symlink(target, link) => {
                self.tell_two("symlink", target, link);
                unix::symlink(OsStr::from_bytes(target), path(link))?;
                Ok(Reply::Status(Status::Ok))
            }
            Request::Unsupported => Ok(Reply::Status(Status::Unsupported)),
        }
    }

    fn more(&mut self, request: Extension<'_>) -> io::Result<Reply> {
        match request {
            Extension::Replace(old, new) => {
                self.tell_two("posix-rename", old, new);
                fs::rename(path(old), path(new))?;
            }
            Extension::Space(name) => {
                self.tell(|| format!("statvfs \"{}\"", shown(name)));
                return Ok(space(&bu_sys::statfs(path(name))?));
            }
            Extension::SpaceOf(id) => {
                return Ok(space(&bu_sys::fstatfs(self.file(id)?.file.as_fd())?));
            }
            Extension::Hardlink(old, new) => {
                self.tell_two("hardlink", old, new);
                fs::hard_link(path(old), path(new))?;
            }
            Extension::Sync(id) => {
                let own = self.file(id)?;
                let (path, done) = (name(&own.path), own.file.sync_all());
                self.tell(|| format!("fsync \"{path}\""));
                done?;
            }
            Extension::Setlink(name, attrs) => {
                self.tell_set(path(name), &attrs);
                set_link_attributes(path(name), &attrs)?;
            }
            Extension::Limits => {
                let limits = [
                    codec::MAX_BODY,
                    codec::MAX_DATA,
                    codec::MAX_DATA,
                    MAX_HANDLES,
                ];
                return Ok(Reply::Numbers(limits.map(|n| n as u64).to_vec()));
            }
            Extension::Expand(name) => {
                let Some(path) = expand(name) else {
                    return Ok(Reply::Missing("no such user"));
                };
                let path = resolve(&path)?;
                self.tell_look("expand", path.as_os_str().as_bytes());
                return Ok(path_reply(&path));
            }
            Extension::Copy(from, offset, length, to, start) => {
                let source = self.file(from)?.file.try_clone()?;
                let to = self.file(to)?;
                let done = copy(&source, offset, length, &to.file, start, to.append)?;
                to.written += done;
                self.file(from)?.read += done;
            }
            Extension::Home(name) => {
                let own = match name {
                    b"" => bu_sys::owner_name(bu_sys::user_ids().0),
                    name => Some(OsStr::from_bytes(name).into()),
                };
                let home = own.and_then(|name| home(name.as_bytes()));
                if let Some(home) = &home {
                    self.tell_look("home-directory", home.as_os_str().as_bytes());
                }
                return home
                    .map(|home| path_reply(&home))
                    .ok_or_else(|| ErrorKind::Other.into());
            }
            Extension::Names(users, groups) => {
                self.log.at(Level::Verbose, || {
                    let (users, groups) = (users.len() / 4, groups.len() / 4);
                    format!("users-groups-by-id: {users} users, {groups} groups")
                });
                let mut names = |kind, list: &[u8]| {
                    let ids = list.as_chunks().0.iter().map(|id| u32::from_be_bytes(*id));
                    ids.map(|id| self.owners.name(kind, id).to_vec()).collect()
                };
                return Ok(Reply::Names([names(0, users), names(1, groups)]));
            }
        }
        Ok(Reply::Status(Status::Ok))
    }

    fn allocate(&mut self, open: impl FnOnce() -> io::Result<Handle>) -> io::Result<Reply> {
        if self.handles.len() == MAX_HANDLES {
            return Ok(Reply::Status(Status::Failure));
        }
        let id = self.next_handle;
        let next = id.checked_add(1).ok_or_else(invalid_handle)?;
        self.handles.insert(id, open()?);
        self.next_handle = next;
        Ok(Reply::Handle(id))
    }

    fn file(&mut self, id: &[u8]) -> io::Result<&mut Opened> {
        match self.handles.get_mut(&handle_id(id)?) {
            Some(Handle::File(own)) => Ok(own),
            _ => Err(invalid_handle()),
        }
    }
}

fn path(bytes: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(if bytes.is_empty() {
        b"."
    } else {
        bytes
    }))
}

/// The absolute path without links. The last part need not be there.
fn resolve(path: &Path) -> io::Result<PathBuf> {
    match (fs::canonicalize(path), path.parent(), path.file_name()) {
        (Err(error), Some(parent), Some(name)) if error.kind() == ErrorKind::NotFound => {
            let parent = match parent.as_os_str().is_empty() {
                true => Path::new("."),
                false => parent,
            };
            Ok(fs::canonicalize(parent)?.join(name))
        }
        (resolved, ..) => resolved,
    }
}
fn home(user: &[u8]) -> Option<PathBuf> {
    let account = bu_sys::accounts::user(user)?;
    Some(path(&account.home).to_owned())
}
/// A path that can begin with a home directory. The user's own is where this program started.
fn expand(name: &[u8]) -> Option<PathBuf> {
    let Some(rest) = name.strip_prefix(b"~") else {
        return Some(path(name).to_owned());
    };
    let (user, rest) = rest.split_at(rest.iter().position(|b| *b == b'/').unwrap_or(rest.len()));
    let home = match user {
        b"" => PathBuf::from("."),
        user => home(user)?,
    };
    let rest = &rest[rest.iter().take_while(|b| **b == b'/').count()..];
    Some(home.join(OsStr::from_bytes(rest)))
}
/// The fields of statvfs(3).
fn space(status: &bu_sys::FsStatus) -> Reply {
    let number = |n: i64| u64::try_from(n).unwrap_or(0);
    let size = match number(status.f_frsize) {
        0 => number(status.f_bsize),
        size => size,
    };
    let [low, high] = status.f_fsid.map(|half| u64::from(half as u32));
    let flags = number(status.f_flags);
    Reply::Numbers(vec![
        number(status.f_bsize),
        size,
        status.f_blocks,
        status.f_bfree,
        status.f_bavail,
        status.f_files,
        status.f_ffree,
        status.f_ffree,
        low | high << 32,
        // Read-only, and without set-user-ID bits.
        flags & 3,
        number(status.f_namelen),
    ])
}
/// Copy a part of one file, or all that follows with a length of 0, into another one.
fn copy(from: &File, at: u64, length: u64, to: &File, start: u64, append: bool) -> io::Result<u64> {
    let facts = |file: &File| file.metadata().map(|m| (m.dev(), m.ino()));
    if facts(from)? == facts(to)? {
        return Err(ErrorKind::Other.into());
    }
    let mut buffer = vec![0; codec::MAX_BODY];
    let mut done = 0;
    while length == 0 || done < length {
        let most = match length {
            0 => buffer.len(),
            length => buffer
                .len()
                .min(usize::try_from(length - done).unwrap_or(usize::MAX)),
        };
        let overflow = || io::Error::from(ErrorKind::InvalidInput);
        let size = match from.read_at(
            &mut buffer[..most],
            at.checked_add(done).ok_or_else(overflow)?,
        ) {
            Ok(0) if length == 0 => break,
            // The client asked for more than there is.
            Ok(0) => return Err(ErrorKind::Other.into()),
            Ok(size) => size,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        match append {
            true => (&*to).write_all(&buffer[..size])?,
            false => to.write_all_at(
                &buffer[..size],
                start.checked_add(done).ok_or_else(overflow)?,
            )?,
        }
        done += size as u64;
    }
    Ok(done)
}

fn path_reply(path: &Path) -> Reply {
    let bytes = path.as_os_str().as_bytes();
    Reply::Name(vec![Name {
        short: bytes.to_vec(),
        long: bytes.to_vec(),
        attrs: Attrs::default(),
    }])
}

fn handle_id(bytes: &[u8]) -> io::Result<u64> {
    bytes
        .try_into()
        .map(u64::from_be_bytes)
        .map_err(|_| invalid_handle())
}

fn invalid_handle() -> io::Error {
    io::Error::other("invalid SFTP handle")
}

fn fs_status(error: &io::Error) -> Status {
    match error.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory => Status::NoSuchFile,
        ErrorKind::PermissionDenied => Status::PermissionDenied,
        ErrorKind::InvalidInput | ErrorKind::InvalidFilename => Status::BadMessage,
        ErrorKind::Unsupported => Status::Unsupported,
        _ => Status::Failure,
    }
}

fn open(path: &Path, flags: u32, mut attrs: Attrs) -> io::Result<File> {
    let append = flags & APPEND != 0;
    let truncate = flags & TRUNCATE != 0;
    let mut options = OpenOptions::new();
    options
        .read(flags & READ != 0)
        .write(flags & WRITE != 0)
        .append(append);
    // A client opening a named pipe must not block the connection during open,
    // and opening a terminal must not acquire it as a controlling terminal.
    let flags_of_open = bu_sys::OpenFlags::NONBLOCK as i32 | bu_sys::terminal::O_NOCTTY;
    options.custom_flags(flags_of_open);

    let mode = attrs.mode.take().unwrap_or(0o666) & 0o7777;
    if flags & CREATE != 0 {
        let mut create = options.clone();
        create.create_new(true).mode(mode);
        match create.open(path) {
            Ok(file) => {
                set_file_attributes(&file, attrs)?;
                return Ok(file);
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists && flags & EXCLUSIVE == 0 => {}
            Err(error) => return Err(error),
        }
    }
    // A symbolic link can lead to a file that is not there yet.
    let creates = flags & (CREATE | EXCLUSIVE) == CREATE;
    let file = options
        .create(creates)
        .mode(mode)
        .truncate(truncate && !append)
        .open(path)?;
    // OpenOptions rejects append and truncate together. Truncate the opened
    // inode before returning its handle and keep O_APPEND for later writes.
    if append && truncate && file.metadata()?.is_file() {
        file.set_len(0)?;
    }
    Ok(file)
}

fn offset(value: u64) -> io::Result<i64> {
    i64::try_from(value).map_err(|_| ErrorKind::InvalidInput.into())
}

fn check_range(start: u64, length: usize) -> io::Result<()> {
    let end = start
        .checked_add(length as u64)
        .ok_or(ErrorKind::InvalidInput)?;
    offset(end)?;
    Ok(())
}

fn read_file(file: &File, start: u64, length: u32) -> io::Result<Reply> {
    let length = (length as usize).min(codec::MAX_READ);
    check_range(start, length)?;
    let mut data = vec![0; length];
    let mut filled = 0;
    while filled < length {
        match file.read_at(&mut data[filled..], start + filled as u64) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    if filled == 0 && length != 0 {
        return Ok(Reply::Status(Status::Eof));
    }
    data.truncate(filled);
    Ok(Reply::Data(data))
}

fn attributes(metadata: &Metadata) -> Attrs {
    let times = u32::try_from(metadata.atime())
        .ok()
        .zip(u32::try_from(metadata.mtime()).ok());
    Attrs {
        size: Some(metadata.size()),
        owner: Some((metadata.uid(), metadata.gid())),
        mode: Some(metadata.mode()),
        times,
    }
}

fn set_file_attributes(file: &File, attrs: Attrs) -> io::Result<()> {
    if let Some(size) = attrs.size {
        offset(size)?;
        file.set_len(size)?;
    }
    if let Some((uid, gid)) = attrs.owner {
        unix::fchown(file, Some(uid), Some(gid))?;
    }
    if let Some(mode) = attrs.mode {
        file.set_permissions(fs::Permissions::from_mode(mode & 0o7777))?;
    }
    if let Some((accessed, modified)) = attrs.times {
        file.set_times(
            FileTimes::new()
                .set_accessed(UNIX_EPOCH + Duration::from_secs(accessed.into()))
                .set_modified(UNIX_EPOCH + Duration::from_secs(modified.into())),
        )?;
    }
    Ok(())
}

fn set_path_attributes(path: &Path, attrs: Attrs) -> io::Result<()> {
    fs::metadata(path)?;
    if let Some(size) = attrs.size {
        offset(size)?;
        bu_sys::server::truncate_path(path, size)?;
    }
    if let Some((uid, gid)) = attrs.owner {
        unix::chown(path, Some(uid), Some(gid))?;
    }
    if let Some(mode) = attrs.mode {
        fs::set_permissions(path, fs::Permissions::from_mode(mode & 0o7777))?;
    }
    if let Some((accessed, modified)) = attrs.times {
        bu_sys::server::set_path_times(path, accessed.into(), modified.into())?;
    }
    Ok(())
}

fn set_link_attributes(path: &Path, attrs: &Attrs) -> io::Result<()> {
    if attrs.size.is_some() {
        return Err(ErrorKind::InvalidInput.into());
    }
    if attrs.mode.is_some() {
        // The mode of a link means nothing, and cannot be set.
        return Err(ErrorKind::Other.into());
    }
    if let Some((accessed, modified)) = attrs.times {
        bu_sys::set_file_times(path, (accessed.into(), 0), (modified.into(), 0), true)?;
    }
    if let Some((uid, gid)) = attrs.owner {
        unix::lchown(path, Some(uid), Some(gid))?;
    }
    Ok(())
}

fn read_directory(directory: &mut Directory, owners: &mut Owners) -> io::Result<Reply> {
    let mut names = Vec::new();
    let zone = bu_utmp::zone();
    let now = bu_utmp::now();
    let mut add = |name: &[u8], metadata: &Metadata| {
        names.push(Name {
            short: name.to_vec(),
            long: long_name(name, metadata, owners, &zone, now),
            attrs: attributes(metadata),
        });
        names.len() < READDIR_BATCH
    };
    for name in &mut directory.own {
        if let Ok(metadata) = fs::symlink_metadata(directory.path.join(name)) {
            add(name.as_bytes(), &metadata);
        }
    }
    for entry in &mut directory.entries {
        let entry = entry?;
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if !add(entry.file_name().as_bytes(), &metadata) {
            break;
        }
    }
    if names.is_empty() {
        Ok(Reply::Status(Status::Eof))
    } else {
        Ok(Reply::Name(names))
    }
}

/// The ls -l style line for READDIR, ending in the name's own bytes. The
/// line is only for display, and clients print it as it comes, so control
/// bytes show as ? (as ls shows them on a terminal): a name cannot send
/// escape sequences to the terminal of whoever lists its directory. The
/// reply's file name field keeps the name's bytes unchanged.
pub(crate) fn long_name(
    name: &[u8],
    metadata: &Metadata,
    owners: &mut Owners,
    zone: &bu_time::Zone,
    now: i64,
) -> Vec<u8> {
    let mode = metadata.mode();
    let mut permissions = String::from(match mode & 0o170000 {
        0o040000 => "d",
        0o120000 => "l",
        0o020000 => "c",
        0o060000 => "b",
        0o010000 => "p",
        0o140000 => "s",
        _ => "-",
    });
    for (shift, special, label) in [(6, 0o4000, 's'), (3, 0o2000, 's'), (0, 0o1000, 't')] {
        permissions.push(if mode & (4 << shift) != 0 { 'r' } else { '-' });
        permissions.push(if mode & (2 << shift) != 0 { 'w' } else { '-' });
        let executable = mode & (1 << shift) != 0;
        permissions.push(match (mode & special != 0, executable) {
            (true, true) => label,
            (true, false) => label.to_ascii_uppercase(),
            (false, true) => 'x',
            (false, false) => '-',
        });
    }
    let mut owner = |kind, id: u32| match owners.name(kind, id) {
        b"" => id.to_string(),
        name => String::from_utf8_lossy(name).into_owned(),
    };
    // As ls -l has it: the time of day for the last half year, and else the year.
    let time = metadata.mtime();
    let recent = (0..15_778_476).contains(&(now - time));
    let date = if recent { "%b %e %H:%M" } else { "%b %e  %Y" };
    let mut line = format!(
        "{permissions} {:>4} {:<8} {:<8} {:>8} {} ",
        metadata.nlink(),
        owner(0, metadata.uid()),
        owner(1, metadata.gid()),
        metadata.size(),
        bu_utmp::date(zone, time, date),
    )
    .into_bytes();
    // Control characters in valid UTF-8 (C0, DEL, and C1) show as ?, and so
    // do stray bytes 0x80-0x9f, which an 8-bit terminal reads as C1 controls.
    // Other bytes pass through as they are.
    for chunk in name.utf8_chunks() {
        for c in chunk.valid().chars() {
            if c.is_control() {
                line.push(b'?');
            } else {
                line.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            }
        }
        line.extend(chunk.invalid().iter().map(|&byte| {
            if (0x80..0xa0).contains(&byte) {
                b'?'
            } else {
                byte
            }
        }));
    }
    line
}
