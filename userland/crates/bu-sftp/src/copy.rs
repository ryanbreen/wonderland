//! Copy files and folders from a server, to it, and from one to another.
//!
//! No target is emptied when it is opened, because it can be the source by another name, and
//! nothing tells that for sure. The copy goes over what is there, and the target gets its
//! length at the end, once all of the copy is in it. Where the copy covers all that the target had,
//! its end stays as it is: what is there then came from another program in the meantime.
//!
//! A copy that breaks off, for whatever reason, never makes a file shorter, not even a new one. What it
//! did not reach can be the only copy of the source, or something that another program adds at that
//! moment. Sizes do not tell: another program can change them between two looks, and between a look
//! and the cut. So a file that can be a mix, or have a gap, stays so, and that is told.
//!
//! A whole copy has nothing else in it, as with cp. What another program adds to a longer target while the
//! copy runs is lost with the old end, because to keep it would keep the old end too.
//!
//! So what a broken copy leaves can be a mix of two files, and its size does not tell. A copy that is to go on
//! compares it with the source first, and begins anew where they differ, or where that cannot be told. Each
//! of the two is one open file from there to the end, and only what that says of its size counts: a name can
//! lead to another file at any moment. The sizes are asked for once more before anything is written. A source
//! can still end before its size, as the files of /sys do, so a target that differs is written only when the
//! source has a byte where the last one of the target is.
//!
//! What another program writes to the source in the meantime, without a new size, can be in one part of the copy
//! and not in another. That is so for any copy, also for one that begins at the start.
use crate::{did, local, meter::Meter, paths, say, shown, stop, tells, why, Lost, Result, Server};
use bu_diag::file_error;
use bu_ssh::sftp::{
    Attributes, Download, Error, Extra, Handle, Upload, CREATES, MISSING, NEW, READS, UNSURE,
    WRITES,
};
use std::{
    fs::{self, DirBuilder, File, FileTimes, OpenOptions, Permissions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::Path,
    time::{Duration, UNIX_EPOCH},
};

/// How files are copied.
#[derive(Clone, Copy, Default)]
pub struct How {
    pub recurses: bool,
    /// Keep the times and the rights.
    pub keeps: bool,
    /// Go on where an earlier copy broke off.
    pub resumes: bool,
    /// Have the copy on the disk at the end.
    pub syncs: bool,
    /// Go through symbolic links in a folder. Without this they are left out.
    pub follows: bool,
}
/// The most folders within one another. A link can lead back to where it is.
const DEEP: usize = 64;
/// The rights that a copy can have. A program that runs with the rights of its owner is not one
/// once someone else owns the copy.
pub const RIGHTS: u32 = 0o777;
/// Those of a folder. In one that everybody can write to, nobody removes the files of others.
pub const FOLDER: u32 = 0o1777;
/// What this program needs in a folder that it fills.
pub const OWN: u32 = 0o700;

type Halves<'a> = (Download<'a, crate::pipe::Pipe>, Attributes);

fn is_file(known: &Attributes) -> bool {
    known.mode.is_none_or(|mode| mode & 0o170000 == 0o100000)
}
fn time(seconds: u32) -> std::time::SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds.into())
}
fn times(known: &Attributes) -> Option<FileTimes> {
    let (accessed, modified) = known.times?;
    let times = FileTimes::new().set_accessed(time(accessed));
    Some(times.set_modified(time(modified)))
}
/// What the server is to know of a file of this computer.
pub fn kept(status: &fs::Metadata) -> Attributes {
    let time = |time: i64| u32::try_from(time.max(0)).unwrap_or(u32::MAX);
    let rights = if status.is_dir() { FOLDER } else { RIGHTS };
    Attributes {
        mode: Some(status.mode() & rights),
        times: Some((time(status.atime()), time(status.mtime()))),
        ..Attributes::default()
    }
}
/// The rights of a new folder without those that were there only until its files were, if there are
/// such. umask has taken its part of `now` already.
pub fn less(now: u32, wanted: u32) -> Option<u32> {
    let added = OWN & !wanted;
    (added != 0).then_some(now & 0o7777 & !added)
}
/// What is compared of a file that a copy is to go on with, before that: its last `UNSURE` bytes, and so
/// many places of this size that are spread over the rest. An older file that a broken copy left is behind
/// the new part, so the end is the best place to find it, unless old and new end alike. A gap where a
/// server refused a write is there too.
const SPOT: u64 = 4 << 10;
const SPOTS: u64 = 15;
/// These places in a file of this size, as requests of no more than `piece` bytes, and the last one of the
/// file first.
fn places(size: u64, piece: usize) -> Vec<(u64, usize)> {
    let tail = size.saturating_sub(UNSURE);
    let mut parts = Vec::new();
    match tail <= SPOTS * SPOT {
        true => parts.push((0, tail)),
        false => parts.extend((0..SPOTS).map(|at| (tail / SPOTS * at, tail / SPOTS * at + SPOT))),
    }
    parts.push((tail, size));
    let requests = |(from, to): (u64, u64)| {
        (from..to)
            .step_by(piece)
            .map(move |at| (at, (to - at).min(piece as u64) as usize))
    };
    let mut places: Vec<_> = parts.into_iter().flat_map(requests).collect();
    places.reverse();
    places
}
/// What was tried, or why it did not work.
type Tried<T> = std::result::Result<T, String>;
/// What a target that is there was opened for, and why not for more.
enum Can {
    Both,
    Read(String),
    Write(String),
}
/// Open a target that is there once for all of a copy. A file that is whole already can be read-only, and
/// one that cannot be compared can still be written. `open` is told whether to read and to write.
fn target<T>(mut open: impl FnMut(bool, bool) -> Result<Tried<T>>) -> Result<Tried<(T, Can)>> {
    let first = match open(true, true)? {
        Ok(file) => return Ok(Ok((file, Can::Both))),
        Err(why) => why,
    };
    if let Ok(file) = open(true, false)? {
        return Ok(Ok((file, Can::Read(first))));
    }
    Ok(match open(false, true)? {
        Ok(file) => Ok((file, Can::Write(first))),
        Err(_) => Err(first),
    })
}
/// What becomes of a target that is there.
enum Next {
    /// The copy begins at this place. The rest is what the server says of its file.
    From(u64, Attributes),
    /// Nothing is copied, and this is whether the target is a whole copy.
    Stay(bool),
}
/// Say that a target stays as it is, because it is longer than its source.
fn longer(own: &Path, puts: bool) {
    let own = local(own);
    say(&match puts {
        true => format!("resume \"{own}\": destination file same size or larger"),
        false => {
            format!("Unable to resume download of \"{own}\": local file is larger than remote")
        }
    });
}
/// What is said of a file that has another size than when it was compared, or than none.
const CHANGED: &str = "changed before the copy could go on, so nothing is copied";
/// What comes after the last byte of a file at a server.
struct Last {
    /// Whether the file was not there before. Then nothing can be behind the copy.
    new: bool,
    kept: Option<Attributes>,
    syncs: bool,
}
impl Last {
    fn seal(&self, upload: &mut Upload<'_, crate::pipe::Pipe>) -> bu_ssh::sftp::Result<()> {
        // The size comes first, because to set it changes the time.
        if !self.new {
            upload.trim()?;
        }
        if let Some(kept) = &self.kept {
            upload.set(kept)?;
        }
        if self.syncs {
            upload.sync()?;
        }
        Ok(())
    }
}
/// What became of a file at a server.
struct End {
    fine: bool,
    /// Where the copy ends, and the most that the file can have without something else in it.
    arrived: u64,
    most: u64,
    /// Whether something else can be behind that, and the size of the file, if the server told it.
    open: bool,
    size: Option<u64>,
}
/// The result of the server's side, when this side can have failed too: the server's answers are
/// waited for in both cases.
fn both(own: bool, done: bu_ssh::sftp::Result<()>, what: impl FnOnce() -> String) -> Result<bool> {
    match done {
        // One reason is enough.
        Err(Error::Status(_)) if !own => Ok(false),
        done => Ok(did(done, what)?.is_some() && own),
    }
}

pub struct Copy<'a> {
    pub how: How,
    pub meter: &'a mut Meter,
}
/// Why there is no folder: the server's own word for a file in its place is only "Failure".
fn unmade(server: &mut Server, path: &[u8], why: &str) -> Result<String> {
    let name = shown(path);
    Ok(match paths::known(server, path, true)? {
        Some(_) => format!("\"{name}\" exists but is not a directory"),
        None => format!("remote mkdir \"{name}\": {why}"),
    })
}
impl Copy<'_> {
    /// Open a file of a server and learn what is known of it.
    fn look<'s>(&self, server: &'s mut Server, path: &[u8]) -> Result<Option<Halves<'s>>> {
        let what = || format!("remote open \"{}\"", shown(path));
        let Some((file, known)) = did(server.look(path, 0), what)? else {
            return Ok(None);
        };
        if !is_file(&known) {
            say(&format!("download \"{}\": not a regular file", shown(path)));
            did(file.close(), || "close remote".to_owned())?;
            return Ok(None);
        }
        Ok(Some((file, known)))
    }

    /// Whether the first `size` bytes of two files are the same in the `places` of them, or why that
    /// cannot be told.
    fn compare(
        &mut self,
        server: &mut Server,
        handle: &Handle,
        own: &File,
        size: u64,
    ) -> Result<Tried<bool>> {
        let pace = server.pace;
        let mut buffer = Vec::new();
        for some in places(size, pace.piece).chunks(pace.ahead) {
            if stop::interrupted() {
                break;
            }
            let pieces = match server.read_places(handle, some) {
                Ok(pieces) => pieces,
                Err(error) => return Ok(Err(why(error)?.to_owned())),
            };
            self.meter.add(pieces.iter().map(Vec::len).sum());
            for (piece, (from, size)) in pieces.iter().zip(some) {
                buffer.resize(*size, 0);
                match own.read_exact_at(&mut buffer, *from) {
                    Ok(()) if *piece == buffer => {}
                    Err(error) if error.kind() != io::ErrorKind::UnexpectedEof => {
                        return Ok(Err(file_error(&error).to_string()));
                    }
                    _ => return Ok(Ok(false)),
                }
            }
        }
        Ok(Ok(true))
    }
    /// Whether the source has a byte at this place, or why that cannot be told.
    fn reaches(
        server: &mut Server,
        handle: &Handle,
        own: &File,
        at: u64,
        puts: bool,
    ) -> Result<Tried<bool>> {
        if !puts {
            return Ok(match server.read_places(handle, &[(at, 1)]) {
                Ok(pieces) => Ok(pieces.iter().any(|piece| !piece.is_empty())),
                Err(error) => Err(why(error)?.to_owned()),
            });
        }
        Ok(match own.read_exact_at(&mut [0], at) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
            Err(error) => Err(file_error(&error).to_string()),
        })
    }
    /// Compare a target that is there with its source, in the open files of both, and say what comes next,
    /// but for the interrupt key and for a copy that goes on. `own` is the file of this computer.
    fn begin(
        &mut self,
        server: &mut Server,
        (path, handle): (&[u8], &Handle),
        (to, own): (&Path, &File),
        can: &Can,
        puts: bool,
    ) -> Result<Next> {
        let far = format!("\"{}\" at the server", shown(path));
        let near = format!("\"{}\"", local(to));
        let (target, source) = if puts { (far, near) } else { (near, far) };
        // Of the target and the source.
        let sizes = |server: &mut Server| -> Result<_> {
            let (known, guessed) = server.known(handle, path)?;
            let far = known.size.filter(|_| !guessed);
            let near = own.metadata().ok().map(|own| own.len());
            let sizes = if puts { (far, near) } else { (near, far) };
            Ok((sizes, known))
        };
        let (before, known) = sizes(server)?;
        let (Some(size), Some(whole)) = before else {
            say(&format!(
                "cannot go on with {target}: the server tells no size of an open file, so copy all of it without -a"
            ));
            return Ok(Next::Stay(false));
        };
        // What is no file, such as a device, has no beginning.
        let size = match is_file(&known) {
            true => size,
            false if puts => 0,
            false => {
                say(&format!("download \"{}\": not a regular file", shown(path)));
                return Ok(Next::Stay(false));
            }
        };
        if size > whole {
            longer(to, puts);
            return Ok(Next::Stay(false));
        }
        let found = match can {
            Can::Write(why) => Err(why.clone()),
            _ => self.compare(server, handle, own, size)?,
        };
        // Where both are the same, the source was read up to there.
        let reaches = match size.checked_sub(1) {
            Some(last) if found != Ok(true) => Self::reaches(server, handle, own, last, puts)?,
            _ => Ok(true),
        };
        let (now, known) = sizes(server)?;
        if stop::interrupted() {
            return Ok(Next::Stay(false));
        }
        if now != before {
            let what = if now.0 != before.0 { target } else { source };
            say(&format!("{what} {CHANGED}"));
            return Ok(Next::Stay(false));
        }
        match reaches {
            Ok(true) => {}
            Ok(false) => {
                longer(to, puts);
                return Ok(Next::Stay(false));
            }
            Err(why) => {
                say(&format!("cannot read {source}: {why}"));
                return Ok(Next::Stay(false));
            }
        }
        if found == Ok(true) && size == whole && size > 0 {
            if puts {
                longer(to, true);
            } else if tells() {
                print(&format!("File {target} was not modified"));
            }
            return Ok(Next::Stay(true));
        }
        if let Can::Read(why) = can {
            say(&format!("cannot write to {target}: {why}"));
            return Ok(Next::Stay(false));
        }
        let from = match found {
            Ok(true) => size,
            Ok(false) => {
                say(&format!(
                    "{target} differs from {source}: copying all of it"
                ));
                0
            }
            // To take it for the first part of the source would call any file a whole copy.
            Err(why) => {
                say(&format!(
                    "cannot compare {target} with {source} ({why}): copying all of it"
                ));
                0
            }
        };
        Ok(Next::From(from, known))
    }

    /// Copy one file from a server. False says that it failed, and that this has been told.
    /// `known` is what a list of the folder says of it.
    pub fn get(
        &mut self,
        server: &mut Server,
        path: &[u8],
        to: &Path,
        known: Option<Attributes>,
    ) -> Result<bool> {
        // To open another kind of file could make the server wait for ever.
        let known = match known {
            Some(known) => known,
            None => match did(server.stat(path, true), || {
                format!("stat remote \"{}\"", shown(path))
            })? {
                Some(known) => known,
                None => return Ok(false),
            },
        };
        if !is_file(&known) {
            say(&format!("download \"{}\": not a regular file", shown(path)));
            return Ok(false);
        }
        let there = self.how.resumes && fs::metadata(to).is_ok_and(|there| there.is_file());
        let (mut file, known, from, there) = if there {
            let opened = target(|reads, writes| {
                let own = OpenOptions::new().read(reads).write(writes).open(to);
                Ok(own.map_err(|error| file_error(&error).to_string()))
            })?;
            let (own, can) = match opened {
                Ok(opened) => opened,
                Err(why) => {
                    say(&format!("open local \"{}\": {why}", local(to)));
                    return Ok(false);
                }
            };
            let opened = server.open(path, READS, None);
            let what = || format!("remote open \"{}\"", shown(path));
            let Some(handle) = did(opened, what)? else {
                return Ok(false);
            };
            match self.begin(server, (path, &handle), (to, &own), &can, false)? {
                Next::From(from, known) => (server.download(handle, from), known, from, Some(own)),
                Next::Stay(fine) => {
                    server.leave(handle)?;
                    return Ok(fine);
                }
            }
        } else {
            let Some((file, known)) = self.look(server, path)? else {
                return Ok(false);
            };
            (file, known, 0, None)
        };
        let compared = there.is_some();
        let mode = known.mode.unwrap_or(0o666) & RIGHTS;
        let mut options = OpenOptions::new();
        // The copy has to be written, whatever the rights of the file are.
        options.write(true).create(true).mode(mode | 0o200);
        let made = match there {
            Some(own) => Ok(own),
            None => options.truncate(false).open(to),
        };
        let made = made.and_then(|mut own| own.seek(SeekFrom::Start(from)).map(|_| own));
        let made = made.and_then(|own| Ok((own.metadata()?.len(), own)));
        let (before, mut own) = match made {
            Ok(own) => own,
            Err(error) => {
                say(&format!(
                    "open local \"{}\": {}",
                    local(to),
                    file_error(&error)
                ));
                did(file.close(), || "close remote".to_owned())?;
                return Ok(false);
            }
        };
        // Another program can have made a file in the meantime. That one was not compared.
        if self.how.resumes && !compared && before > 0 {
            say(&format!("\"{}\" {CHANGED}", local(to)));
            did(file.close(), || "close remote".to_owned())?;
            return Ok(false);
        }
        let least = if compared { before } else { 0 };
        self.meter
            .begin(paths::base(path), from, known.size.unwrap_or(0));
        let result = match self.fill(&mut file, &mut own, path, to) {
            Ok(Some(size)) => whole(&mut file, path, from + size, known.size, least),
            result => result.map(|_| false),
        };
        self.meter.end();
        // Also when the server is gone, or the program has to end.
        let whole = matches!(result, Ok(true));
        let mut trim = || -> io::Result<bool> {
            let (now, end) = (own.metadata()?, own.stream_position()?);
            if !now.is_file() || before <= end {
                return Ok(false);
            }
            if whole {
                own.set_len(end)?;
            }
            Ok(!whole && now.len() > end)
        };
        let result = match trim() {
            Ok(mixed) => {
                if mixed {
                    say(&format!("\"{}\" {MIX}", local(to)));
                }
                result? && !mixed
            }
            Err(error) => {
                say(&format!("local \"{}\": {}", local(to), file_error(&error)));
                result.map(|_| false)?
            }
        };
        let result = both(result, file.close(), || "close remote".to_owned())?;
        if !result {
            return Ok(false);
        }
        let finish = || -> io::Result<()> {
            if self.how.keeps {
                if known.mode.is_some() {
                    own.set_permissions(Permissions::from_mode(mode))?;
                }
                if let Some(times) = times(&known) {
                    own.set_times(times)?;
                }
            }
            if self.how.syncs {
                own.sync_all()?;
            }
            Ok(())
        };
        match finish() {
            Ok(()) => Ok(true),
            Err(error) => {
                say(&format!("local \"{}\": {}", local(to), file_error(&error)));
                Ok(false)
            }
        }
    }
    /// Write what comes from a server. The answer is how much that was, or None after an error, which
    /// has been told. A device does not know it: it can say that it is still at its start.
    fn fill(
        &mut self,
        file: &mut Download<'_, crate::pipe::Pipe>,
        own: &mut File,
        path: &[u8],
        to: &Path,
    ) -> Result<Option<u64>> {
        let mut memory = Vec::new();
        let mut size = 0;
        loop {
            if stop::interrupted() {
                return Ok(None);
            }
            let piece = match file.next(&mut memory) {
                Ok(place) if place.is_empty() => return Ok(Some(size)),
                Ok(place) => &memory[place],
                Err(error) => {
                    let why = why(error)?;
                    say(&format!("read remote \"{}\": {why}", shown(path)));
                    return Ok(None);
                }
            };
            if let Err(error) = own.write_all(piece) {
                say(&format!(
                    "write local \"{}\": {}",
                    local(to),
                    file_error(&error)
                ));
                return Ok(None);
            }
            size += piece.len() as u64;
            self.meter.add(piece.len());
        }
    }

    /// Copy a folder from a server.
    pub fn get_tree(
        &mut self,
        server: &mut Server,
        path: &[u8],
        to: &Path,
        deep: usize,
    ) -> Result<bool> {
        if !fits(deep) {
            return Ok(false);
        }
        let known = did(server.stat(path, true), || {
            format!("stat remote \"{}\"", shown(path))
        })?;
        let Some(known) = known else {
            return Ok(false);
        };
        if !known.is_dir() {
            say(&format!("\"{}\" is not a directory", shown(path)));
            return Ok(false);
        }
        if tells() {
            print(&format!("Retrieving {}", shown(path)));
        }
        let entries = match paths::entries(server, path)? {
            Ok(entries) => entries,
            Err(why) => {
                say(&format!("remote readdir \"{}\": {why}", shown(path)));
                return Ok(false);
            }
        };
        let mode = known.mode.unwrap_or(0o777) & FOLDER;
        let made = DirBuilder::new().mode(mode | OWN).create(to);
        if let Err(error) = &made {
            // One that is there already gets the files.
            if !(error.kind() == io::ErrorKind::AlreadyExists && to.is_dir()) {
                say(&format!("mkdir {}: {}", local(to), file_error(error)));
                return Ok(false);
            }
        }
        let mut fine = true;
        for entry in entries {
            if matches!(&entry.name[..], b"." | b"..") {
                continue;
            }
            if stop::interrupted() {
                return Ok(false);
            }
            let from = paths::join(path, &entry.name);
            if !paths::is_name(&entry.name) {
                // Such a name could write to any place on this computer.
                say(&format!(
                    "the server names no file of the folder: \"{}\"",
                    shown(&entry.name)
                ));
                fine = false;
                continue;
            }
            let own = to.join(bu_sys::os_str(&entry.name));
            let mut known = entry.attributes;
            if known.is_link() && self.how.follows {
                known = match did(server.stat(&from, true), || {
                    format!("remote stat \"{}\"", shown(&from))
                })? {
                    Some(known) => known,
                    None => {
                        fine = false;
                        continue;
                    }
                };
            }
            fine &= if known.is_dir() {
                self.get_tree(server, &from, &own, deep + 1)?
            } else if is_file(&known) {
                self.get(server, &from, &own, Some(known))?
            } else {
                say(&format!(
                    "download \"{}\": not a regular file",
                    shown(&from)
                ));
                // A link that is left out is no failure.
                known.is_link()
            };
        }
        let mut finish = Ok(());
        if self.how.keeps {
            if let Some(times) = times(&known) {
                finish = File::open(to).and_then(|own| own.set_times(times));
            }
        }
        // Without -p, a folder that was there keeps its rights, whatever the server says of its own.
        let rights = match self.how.keeps {
            true => known.mode.map(|_| mode),
            false if made.is_ok() => {
                let now = fs::metadata(to);
                now.ok().and_then(|now| less(now.mode(), mode))
            }
            false => None,
        };
        if let Some(rights) = rights {
            finish = finish.and(fs::set_permissions(to, Permissions::from_mode(rights)));
        }
        if let Err(error) = finish {
            say(&format!("local \"{}\": {}", local(to), file_error(&error)));
            fine = false;
        }
        Ok(fine)
    }

    /// Copy one file to a server.
    pub fn put(&mut self, server: &mut Server, own: &Path, path: &[u8]) -> Result<bool> {
        let failed = |what: &str, error: &io::Error| {
            say(&format!("{what} \"{}\": {}", local(own), file_error(error)));
        };
        // A pipe that nobody writes to does not hold the program up.
        let mut options = OpenOptions::new();
        options.read(true);
        options.custom_flags(bu_sys::OpenFlags::NONBLOCK as i32);
        let mut file = match options.open(own) {
            Ok(file) => file,
            Err(error) => {
                failed("open local", &error);
                return Ok(false);
            }
        };
        let status = match file.metadata() {
            Ok(status) => status,
            Err(error) => {
                failed("fstat local", &error);
                return Ok(false);
            }
        };
        if !status.is_file() {
            say(&format!("local \"{}\" is not a regular file", local(own)));
            return Ok(false);
        }
        let rights = Some(status.mode() & RIGHTS);
        let (mut from, mut least) = (0, 0);
        let opened = match self.how.resumes.then(|| server.stat(path, true)) {
            None => server.create(path, rights),
            // Without a file there, all of it is left to copy. Another program can make one in this moment.
            Some(Err(Error::Status(MISSING))) => {
                let opened = server.open(path, WRITES | CREATES | NEW, rights);
                opened.map(|handle| (handle, true))
            }
            Some(_) => {
                let opened = target(|reads, writes| {
                    let how = if reads { READS } else { 0 } | if writes { WRITES } else { 0 };
                    Ok(match server.open(path, how, None) {
                        Ok(handle) => Ok(handle),
                        Err(error) => Err(why(error)?.to_owned()),
                    })
                })?;
                let (handle, can) = match opened {
                    Ok(opened) => opened,
                    Err(why) => {
                        say(&format!("dest open \"{}\": {why}", shown(path)));
                        return Ok(false);
                    }
                };
                match self.begin(server, (path, &handle), (own, &file), &can, true)? {
                    Next::From(at, there) => (from, least) = (at, there.size.unwrap_or(0)),
                    Next::Stay(fine) => {
                        server.leave(handle)?;
                        return Ok(fine);
                    }
                }
                Ok((handle, false))
            }
        };
        let Some((handle, new)) = did(opened, || format!("dest open \"{}\"", shown(path)))? else {
            return Ok(false);
        };
        if let Err(error) = file.seek(SeekFrom::Start(from)) {
            failed("read local", &error);
            server.leave(handle)?;
            return Ok(false);
        }
        let syncs = self.how.syncs && server.has(Extra::Sync);
        let mut buffer = vec![0; server.pace.piece];
        let mut upload = server.upload(handle, from);
        if !new {
            upload.measure()?;
        }
        self.meter
            .begin(paths::base(own.as_os_str().as_bytes()), from, status.len());
        let (mut fine, mut end) = (true, from);
        let sent = loop {
            if stop::interrupted() {
                fine = false;
                break Ok(());
            }
            match file.read(&mut buffer) {
                // This can be the file at the server too, so its end counts only from here on.
                Ok(0) => match upload.measured() {
                    Ok(true) => {}
                    Ok(false) => {
                        let now = || Ok(file.metadata().ok().map(|now| now.len()));
                        let what = || format!("read local \"{}\"", local(own));
                        fine = ended(end, Some(status.len()), least, now, what)?;
                        break Ok(());
                    }
                    Err(error) => break Err(error),
                },
                Ok(size) => {
                    if let Err(error) = upload.write(&buffer[..size]) {
                        break Err(error);
                    }
                    end += size as u64;
                    self.meter.add(size);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    failed("read local", &error);
                    fine = false;
                    break Ok(());
                }
            }
        };
        let last = Last {
            new,
            kept: self.how.keeps.then(|| kept(&status)),
            syncs,
        };
        let what = || format!("write remote \"{}\"", shown(path));
        let end = finish(fine, sent, upload, &last, what, self.meter);
        settle(server, path, end, new)
    }

    /// Copy a folder to a server.
    pub fn put_tree(
        &mut self,
        server: &mut Server,
        own: &Path,
        path: &[u8],
        deep: usize,
    ) -> Result<bool> {
        if !fits(deep) {
            return Ok(false);
        }
        let failed = |what: &str, error: &io::Error| {
            say(&format!("{what} \"{}\": {}", local(own), file_error(error)));
        };
        let found = fs::metadata(own).and_then(|status| Ok((status, fs::read_dir(own)?)));
        let (status, entries) = match found {
            Ok(found) => found,
            Err(error) => {
                failed("local opendir", &error);
                return Ok(false);
            }
        };
        if tells() {
            print(&format!("Entering {}", local(own)));
        }
        let mode = status.mode() & FOLDER;
        let mut made = true;
        if let Err(error) = server.make_dir(path, mode | OWN) {
            made = false;
            let why = why(error)?;
            // One that is there already gets the files.
            if !paths::is_folder(server, path)? {
                say(&unmade(server, path, &why)?);
                return Ok(false);
            }
        }
        let mut fine = true;
        for entry in entries {
            if stop::interrupted() {
                return Ok(false);
            }
            let from = match entry {
                Ok(entry) => entry.path(),
                Err(error) => {
                    failed("local readdir", &error);
                    fine = false;
                    break;
                }
            };
            let name = from.file_name().unwrap_or_default().as_bytes();
            let status = match self.how.follows {
                true => fs::metadata(&from),
                false => fs::symlink_metadata(&from),
            };
            let status = match status {
                Ok(status) => status,
                Err(error) => {
                    let why = file_error(&error);
                    say(&format!("local stat \"{}\": {why}", local(&from)));
                    fine = false;
                    continue;
                }
            };
            let to = paths::join(path, name);
            fine &= if status.is_dir() {
                self.put_tree(server, &from, &to, deep + 1)?
            } else if status.is_file() {
                self.put(server, &from, &to)?
            } else {
                say(&format!("{}: not a regular file", local(&from)));
                status.is_symlink()
            };
        }
        let set = self.how.keeps.then(|| kept(&status));
        Ok(shut(server, path, set, made.then_some(mode))? && fine)
    }

    /// Copy one file from one server to another.
    pub fn pass(
        &mut self,
        one: &mut Server,
        path: &[u8],
        two: &mut Server,
        to: &[u8],
    ) -> Result<bool> {
        let Some(known) = did(one.stat(path, true), || {
            format!("stat remote \"{}\"", shown(path))
        })?
        else {
            return Ok(false);
        };
        if !is_file(&known) {
            say(&format!("download \"{}\": not a regular file", shown(path)));
            return Ok(false);
        }
        let Some((mut file, known)) = self.look(one, path)? else {
            return Ok(false);
        };
        let mode = known.mode.map(|mode| mode & RIGHTS);
        let opened = two.create(to, mode);
        let Some((handle, new)) = did(opened, || format!("dest open \"{}\"", shown(to)))? else {
            did(file.close(), || "close remote".to_owned())?;
            return Ok(false);
        };
        let mut upload = two.upload(handle, 0);
        if !new {
            upload.measure()?;
            upload.measured()?;
        }
        self.meter
            .begin(paths::base(path), 0, known.size.unwrap_or(0));
        let (mut fine, mut gone, mut end) = (true, None, 0);
        let mut memory = Vec::new();
        let sent = loop {
            match file.next(&mut memory) {
                Ok(place) if place.is_empty() => {
                    match whole(&mut file, path, end, known.size, 0) {
                        Ok(whole) => fine = whole,
                        Err(lost) => (fine, gone) = (false, Some(lost)),
                    }
                    break Ok(());
                }
                Ok(place) => {
                    let size = place.len();
                    end += size as u64;
                    if let Err(error) = upload.write(&memory[place]) {
                        break Err(error);
                    }
                    self.meter.add(size);
                }
                Err(error) => {
                    // The other server is still there, and has to close the file.
                    match why(error) {
                        Ok(why) => say(&format!("read remote \"{}\": {why}", shown(path))),
                        Err(lost) => gone = Some(lost),
                    }
                    fine = false;
                    break Ok(());
                }
            }
        };
        let last = Last {
            new,
            kept: self.how.keeps.then_some(Attributes {
                mode,
                times: known.times,
                ..Attributes::default()
            }),
            syncs: false,
        };
        let what = || format!("write remote \"{}\"", shown(to));
        let end = finish(fine, sent, upload, &last, what, self.meter);
        let fine = settle(two, to, end, new)?;
        if let Some(lost) = gone {
            return Err(lost);
        }
        both(fine, file.close(), || "close remote".to_owned())
    }
    /// Copy a folder from one server to another.
    pub fn pass_tree(
        &mut self,
        one: &mut Server,
        path: &[u8],
        two: &mut Server,
        to: &[u8],
        deep: usize,
    ) -> Result<bool> {
        if !fits(deep) {
            return Ok(false);
        }
        let Some(known) = did(one.stat(path, true), || {
            format!("stat remote \"{}\"", shown(path))
        })?
        else {
            return Ok(false);
        };
        let entries = match paths::entries(one, path)? {
            Ok(entries) => entries,
            Err(why) => {
                say(&format!("remote readdir \"{}\": {why}", shown(path)));
                return Ok(false);
            }
        };
        let mode = known.mode.unwrap_or(0o777) & FOLDER;
        let mut made = true;
        if let Err(error) = two.make_dir(to, mode | OWN) {
            made = false;
            let why = why(error)?;
            if !paths::is_folder(two, to)? {
                say(&unmade(two, to, &why)?);
                return Ok(false);
            }
        }
        let mut fine = true;
        for entry in entries {
            if matches!(&entry.name[..], b"." | b"..") {
                continue;
            }
            let from = paths::join(path, &entry.name);
            if !paths::is_name(&entry.name) {
                say(&format!(
                    "the server names no file of the folder: \"{}\"",
                    shown(&entry.name)
                ));
                fine = false;
                continue;
            }
            let to = paths::join(to, &entry.name);
            let what = || format!("remote stat \"{}\"", shown(&from));
            let Some(known) = did(one.stat(&from, true), what)? else {
                fine = false;
                continue;
            };
            fine &= match known.is_dir() {
                true => self.pass_tree(one, &from, two, &to, deep + 1)?,
                false => self.pass(one, &from, two, &to)?,
            };
        }
        let set = self.how.keeps.then_some(Attributes {
            mode: known.mode.map(|_| mode),
            times: known.times,
            ..Attributes::default()
        });
        Ok(shut(two, to, set, made.then_some(mode))? && fine)
    }
}
/// Give a folder of a server what -p keeps. Without that, only one that this program made, with
/// these rights, changes: it loses those that were there for its files.
fn shut(
    server: &mut Server,
    path: &[u8],
    kept: Option<Attributes>,
    made: Option<u32>,
) -> Result<bool> {
    let set = match (kept, made) {
        (Some(kept), _) => kept,
        (None, Some(wanted)) if wanted & OWN != OWN => {
            // The server's umask is known by what it left. A server can refuse one of these.
            let mut now = None;
            for follow in [true, false] {
                if now.is_none() {
                    now = paths::known(server, path, follow)?.and_then(|now| now.mode);
                }
            }
            let Some(mode) = now.and_then(|now| less(now, wanted)) else {
                say(&format!(
                    "the server does not tell the rights of \"{}\", which its owner can write to now",
                    shown(path)
                ));
                return Ok(false);
            };
            Attributes {
                mode: Some(mode),
                ..Attributes::default()
            }
        }
        _ => return Ok(true),
    };
    let what = || format!("remote setstat \"{}\"", shown(path));
    Ok(did(server.set(path, &set), what)?.is_some())
}
/// What an error says of a file that has something else in it than the copy. `-a` compares only some
/// places before it goes on, so only a copy of all of it is sure to be right.
const MIX: &str = "can be a mix of the new file and an older one: copy all of it again";
const GAP: &str = "can have a gap where a write failed: copy all of it again";
/// Whether a file from a server came to its end: see `ended`.
fn whole(
    file: &mut Download<'_, crate::pipe::Pipe>,
    path: &[u8],
    end: u64,
    size: Option<u64>,
    least: u64,
) -> Result<bool> {
    let now = || match file.size_now() {
        Ok(now) => Ok(now),
        Err(error) => why(error).map(|_| None),
    };
    ended(end, size, least, now, || {
        format!("read remote \"{}\"", shown(path))
    })
}
/// Whether the source of a copy came to its end, and not only to an end before the size that it had at
/// the start. If not, that is told. Another program made it shorter then, and it can be the target
/// too, with something new in it by now. `least` is how long a target was that was compared: a copy that
/// is shorter than that is not whole, whatever its source is, or was at the start.
fn ended(
    end: u64,
    size: Option<u64>,
    least: u64,
    now: impl FnOnce() -> Result<Option<u64>>,
    what: impl Fn() -> String,
) -> Result<bool> {
    /// The sizes that Linux gives the files of /sys, which are the pages of its processors.
    const PAGES: [u64; 3] = [4 << 10, 16 << 10, 64 << 10];
    let Some(size) = size.max(Some(least)).filter(|size| *size > end) else {
        return Ok(true);
    };
    // Those have less in them than that, always. Another file that lost its end has a new size.
    if PAGES.contains(&size) && end >= least && now()? == Some(size) {
        return Ok(true);
    }
    say(&format!(
        "{}: the file ended after {end} of {size} bytes",
        what()
    ));
    Ok(false)
}
/// Close a file at a server, and say what went wrong with it first.
fn finish(
    fine: bool,
    sent: bu_ssh::sftp::Result<()>,
    mut upload: Upload<'_, crate::pipe::Pipe>,
    last: &Last,
    what: impl Fn() -> String,
    meter: &mut Meter,
) -> Result<End> {
    let sent = sent.and_then(|()| match fine {
        true => last.seal(&mut upload),
        false => Ok(()),
    });
    let sent = match sent {
        Err(Error::Ssh(error)) => return Err(error.into()),
        sent => sent,
    };
    let closed = upload.end();
    meter.end();
    let sent = did(sent, &what)?.is_some();
    let fine = both(fine && sent, closed, what)?;
    let (arrived, gap) = (upload.arrived(), upload.gap());
    Ok(End {
        fine,
        arrived,
        most: gap.filter(|_| last.new).unwrap_or(arrived),
        // A new file has nothing behind the copy but what came after a gap.
        open: !upload.trimmed() && (!last.new || gap.is_some()),
        size: upload.size(),
    })
}
/// Whether a file at a server is a whole copy. If something else can be behind the bytes that
/// arrived, that is told.
fn settle(server: &mut Server, path: &[u8], end: Result<End>, new: bool) -> Result<bool> {
    let settled = end.and_then(|end| match (end.open, end.fine) {
        (false, fine) => Ok((fine, true)),
        (true, true) => {
            let fine = ends(server, path, &end)?;
            if !fine {
                say(&format!(
                    "the server cannot set the size of \"{}\", which can have more bytes than the copy",
                    shown(path)
                ));
            }
            Ok((fine, true))
        }
        (true, false) => Ok((false, ends(server, path, &end)?)),
    });
    let mixed = match &settled {
        Ok((_, clean)) => !clean,
        Err(_) => !new,
    };
    if mixed {
        let what = if new { GAP } else { MIX };
        say(&format!("\"{}\" at the server {what}", shown(path)));
    }
    Ok(settled?.0)
}
/// Whether the server tells a size for a file, and it is one of the copy alone. What kind of file the
/// server says it is does not count.
fn ends(server: &mut Server, path: &[u8], end: &End) -> Result<bool> {
    let mut size = end.size;
    for follow in [false, true] {
        if size.is_none() {
            // The size of a link is not that of the file.
            let known = paths::known(server, path, follow)?.filter(|known| !known.is_link());
            size = known.and_then(|known| known.size);
        }
    }
    Ok(size.is_some_and(|size| (end.arrived..=end.most).contains(&size)))
}
pub fn fits(deep: usize) -> bool {
    if deep > DEEP {
        say(&format!("Maximum directory depth exceeded: {DEEP} levels"));
    }
    deep <= DEEP
}
/// Say something on standard output.
pub fn print(line: &str) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{line}");
}
impl From<Error> for Lost {
    fn from(error: Error) -> Self {
        match error {
            Error::Ssh(error) => Self(error),
            // Only the end of the session keeps a request from going out.
            Error::Status(_) => Self(bu_ssh::Error::Cut),
        }
    }
}

#[test]
fn what_is_compared_is_all_of_a_small_file_and_a_little_of_a_large_one() {
    let (tail, more) = (UNSURE, SPOTS * SPOT);
    for (size, count) in [
        (0, 0),
        (1, 1),
        (tail, tail),
        (tail + 1, tail + 1),
        (tail + more, tail + more),
        (tail + more + 1, tail + more),
        (1 << 62, tail + more),
    ] {
        for piece in [1000, 32 << 10, 1 << 20] {
            let mut places = places(size, piece);
            let ends = |(from, size): &(u64, usize)| from + *size as u64;
            assert_eq!(places.first().map_or(0, ends), size);
            assert!(places.iter().all(|(_, size)| (1..=piece).contains(size)));
            places.sort();
            // None is in another one, and the first one begins with the file.
            assert!(places.windows(2).all(|two| ends(&two[0]) <= two[1].0));
            assert_eq!(places.first().map_or(0, |(from, _)| *from), 0);
            let sum: u64 = places.iter().map(|(_, size)| *size as u64).sum();
            assert_eq!(sum, count);
        }
    }
}
#[test]
fn a_name_that_a_server_gives_never_leads_out_of_the_folder() {
    use bu_ssh::wire::Put;
    use std::{env, process::Command};
    // What a server says to stat, opendir, readdir, a second readdir, and close.
    let message = |kind: u8, id: u32, rest: &[u8]| {
        let mut body = vec![kind];
        body.number(id);
        body.extend_from_slice(rest);
        let mut out = Vec::new();
        out.string(&body);
        out
    };
    let bad: [&[u8]; 5] = [b"../out", b"/out", b"a/b", b"..", b""];
    let mut names = Vec::new();
    names.number(bad.len() as u32);
    for name in bad {
        names.string(name);
        names.string(b"");
        // The rights of a folder, so that one is made for each name that passes.
        names.number(4);
        names.number(0o40755);
    }
    let mut folder = Vec::new();
    folder.number(4);
    folder.number(0o40755);
    let mut handle = Vec::new();
    handle.string(b"h");
    let status = |code: u32| {
        let mut out = Vec::new();
        out.number(code);
        out.string(b"");
        out.string(b"");
        out
    };
    let says = [
        message(2, 3, b""),
        message(105, 1, &folder),
        message(102, 2, &handle),
        message(104, 3, &names),
        message(101, 4, &status(1)),
        message(101, 5, &status(0)),
    ]
    .concat();
    let place = env::temp_dir().join(format!("bu-sftp-{}", std::process::id()));
    fs::create_dir_all(&place).unwrap();
    fs::write(place.join("says"), says).unwrap();
    let mut command = Command::new("sh");
    command.args(["-c", "cat \"$1\"; cat >/dev/null", "sh"]);
    command.arg(place.join("says"));
    let mut server = crate::pipe::Pipe::start(command, false).unwrap();
    let mut copy = Copy {
        how: How::default(),
        meter: &mut Meter::new(false, None),
    };
    let to = place.join("to");
    assert!(!copy.get_tree(&mut server, b"d", &to, 0).unwrap());
    let made = |path: &Path| fs::read_dir(path).unwrap().count();
    assert_eq!((made(&to), made(&place)), (0, 2));
    server.carrier().end();
    fs::remove_dir_all(&place).unwrap();
}
