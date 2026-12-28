//! Copy files and folders from a server, to it, and from one to another.
//!
//! No target is emptied when it is opened, because it can be the source by another name, and
//! nothing tells that for sure. The copy goes over what is there, and the target gets its
//! length at the end, once all of the copy is in it. Where the copy covers all that the target had,
//! its end stays as it is: what is there then came from another program in the meantime.
//!
//! A copy that breaks off, for whatever reason, cuts nothing off a file that was there, because what
//! it did not reach can be the only copy of the source. There is one exception, for sftp, where a later
//! copy can go on: a target that was shorter than the source was just before is another file for sure,
//! and is cut to what arrived, so that nothing of an earlier file is in the middle in the end.
use crate::{did, local, meter::Meter, paths, say, shown, stop, tells, why, Lost, Result, Server};
use bu_diag::file_error;
use bu_ssh::sftp::{Attributes, Download, Error, Extra, Upload, MISSING};
use std::{
    fs::{self, DirBuilder, File, FileTimes, OpenOptions, Permissions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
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
    /// Cut the target of a copy that breaks off, if it is another file than the source for sure.
    pub cuts: bool,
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
/// What comes after the last byte of a file at a server.
struct Last {
    /// Whether the file was not there before. Then nothing can be behind the copy.
    new: bool,
    /// How long the source was before the server measured the target, if that lets a copy that breaks
    /// off cut it.
    source: Option<u64>,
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
    /// Where the copy ends.
    arrived: u64,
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
impl Copy<'_> {
    /// Open a file of a server and learn what is known of it.
    fn look<'s>(
        &self,
        server: &'s mut Server,
        path: &[u8],
        from: u64,
    ) -> Result<Option<Halves<'s>>> {
        let origin = "remote open";
        let looked = server.look(path, from);
        let Some((file, known)) = did(looked, || format!("{origin} \"{}\"", shown(path)))? else {
            return Ok(None);
        };
        if !is_file(&known) {
            say(&format!("download \"{}\": not a regular file", shown(path)));
            did(file.close(), || "close remote".to_owned())?;
            return Ok(None);
        }
        Ok(Some((file, known)))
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
        let mut from = 0;
        if self.how.resumes {
            from = fs::metadata(to).map_or(0, |there| there.len());
            if known.size.is_some_and(|size| from > size) {
                let to = local(to);
                say(&format!(
                    "Unable to resume download of \"{to}\": local file is larger than remote"
                ));
                return Ok(false);
            }
            if from > 0 && known.size == Some(from) {
                if tells() {
                    print(&format!("File \"{}\" was not modified", local(to)));
                }
                return Ok(true);
            }
        }
        let Some((mut file, known)) = self.look(server, path, from)? else {
            return Ok(false);
        };
        let mode = known.mode.unwrap_or(0o666) & RIGHTS;
        let mut options = OpenOptions::new();
        // The copy has to be written, whatever the rights of the file are.
        options.write(true).create(true).mode(mode | 0o200);
        let made = options
            .truncate(false)
            .open(to)
            .and_then(|mut own| own.seek(SeekFrom::Start(from)).map(|_| own));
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
        self.meter
            .begin(paths::base(path), from, known.size.unwrap_or(0));
        let result = match self.fill(&mut file, &mut own, path, to) {
            Ok(Some(size)) => whole(&mut file, path, from + size, known.size),
            result => result.map(|_| false),
        };
        self.meter.end();
        // Also when the server is gone, or the program has to end. The size was that of the source
        // before this side measured the target. That of a path can be the size of another file.
        let source = known.size.filter(|_| self.how.cuts && !file.guessed);
        let whole = matches!(result, Ok(true));
        let mut cut = || -> io::Result<bool> {
            let (now, end) = (own.metadata()?, own.stream_position()?);
            if !now.is_file() || before <= end {
                return Ok(false);
            }
            let other = source.is_some_and(|source| before < source) && now.len() <= before;
            if whole || other {
                own.set_len(end)?;
                return Ok(false);
            }
            Ok(now.len() > end)
        };
        let result = match cut() {
            Ok(mixed) => {
                if mixed {
                    say(&format!(
                        "\"{}\" can be a mix of the new file and an older one",
                        local(to)
                    ));
                }
                result?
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
        let mut from = 0;
        if self.how.resumes {
            let known = match server.stat(path, true) {
                // Without a file there, all of it is left to copy.
                Err(Error::Status(MISSING)) => Ok(Some(0)),
                known => known.map(|known| known.size),
            };
            let what = || format!("stat remote \"{}\"", shown(path));
            from = match did(known, what)? {
                Some(Some(size)) => size,
                Some(None) => {
                    say(&format!("{}: the server tells no size", what()));
                    return Ok(false);
                }
                None => return Ok(false),
            };
            if from > 0 && from >= status.len() {
                say(&format!(
                    "resume \"{}\": destination file same size or larger",
                    local(own)
                ));
                return Ok(from == status.len());
            }
            if let Err(error) = file.seek(SeekFrom::Start(from)) {
                failed("read local", &error);
                return Ok(false);
            }
        }
        let opened = server.create(path, Some(status.mode() & RIGHTS));
        let Some((handle, new)) = did(opened, || format!("dest open \"{}\"", shown(path)))? else {
            return Ok(false);
        };
        let syncs = self.how.syncs && server.has(Extra::Sync);
        let mut buffer = vec![0; server.pace.piece];
        let mut upload = server.upload(handle, from);
        if !new {
            upload.measure()?;
        }
        self.meter
            .begin(paths::base(own.as_os_str().as_bytes()), from, status.len());
        let mut fine = true;
        let sent = loop {
            if stop::interrupted() {
                fine = false;
                break Ok(());
            }
            match file.read(&mut buffer) {
                // This can be the file at the server too, so its end counts only from here on.
                Ok(0) => match upload.measured() {
                    Ok(true) => {}
                    done => break done.map(drop),
                },
                Ok(size) => {
                    if let Err(error) = upload.write(&buffer[..size]) {
                        break Err(error);
                    }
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
            source: self.how.cuts.then_some(status.len()),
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
                say(&format!("remote mkdir \"{}\": {why}", shown(path)));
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
        let Some((mut file, known)) = self.look(one, path, 0)? else {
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
                    match whole(&mut file, path, end, known.size) {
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
            // Only scp copies so.
            source: None,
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
                say(&format!("remote mkdir \"{}\": {why}", shown(to)));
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
/// Whether a file from a server came to its end, and not only to an end before the size that the
/// server told. If not, that is told.
fn whole(
    file: &mut Download<'_, crate::pipe::Pipe>,
    path: &[u8],
    end: u64,
    size: Option<u64>,
) -> Result<bool> {
    /// The sizes that Linux gives the files of /sys, which are the pages of its processors.
    const PAGES: [u64; 3] = [4 << 10, 16 << 10, 64 << 10];
    let Some(size) = size.filter(|size| *size > end) else {
        return Ok(true);
    };
    // Those have less in them than that, always. Another file that lost its end has a new size.
    if PAGES.contains(&size) {
        match file.size_now() {
            Ok(now) if now == Some(size) => return Ok(true),
            Ok(_) => {}
            Err(error) => drop(why(error)?),
        }
    }
    say(&format!(
        "read remote \"{}\": the file ended after {end} of {size} bytes",
        shown(path)
    ));
    Ok(false)
}
/// Close a file at a server, and say what went wrong with it first. A new one that is not whole ends
/// where the first gap is.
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
    if !fine || sent.is_err() {
        upload.cut(last.new, last.source)?;
    }
    let closed = upload.end();
    meter.end();
    let sent = did(sent, &what)?.is_some();
    let fine = both(fine && sent, closed, what)?;
    Ok(End {
        fine,
        arrived: upload.arrived(),
        // A new file has nothing behind the copy but what came after a gap.
        open: !upload.trimmed() && (!last.new || upload.has_gap()),
        size: upload.size(),
    })
}
/// Whether a file at a server is a whole copy. If something else can be behind the bytes that
/// arrived, that is told, but a new file is cut there.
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
        // An error of a write to a new file can come as late as the answer to the last request.
        (true, false) if new => {
            let size = Attributes {
                size: Some(end.arrived),
                ..Attributes::default()
            };
            let cut = match server.set(path, &size) {
                Err(Error::Ssh(error)) => return Err(error.into()),
                cut => cut.is_ok(),
            };
            Ok((false, cut || ends(server, path, &end)?))
        }
        (true, false) => Ok((false, ends(server, path, &end)?)),
    });
    let mixed = match &settled {
        Ok((_, clean)) => !clean,
        Err(_) => !new,
    };
    if mixed {
        say(&format!(
            "\"{}\" at the server can be a mix of the new file and an older one",
            shown(path)
        ));
    }
    Ok(settled?.0)
}
/// Whether the server tells a size for a file, and it is that of the copy. What kind of file the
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
    Ok(size == Some(end.arrived))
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
