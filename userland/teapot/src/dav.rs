//! Files that clients write and delete, as ngx_http_dav_module has it: a part of RFC 4918. It is
//! off for every method that dav_methods does not name.
use crate::{
    conf::{Level, Strip},
    log::{cause, failure, shown},
    owned::{id, id_of, Id},
    reads::{Crew, Job},
    request::{decode_path, encode, hex, host_name, Escaped, Length},
    serve::{as_path, is_unsafe, Exchange, Location, Outcome, Reply},
    spool::{beside, clear, new_file, unused, Held, Spool, UNDONE},
};
use bu_sys::accounts::{lock_whole_file, try_lock_whole_file};
use std::{
    collections::HashMap,
    ffi::OsString,
    fs::{self, DirBuilder, File, OpenOptions, Permissions},
    io::{self, ErrorKind},
    os::{
        fd::AsFd,
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering::SeqCst},
        Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError,
    },
    thread::{current, ThreadId},
    time::{Duration, SystemTime},
};

/// The methods as bits.
pub mod methods {
    pub const PUT: u8 = 1;
    pub const DELETE: u8 = 2;
    pub const MKCOL: u8 = 4;
    pub const COPY: u8 = 8;
    pub const MOVE: u8 = 16;
}
use methods::*;
pub const METHODS: [(&str, u8); 6] = [
    ("off", 0),
    ("put", PUT),
    ("delete", DELETE),
    ("mkcol", MKCOL),
    ("copy", COPY),
    ("move", MOVE),
];

/// What a method leads to. The error is a code.
type Result<T> = std::result::Result<T, u16>;
/// Why something is not done: the code, and the message for the log.
type Refusal = (u16, String);
type Weighed<T> = std::result::Result<T, Refusal>;
fn refuse(x: &Exchange, (code, text): Refusal) -> u16 {
    let level = if code == 500 {
        Level::Crit
    } else {
        Level::Error
    };
    x.log(level, &text);
    code
}

/// The names of the files that clients write. Only one request of the whole server has its turn to
/// change them, from the look at what is there until all is done. Another one can need long for that,
/// with a large folder to delete, so threads wait for their turn, and never a worker. It is a record
/// lock on a file which has no name. All workers have it from the master, those of an older
/// configuration too, and the system takes the lock from one that dies.
#[derive(Clone, Default)]
pub struct Names(Arc<Lock>);
struct Lock {
    file: OnceLock<File>,
    /// The thread of this process that has the turn, and how often, each within the one before.
    holder: Mutex<Option<(ThreadId, u32)>>,
    free: Condvar,
    /// The threads of this process for such work.
    crew: Crew,
    /// What went wrong without a request that could say so.
    said: Mutex<Vec<String>>,
}
impl Default for Lock {
    fn default() -> Self {
        // A path can have some two thousand folders, one within the other, with a few calls for each.
        const STACK: usize = 1 << 23;
        Self {
            file: OnceLock::new(),
            holder: Mutex::default(),
            free: Condvar::new(),
            crew: Crew::new(32, usize::MAX, STACK),
            said: Mutex::default(),
        }
    }
}
impl Names {
    /// Make the file if there is none yet, for a moment beside the one at PATH.
    pub fn prepare(&self, path: &[u8]) -> io::Result<()> {
        if self.0.file.get().is_none() {
            let (file, _) = new_file(&beside(path), None)?;
            let _ = self.0.file.set(file);
        }
        Ok(())
    }
    fn holder(&self) -> MutexGuard<'_, Option<(ThreadId, u32)>> {
        let holder = self.0.holder.lock();
        holder.unwrap_or_else(PoisonError::into_inner)
    }
    /// Wait for the turn, which lasts as long as the answer. Within a turn there can be another one.
    pub fn turn(&self) -> io::Result<Turn> {
        let file = self.0.file.get().ok_or(ErrorKind::NotFound)?;
        let (mut holder, own) = (self.holder(), current().id());
        while holder.is_some_and(|(other, _)| other != own) {
            let woken = self.0.free.wait(holder);
            holder = woken.unwrap_or_else(PoisonError::into_inner);
        }
        let count = holder.map_or(0, |(_, count)| count);
        *holder = Some((own, count + 1));
        drop(holder);
        let turn = Turn(self.clone());
        if count == 0 {
            lock_whole_file(file.as_fd(), true)?;
        }
        Ok(turn)
    }
    /// The turn if nobody has it, without any wait.
    fn try_turn(&self) -> io::Result<Option<Turn>> {
        let file = self.0.file.get().ok_or(ErrorKind::NotFound)?;
        let (mut holder, own) = (self.holder(), current().id());
        let count = match *holder {
            Some((other, _)) if other != own => return Ok(None),
            Some((_, count)) => count,
            None if !try_lock_whole_file(file.as_fd())? => return Ok(None),
            None => 0,
        };
        *holder = Some((own, count + 1));
        Ok(Some(Turn(self.clone())))
    }
    /// Do something in a turn: now if nobody has it, and else in a thread once it is free.
    pub fn soon(&self, work: impl FnOnce() + Send + 'static) {
        match self.try_turn() {
            Ok(Some(_turn)) => work(),
            Ok(None) => {
                let own = self.clone();
                let task = Box::new(move || {
                    if own.turn().is_ok() {
                        work();
                    }
                });
                if let Err(refused) = self.0.crew.give(task) {
                    (refused.task)();
                }
            }
            Err(_) => (),
        }
    }
    /// Keep a message for the log of the worker.
    pub fn say(&self, text: String) {
        let said = self.0.said.lock();
        said.unwrap_or_else(PoisonError::into_inner).push(text);
    }
    pub fn said(&self) -> Vec<String> {
        let said = self.0.said.lock();
        std::mem::take(&mut said.unwrap_or_else(PoisonError::into_inner))
    }
    /// Wait until the threads have done all there is. Without that, a worker that ends would leave
    /// files behind that are not done.
    pub fn settle(&self) {
        self.0.crew.settle();
    }
}
pub struct Turn(Names);
impl Drop for Turn {
    fn drop(&mut self) {
        let mut holder = self.0.holder();
        *holder = holder
            .map(|(own, count)| (own, count - 1))
            .filter(|own| own.1 > 0);
        if holder.is_none() {
            if let Some(file) = self.0 .0.file.get() {
                let _ = lock_whole_file(file.as_fd(), false);
            }
            self.0 .0.free.notify_one();
        }
    }
}

/// What a thread has to say of a request once it is done.
pub struct Done {
    /// What else there is for the log.
    notes: Vec<(Level, String)>,
    end: Weighed<End>,
}
impl Done {
    fn new(end: Weighed<End>) -> Self {
        Self {
            notes: Vec::new(),
            end,
        }
    }
}
/// The answer to a request that could be.
enum End {
    /// One without a body.
    Empty(u16),
    /// Its path names something new.
    Created,
}
/// What a request has to change.
pub struct Work {
    task: Task,
    /// The body of the request, if the change is about it. The request has it again once it goes on,
    /// whether the change is done or not.
    upload: Option<Lent>,
}
type Lent = Arc<Mutex<Box<Spool>>>;
fn lock(upload: &Lent) -> MutexGuard<'_, Box<Spool>> {
    upload.lock().unwrap_or_else(PoisonError::into_inner)
}
enum Task {
    /// It waits until no other change of its connection waits for a thread.
    Held(Box<dyn FnOnce(&Names) -> Done + Send>),
    /// A thread has it, or is to have it.
    Given(Job<Done>),
}
/// The place of a connection among the changes that wait for a thread. It has only one, however many
/// requests its client makes and cancels, and the next one of them goes on once this is free.
struct Place<W: FnOnce()> {
    is_taken: Arc<AtomicBool>,
    wake: Option<W>,
}
impl<W: FnOnce()> Drop for Place<W> {
    fn drop(&mut self) {
        self.is_taken.store(false, SeqCst);
        if let Some(wake) = self.wake.take() {
            wake();
        }
    }
}
/// Have a thread do what may have to wait, and go on once it is done.
fn begin(
    x: &mut Exchange,
    upload: Option<Lent>,
    work: impl FnOnce(&Names) -> Done + Send + 'static,
) -> Outcome {
    let task = Task::Held(Box::new(work));
    x.work = Some(Box::new(Work { task, upload }));
    Outcome::Upstream
}
impl Exchange {
    /// Give a thread what there is to change. Without a request that waits for it, nothing is done once
    /// its turn comes. No more changes may wait than the worker has connections.
    fn give_work(&self, work: Box<dyn FnOnce(&Names) -> Done + Send>, owner: u64) -> Weighed<Task> {
        let (link, config) = (&self.link, &self.config);
        if link.has_change.swap(true, SeqCst) {
            return Ok(Task::Held(work));
        }
        let place = Place {
            is_taken: Arc::clone(&link.has_change),
            wake: Some(link.crews.waker(owner)),
        };
        let names = config.memory.names.clone();
        let crew = names.0.crew.with_most(config.main.most_connections());
        let own = names.clone();
        let has_turn = move || {
            // A thread that waits for the turn of a change has not begun with it.
            let _turn = own.turn();
        };
        let (job, task) = link.crews.task(owner, has_turn, move || {
            drop(place);
            work(&names)
        });
        match crew.give(task) {
            Ok(()) => (),
            Err(refused) if refused.is_full => {
                return Err((503, "too many changes of files wait".into()));
            }
            Err(refused) => (refused.task)(),
        }
        Ok(Task::Given(job))
    }
    /// What came of the work of a thread. The first nothing means that there is no such work, and the
    /// other one that it is not done.
    pub fn end_work(&mut self, owner: u64) -> Option<Option<Outcome>> {
        let Work { task, upload } = *self.work.take()?;
        let task = match task {
            Task::Held(work) => self.give_work(work, owner),
            task => Ok(task),
        };
        let done = match &task {
            Ok(Task::Given(job)) => job.take(owner),
            _ => None,
        };
        let done = match (done, task) {
            (Some(done), _) => done,
            (None, Err(refusal)) => Done::new(Err(refusal)),
            (None, Ok(task)) => {
                self.work = Some(Box::new(Work { task, upload }));
                return Some(None);
            }
        };
        if let Some(upload) = upload {
            self.upload = std::mem::take(&mut lock(&upload));
        }
        for (level, text) in done.notes {
            self.log(level, &text);
        }
        Some(Some(match done.end {
            Ok(End::Empty(status)) => Outcome::Reply(empty(status)),
            Ok(End::Created) => {
                self.location = Some(Location::new(encode(&self.path, Escaped::Path)));
                Outcome::Reply(empty(201))
            }
            Err(refusal) => Outcome::Status(refuse(self, refusal)),
        }))
    }
}

/// The answer to a method that dav_methods names, or nothing for others.
pub fn answer(x: &mut Exchange) -> Option<Outcome> {
    let is_same = |(name, _): &&(&str, _)| name.to_ascii_uppercase().as_bytes() == x.method;
    let method = METHODS.iter().find(is_same)?.1 & x.settings().dav_methods;
    let result = match method {
        PUT => put(x),
        DELETE => delete(x),
        MKCOL => make_folder(x),
        COPY => transfer(x, false),
        MOVE => transfer(x, true),
        _ => return None,
    };
    Some(result.unwrap_or_else(Outcome::Status))
}

fn put(x: &mut Exchange) -> Result<Outcome> {
    let path = x.path.clone();
    if path.ends_with(b"/") {
        return Err(x.refused(409, "cannot PUT to a collection"));
    }
    if x.request.field("content-range").is_some() {
        return Err(x.refused(501, "PUT with range is unsupported"));
    }
    if x.request.body == Length::Nothing || x.has_lost_body() {
        return Err(x.refused(500, "PUT request without its body"));
    }
    if !x.is_uploaded {
        return Ok(x.await_upload());
    }
    let file = public_file(x, &path)?;
    let settings = x.settings();
    let (mode, has_folders) = (settings.dav_access, settings.create_full_put_path);
    let time = x.request.field("date").and_then(time);
    let upload = Arc::new(Mutex::new(std::mem::take(&mut x.upload)));
    let lent = Arc::clone(&upload);
    Ok(begin(x, Some(upload), move |names| {
        let new = New {
            file: &file,
            mode,
            time,
            has_folders,
        };
        let end = match store(&new, &mut lock(&lent), names) {
            Ok(true) => Ok(End::Empty(204)),
            Ok(false) => Ok(End::Created),
            Err(error) => {
                let code = match error.kind() {
                    ErrorKind::IsADirectory => 409,
                    _ => 500,
                };
                Err(not_created(&file, &error, code))
            }
        };
        Done::new(end)
    }))
}
/// Have the body of a request in place of a file, at once and as a whole. The answer is whether
/// there was one.
fn store(new: &New, upload: &mut Spool, names: &Names) -> io::Result<bool> {
    let own = match upload.take_name()? {
        Some((from, name)) => {
            dress(from, new.mode, new.time)?;
            Some(name)
        }
        None => None,
    };
    new.place(names, own, |to| upload.write_to(to))
}
/// The time that a field has.
pub fn time(field: &[u8]) -> Option<SystemTime> {
    let seconds = u64::try_from(bu_http::date::parse(field)?).ok()?;
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(seconds))
}
/// A file that takes the place of another one, or of none, at once and as a whole.
pub struct New<'a> {
    pub file: &'a [u8],
    pub mode: u32,
    pub time: Option<SystemTime>,
    /// Whether the folders around it are made as well.
    pub has_folders: bool,
}
impl New<'_> {
    /// Have the file OWN in its place, which has its mode and its time already. Without it, and where
    /// it is on another disk, `write` fills a new one beside that place. The answer is whether there
    /// was a file before.
    pub fn place(
        &self,
        names: &Names,
        own: Option<Held>,
        write: impl FnOnce(&File) -> io::Result<()>,
    ) -> io::Result<bool> {
        let file = self.file;
        let look = || match fs::metadata(as_path(file)) {
            Ok(found) if found.is_dir() => Err(is_folder()),
            found => Ok(found.is_ok()),
        };
        let (new, name) = {
            let _turn = names.turn()?;
            let is_there = look()?;
            if self.has_folders {
                make_parents(file, folder_mode(self.mode))?;
            }
            if let Some(name) = own {
                match name.become_file(file) {
                    // The folder for bodies is on another disk.
                    Err(error) if error.kind() == ErrorKind::CrossesDevices => (),
                    result => return result.map(|()| is_there),
                }
            }
            new_file(&beside(file), Some(names))?
        };
        write(&new)?;
        dress(&new, self.mode, self.time)?;
        let _turn = names.turn()?;
        let is_there = look()?;
        name.become_file(file).map(|()| is_there)
    }
}

fn delete(x: &mut Exchange) -> Result<Outcome> {
    have_no_body(x, "DELETE with body is unsupported")?;
    let path = x.path.clone();
    let is_folder = path.ends_with(b"/");
    let depth = path.iter().filter(|byte| **byte == b'/').count();
    if depth - usize::from(is_folder) < x.settings().min_delete_depth {
        return Err(x.refused(409, &format!("insufficient URI depth:{depth} to DELETE")));
    }
    let file = file(x, &path)?;
    let (depth, is_root) = (depth_field(x), is_folder && x.is_root(&path));
    Ok(begin(x, None, move |names| {
        let mut notes = Vec::new();
        let end = remove_by(names, &file, is_folder, is_root, depth, &mut notes);
        Done {
            notes,
            ..Done::new(end.map(|()| End::Empty(204)))
        }
    }))
}
fn remove_by(
    names: &Names,
    file: &[u8],
    is_folder: bool,
    is_root: bool,
    depth: std::result::Result<Depth, String>,
    notes: &mut Vec<(Level, String)>,
) -> Weighed<()> {
    let _turn = names.turn().map_err(no_turn)?;
    let found = fs::symlink_metadata(as_path(file));
    let found = found.map_err(|error| not_found(file, &error, 409))?;
    if found.is_dir() && !is_folder {
        return Err((409, failure("DELETE", file, &self::is_folder())));
    }
    let depth = depth.map_err(|text| notes.push((Level::Error, text))).ok();
    match (is_folder, depth) {
        (_, Some(Depth::All)) | (false, Some(Depth::One)) => (),
        (true, _) => return Err((400, "\"Depth\" header must be infinity".into())),
        (false, _) => return Err((400, "\"Depth\" header must be 0 or infinity".into())),
    }
    if is_root {
        return Err((403, of_root(file)));
    }
    remove(as_path(bare(file))).map_err(|error| {
        let code = match error.kind() {
            ErrorKind::PermissionDenied if !is_folder => 403,
            ErrorKind::NotFound => 404,
            _ => 500,
        };
        (code, failure("unlink()", bare(file), &error))
    })
}
fn no_turn(error: io::Error) -> Refusal {
    (500, format!("fcntl() failed ({})", cause(&error)))
}

fn make_folder(x: &mut Exchange) -> Result<Outcome> {
    have_no_body(x, "MKCOL with body is unsupported")?;
    let path = x.path.clone();
    if !path.ends_with(b"/") {
        return Err(x.refused(409, "MKCOL can create a collection only"));
    }
    let file = public_file(x, &path)?;
    let mode = folder_mode(x.settings().dav_access);
    Ok(begin(x, None, move |names| {
        let made = names.turn().map_err(no_turn).and_then(|_turn| {
            let made = DirBuilder::new().mode(mode).create(as_path(bare(&file)));
            made.map_err(|error| {
                let code = match error.kind() {
                    ErrorKind::AlreadyExists => 405,
                    ErrorKind::NotFound | ErrorKind::NotADirectory => 409,
                    ErrorKind::PermissionDenied => 403,
                    _ => 500,
                };
                (code, failure("mkdir()", bare(&file), &error))
            })
        });
        Done::new(made.map(|()| End::Created))
    }))
}

/// COPY and MOVE.
fn transfer(x: &mut Exchange, moves: bool) -> Result<Outcome> {
    have_no_body(x, "COPY and MOVE with body are unsupported")?;
    let to = destination(x)?;
    let path = x.path.clone();
    let is_folder = path.ends_with(b"/");
    if is_folder != to.ends_with(b"/") {
        let (path, to) = (shown(&path), shown(&to));
        let text = "should be either collections or non-collections";
        let text = format!("both URI \"{path}\" and \"Destination\" URI \"{to}\" {text}");
        return Err(x.refused(409, &text));
    }
    let depth = depth_field(x).map_err(|text| x.log(Level::Error, &text));
    let is_bare = match depth.ok() {
        Some(Depth::All) => false,
        Some(Depth::One) if !moves => true,
        _ if moves => return Err(x.refused(400, "\"Depth\" header must be infinity")),
        _ => return Err(x.refused(400, "\"Depth\" header must be 0 or infinity")),
    };
    let overwrites = match x.request.field("overwrite") {
        None | Some(b"T" | b"t") => true,
        Some(b"F" | b"f") => false,
        Some(word) => {
            let text = format!(
                "client sent invalid \"Overwrite\" header: \"{}\"",
                shown(word)
            );
            return Err(x.refused(400, &text));
        }
    };
    let (file, target) = (public_file(x, &path)?, public_file(x, &to)?);
    if is_folder {
        if moves && x.is_root(&path) {
            return Err(is_root(x, &file));
        }
        if x.is_root(&to) {
            return Err(is_root(x, &target));
        }
    }
    Ok(begin(x, None, move |names| {
        let ways = Ways {
            uris: [&path, &to],
            files: [&file, &target],
            from: as_path(bare(&file)),
            to: as_path(bare(&target)),
            is_folder,
            is_bare,
            moves,
            verb: if moves { "MOVE" } else { "COPY" },
            overwrites,
            names,
        };
        let mut notes = Vec::new();
        let end = ways.go(&mut notes);
        let notes = notes.into_iter().map(|text| (Level::Crit, text));
        Done {
            notes: notes.collect(),
            ..Done::new(end.map(|()| End::Empty(if is_folder { 201 } else { 204 })))
        }
    }))
}
/// The path that the client names as the other end. It is one on this server, and in the
/// location that the request is in: another one can have other rules, or files that another
/// server runs.
fn destination(x: &mut Exchange) -> Result<Vec<u8>> {
    let Some(field) = x.request.field("destination").map(<[u8]>::to_vec) else {
        return Err(x.refused(400, "client sent no \"Destination\" header"));
    };
    let name = shown(&field);
    let invalid = format!("client sent invalid \"Destination\" header: \"{name}\"");
    let path = match field.starts_with(b"/") {
        true => &field[..],
        false => {
            let scheme = [x.link.scheme(), b"://"].concat();
            let rest = field.strip_prefix(&scheme[..]).unwrap_or_default();
            let Some(slash) = rest.iter().position(|byte| *byte == b'/') else {
                return Err(x.refused(400, &invalid));
            };
            // The port is that of whoever stands before this server.
            let host = host_name(&rest[..slash]);
            if host.is_none() || host != x.request.host {
                let text = "is handled by different repository than the source URI";
                return Err(x.refused(400, &format!("\"Destination\" URI \"{name}\" {text}")));
            }
            &rest[slash..]
        }
    };
    let path = path.split(|byte| *byte == b'?').next().unwrap_or_default();
    let is_encoded = |at: usize| path[at] != b'%' || hex(&path[at + 1..]).is_some();
    let mut to = Vec::new();
    let is_whole = (0..path.len()).all(is_encoded);
    if is_whole && is_unsafe(&crate::request::decode(path)) {
        x.log(Level::Error, &format!("unsafe URI \"{name}\" was detected"));
        return Err(x.refused(400, &invalid));
    }
    if !is_whole || !decode_path(path, x.settings().merge_slashes, &mut to) {
        return Err(x.refused(400, &invalid));
    }
    if matches!(x.settings().root.strip, Strip::Whole) {
        let text = "COPY and MOVE have no other end in a location with a pattern and an alias";
        return Err(x.refused(403, text));
    }
    if !x.is_beside(&to) {
        let text = format!("\"Destination\" URI \"{name}\" is in another location");
        return Err(x.refused(403, &text));
    }
    Ok(to)
}

/// How much below a folder a request is about.
enum Depth {
    One,
    Children,
    All,
}
/// The error is what there is to say of a field that is none.
fn depth_field(x: &Exchange) -> std::result::Result<Depth, String> {
    Ok(match x.request.field("depth") {
        None | Some(b"infinity") => Depth::All,
        Some(b"0") => Depth::One,
        Some(b"1") => Depth::Children,
        Some(word) => {
            let word = shown(word);
            return Err(format!("client sent invalid \"Depth\" header: \"{word}\""));
        }
    })
}
fn have_no_body(x: &Exchange, text: &str) -> Result<()> {
    match x.request.body {
        Length::Nothing | Length::Bytes(0) => Ok(()),
        _ => Err(x.refused(415, text)),
    }
}
/// The file of a path, which is never one that the configuration does not have in mind.
fn file(x: &mut Exchange, path: &[u8]) -> Result<Vec<u8>> {
    let file = x.file_path(path);
    if x.is_outside(&file, path) {
        x.log_outside(&file);
        return Err(404);
    }
    Ok(file)
}
/// The file of a path that a client gives something, or takes something from. It cannot have a name of
/// what is not done yet, which whoever made it can still be writing.
fn public_file(x: &mut Exchange, path: &[u8]) -> Result<Vec<u8>> {
    let file = file(x, path)?;
    public(x, &file)?;
    Ok(file)
}
/// See whether a file has a name that others than this server can give.
pub fn public(x: &Exchange, file: &[u8]) -> Result<()> {
    let mut parts = file.split(|byte| *byte == b'/');
    if parts.any(|part| part.to_ascii_lowercase().starts_with(UNDONE)) {
        let text = format!("\"{}\" is a name that only this server gives", shown(file));
        return Err(x.refused(403, &text));
    }
    Ok(())
}
/// The name of a folder without the slashes behind it. A link by that name is the link itself.
fn bare(file: &[u8]) -> &[u8] {
    let slashes = file.iter().rev().take_while(|byte| **byte == b'/').count();
    &file[..file.len() - slashes]
}
fn folder_mode(mode: u32) -> u32 {
    // Whoever can read a folder can also go through it.
    mode | (mode & 0o444) >> 2
}
fn empty(status: u16) -> Reply {
    Reply {
        status,
        length: Some(0),
        ..Reply::default()
    }
}
fn is_folder() -> io::Error {
    io::Error::from_raw_os_error(21)
}
fn is_root(x: &Exchange, file: &[u8]) -> u16 {
    x.refused(403, &of_root(file))
}
fn of_root(file: &[u8]) -> String {
    let file = shown(file);
    format!("\"{file}\" is what root or alias names, and stays")
}
/// What to say of a file that is not there. A path through something that is no folder has a code of
/// its own.
fn not_found(file: &[u8], error: &io::Error, no_folder: u16) -> Refusal {
    let code = match error.kind() {
        ErrorKind::NotADirectory => no_folder,
        ErrorKind::PermissionDenied => 403,
        _ => 404,
    };
    (code, failure("lstat()", file, error))
}
fn not_created(file: &[u8], error: &io::Error, code: u16) -> Refusal {
    let (file, cause) = (shown(file), cause(error));
    let text = format!("\"{file}\" could not be created ({cause})");
    (code, text)
}

fn make_parents(file: &[u8], mode: u32) -> io::Result<()> {
    match as_path(file).parent() {
        Some(folder) if !folder.is_dir() => {
            DirBuilder::new().recursive(true).mode(mode).create(folder)
        }
        _ => Ok(()),
    }
}
/// Give a new file its mode and its time.
pub fn dress(file: &File, mode: u32, time: Option<SystemTime>) -> io::Result<()> {
    if let Some(time) = time {
        file.set_modified(time)?;
    }
    file.set_permissions(Permissions::from_mode(mode & 0o777))
}
/// Remove a file or a folder with all that is in it. A link goes, and what it leads to stays.
fn remove(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return fs::remove_file(path);
    }
    // A copy that is not done yet, and that needs no turn, can grow in there meanwhile.
    let is_full = |error: &io::Error| error.kind() == ErrorKind::DirectoryNotEmpty;
    let mut results = (0..100).map(|_| fs::remove_dir_all(path));
    let result = results.find(|result| !result.as_ref().is_err_and(is_full));
    result.unwrap_or(Err(ErrorKind::DirectoryNotEmpty.into()))
}

/// From where to where COPY or MOVE goes, and how.
struct Ways<'a> {
    /// Both ends as the client names them, as files, and without a slash behind them.
    uris: [&'a [u8]; 2],
    files: [&'a [u8]; 2],
    from: &'a Path,
    to: &'a Path,
    is_folder: bool,
    /// Whether a folder goes without what is in it.
    is_bare: bool,
    moves: bool,
    verb: &'a str,
    /// Whether it may take the place of something.
    overwrites: bool,
    names: &'a Names,
}
impl Ways<'_> {
    /// Copy or move. The notes are what else there is to say.
    fn go(&self, notes: &mut Vec<String>) -> Weighed<()> {
        let failed = |error: io::Error| self.failed(&error);
        if self.moves {
            let _turn = self.names.turn().map_err(failed)?;
            self.look()?;
            if !self.is_folder {
                make_parents(self.files[1], 0o700).map_err(failed)?;
            }
            let [from, to] = self.ends().map_err(failed)?;
            match self.put(&from, &to, notes) {
                Err(error) if error.kind() == ErrorKind::CrossesDevices => (),
                result => return result.map_err(failed),
            }
            can_go(&from)
                .and_then(|()| can_leave(&from))
                .map_err(failed)?;
        } else {
            self.look()?;
        }
        // A copy can take long, so it has no turn.
        let tree = Tree::new(self);
        let _turn = self.names.turn().map_err(failed)?;
        let old = self.look()?;
        self.finish(tree, old, notes).map_err(failed)
    }
    /// Give a copy its name, and end the source of a move. Before that, nothing else has changed.
    fn finish(
        &self,
        tree: io::Result<Tree>,
        old: Option<fs::Metadata>,
        notes: &mut Vec<String>,
    ) -> io::Result<()> {
        let ends = self.ends()?;
        let [from, to] = &ends;
        if self.moves {
            can_go(from)?;
            can_leave(from)?;
        }
        use ErrorKind::*;
        let of_change = [NotFound, NotADirectory, IsADirectory, InvalidInput];
        let mut tree = match tree {
            Ok(tree) if tree.ends == ends && tree.is_right().unwrap_or(false) => tree,
            Err(error) if !of_change.contains(&error.kind()) => return Err(error),
            // A client changed something meanwhile, which nobody can do now.
            tree => {
                drop(tree);
                let tree = Tree::new(self)?;
                if !tree.is_whole()? {
                    return Err(io::Error::other("another file has the name of the copy"));
                }
                tree
            }
        };
        notes.append(&mut tree.skipped);
        let new = tree.whole()?;
        // A copy has the rights that the file in its place had.
        if let Some(old) = old.filter(|old| old.is_file() && !self.moves && !self.is_folder) {
            fs::set_permissions(new, Permissions::from_mode(old.mode() & 0o777))?;
        }
        self.put(new, to, notes)?;
        match self.moves {
            true => remove(from),
            false => Ok(()),
        }
    }
    /// Both ends, each in its folder with no link on the way there. The path of one can lead through
    /// the other one, and to something else once that is replaced.
    fn ends(&self) -> io::Result<[PathBuf; 2]> {
        let end = |path: &Path| -> io::Result<PathBuf> {
            let folder = fs::canonicalize(folder_of(path))?;
            Ok(folder.join(path.file_name().unwrap_or_default()))
        };
        Ok([end(self.from)?, end(self.to)?])
    }
    /// See whether this can be, with both ends as they are now. The answer is what is at the other
    /// end.
    fn look(&self) -> Weighed<Option<fs::Metadata>> {
        let [path, to] = self.uris.map(shown);
        let old = match fs::symlink_metadata(self.to) {
            Ok(old) => Some(old),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(not_found(self.files[1], &error, 404)),
        };
        if let Some(old) = &old {
            if old.is_dir() && !self.is_folder {
                let verb = self.verb;
                let text = format!("\"{path}\" could not be {verb}ed to collection \"{to}\"");
                return Err((409, text));
            }
            if !self.overwrites {
                let error = io::Error::from_raw_os_error(17);
                return Err(not_created(bare(self.files[1]), &error, 412));
            }
        }
        let file = as_path(self.files[0]);
        let found = fs::symlink_metadata(file);
        let found = found.map_err(|error| not_found(self.files[0], &error, 404))?;
        // A copy is one of what a link leads to.
        if !self.is_folder && (found.is_dir() || !self.moves && file.is_dir()) {
            return Err((400, format!("\"{path}\" is collection")));
        }
        if !self.is_apart().map_err(|error| self.failed(&error))? {
            let [file, target] = self.files.map(shown);
            let text = format!("\"{file}\" and \"{target}\" are the same, or one is in the other");
            return Err((403, text));
        }
        Ok(old)
    }
    /// Whether neither end is the other one, or in it. A file can move to its own name, which
    /// changes nothing.
    fn is_apart(&self) -> io::Result<bool> {
        if !self.is_folder {
            let of = |path| {
                let found = fs::metadata(path).ok()?;
                Some((found.dev(), found.ino()))
            };
            let is_other = of(self.from).is_none_or(|from| Some(from) != of(self.to));
            return Ok(is_other || self.moves && self.from == self.to);
        }
        let [from, to] = self.ends()?;
        let is_apart = |from: &Path| !from.starts_with(&to) && !to.starts_with(from);
        // A link is in a folder too, wherever it leads.
        Ok(is_apart(&fs::canonicalize(self.from)?) && is_apart(&from))
    }
    /// Give something the name that it is to have. What had that name goes once this is done, and
    /// stays as it is where this fails.
    fn put(&self, new: &Path, to: &Path, notes: &mut Vec<String>) -> io::Result<()> {
        use ErrorKind::*;
        let of_old = [
            DirectoryNotEmpty,
            AlreadyExists,
            NotADirectory,
            IsADirectory,
        ];
        match fs::rename(new, to) {
            Err(error) if self.is_folder && of_old.contains(&error.kind()) => (),
            result => return result,
        }
        // Nothing brings back what is removed of a folder whose rest cannot go.
        can_go(to)?;
        // The old one takes the place of an empty one that is made for this.
        let path = unused(to.as_os_str().as_bytes());
        match fs::symlink_metadata(to)?.is_dir() {
            true => fs::create_dir(as_path(&path)),
            false => File::create_new(as_path(&path)).map(drop),
        }?;
        let empty = Held::new(path.clone(), id(as_path(&path))?, Some(self.names));
        fs::rename(to, empty.path())?;
        empty.leave();
        let old = as_path(&path);
        let result = fs::rename(new, to);
        if result.is_ok() {
            if let Err(error) = clear(old) {
                notes.push(failure("unlink()", &path, &error));
            }
        } else if let Err(error) = fs::rename(old, to) {
            let (name, aside) = (shown(self.files[1]), shown(&path));
            let text = format!("\"{name}\" stays as \"{aside}\" ({})", cause(&error));
            notes.push(text);
        }
        result
    }
    fn failed(&self, error: &io::Error) -> Refusal {
        let code = match error.kind() {
            ErrorKind::NotFound | ErrorKind::NotADirectory if self.is_folder => 404,
            ErrorKind::PermissionDenied if self.is_folder => 403,
            _ => 500,
        };
        let [file, target] = self.files.map(|file| shown(bare(file)));
        let (verb, cause) = (self.verb, cause(error));
        let text = format!("{verb} \"{file}\" to \"{target}\" failed ({cause})");
        (code, text)
    }
}

fn folder_of(path: &Path) -> &Path {
    let folder = path.parent().filter(|folder| *folder != Path::new(""));
    folder.unwrap_or(Path::new("."))
}
/// See whether the rights of the folder around something let it go. Out of a sticky one goes only what
/// this user has, unless the folder is this user's too.
fn can_leave(path: &Path) -> io::Result<()> {
    let (name, (_, user)) = (folder_of(path), bu_sys::user_ids());
    let folder = fs::metadata(name)?;
    let is_free = folder.mode() & 0o1000 == 0 || [0, folder.uid()].contains(&user);
    let entry = bu_sys::Entry { parent: None, name };
    match entry.is_writable() && (is_free || fs::symlink_metadata(path)?.uid() == user) {
        true => Ok(()),
        false => Err(ErrorKind::PermissionDenied.into()),
    }
}
/// See whether a folder can go with all that is in it, as far as its rights say.
fn can_go(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(path)? {
        let path = entry?.path();
        can_go(&path)?;
        can_leave(&path)?;
    }
    Ok(())
}

/// What tells whether something is still the same as before: its number, its kind, and its rights,
/// for all but a folder also its size and its times, and for a link where it leads. That is a text,
/// since two paths are equal with a slash behind one of them.
type Mark = ([u64; 4], [i64; 4], Option<OsString>);
fn mark(found: &fs::Metadata, leads_to: Option<PathBuf>) -> Mark {
    let (written, changed) = (found.mtime_nsec(), found.ctime_nsec());
    let mut times = [found.mtime(), written, found.ctime(), changed];
    let mut number = [found.dev(), found.ino(), found.mode().into(), found.len()];
    if found.is_dir() {
        (number[3], times) = (0, [0; 4]);
    }
    (number, times, leads_to.map(PathBuf::into_os_string))
}

/// Whether a file was written so short a time ago that another change can have the same time. Some
/// file systems count in steps of two seconds, and many in ticks of a few milliseconds.
fn is_fresh(found: &fs::Metadata) -> bool {
    const STEP: Duration = Duration::from_secs(2);
    let time = [found.modified(), changed(found)];
    let now = SystemTime::now();
    let ages = time
        .into_iter()
        .flatten()
        .map(|time| now.duration_since(time));
    // One in the future can be from any time.
    ages.into_iter()
        .any(|age| age.map_or(true, |age| age <= STEP))
}
fn changed(found: &fs::Metadata) -> io::Result<SystemTime> {
    let (seconds, rest) = (found.ctime(), found.ctime_nsec());
    let time = u64::try_from(seconds).ok().zip(u32::try_from(rest).ok());
    let time = time.map(|(seconds, rest)| Duration::new(seconds, rest));
    let time = time.and_then(|time| SystemTime::UNIX_EPOCH.checked_add(time));
    time.ok_or_else(|| ErrorKind::InvalidData.into())
}
/// Whether two files have the same bytes.
fn is_equal(one: &Path, other: &Path) -> io::Result<bool> {
    const PART: usize = 1 << 16;
    let files = [File::open(one)?, File::open(other)?];
    let [size, same] = [files[0].metadata()?.len(), files[1].metadata()?.len()];
    let mut parts = [vec![0; PART], vec![0; PART]];
    let mut at = 0;
    while at < size && size == same {
        let count = usize::try_from(size - at).unwrap_or(PART).min(PART);
        for (file, part) in files.iter().zip(&mut parts) {
            file.read_exact_at(&mut part[..count], at)?;
        }
        if parts[0][..count] != parts[1][..count] {
            return Ok(false);
        }
        at += count as u64;
    }
    Ok(size == same)
}

/// A copy of files and folders, by a name that goes away with it. A copy for a move has links as
/// they are, and any other one has what they lead to.
struct Tree<'a> {
    ways: &'a Ways<'a>,
    /// From where to where it is on its way, as `Ways::ends` has them.
    ends: [PathBuf; 2],
    new: Option<Held>,
    /// The folders around the present one, by which a link is found that leads back.
    around: Vec<(u64, u64)>,
    /// What there is to say of links that lead nowhere, which a copy goes without.
    skipped: Vec<String>,
    /// What was copied by its path, and the path of its copy, and what that is.
    copied: HashMap<PathBuf, (Mark, PathBuf, Id)>,
    /// The files among them that were written so short a time before that their times do not show
    /// whether they were written again.
    fresh: Vec<PathBuf>,
}
impl<'a> Tree<'a> {
    fn new(ways: &'a Ways) -> io::Result<Self> {
        let ends = ways.ends()?;
        let [from, to] = ends.clone();
        let mut tree = Self {
            ways,
            ends,
            new: None,
            around: Vec::new(),
            skipped: Vec::new(),
            copied: HashMap::new(),
            fresh: Vec::new(),
        };
        let new = unused(to.as_os_str().as_bytes());
        tree.copy(&from, as_path(&new))?;
        Ok(tree)
    }
    /// The copy as a whole.
    fn whole(&self) -> io::Result<&Path> {
        let new = self.new.as_ref().ok_or(ErrorKind::NotFound)?;
        Ok(new.path())
    }
    /// Whether all of it still has its names. A client can move the folder around it to another file
    /// system and back, and then a file has the name of the one that was written, with a part of it.
    fn is_whole(&self) -> io::Result<bool> {
        for (_, copy, made) in self.copied.values() {
            if id(copy)? != *made {
                return Ok(false);
            }
        }
        Ok(true)
    }
    /// Take note of what is copied now that the copy is there, and of what that is.
    fn note(&mut self, from: &Path, to: &Path, mark: Mark, made: Id) {
        let path = || to.as_os_str().as_bytes().into();
        let names = Some(self.ways.names);
        self.new
            .get_or_insert_with(|| Held::new(path(), made, names));
        self.copied.insert(from.into(), (mark, to.into(), made));
    }
    /// Whether the copy is still whole, and what it is to be: for a move all that is there, with
    /// nothing more in it, and else a folder if the request is about one, and only then.
    fn is_right(&self) -> io::Result<bool> {
        if !self.is_whole()? {
            return Ok(false);
        }
        if !self.ways.moves {
            return Ok(self.whole()?.is_dir() == self.ways.is_folder);
        }
        let mut count = 0;
        let mut left = vec![self.ends[0].clone()];
        while let Some(path) = left.pop() {
            let found = fs::symlink_metadata(&path)?;
            let leads_to = found.is_symlink().then(|| fs::read_link(&path));
            let mark = mark(&found, leads_to.transpose()?);
            if self.copied.get(&path).is_none_or(|known| known.0 != mark) {
                return Ok(false);
            }
            count += 1;
            if found.is_dir() {
                for entry in fs::read_dir(&path)? {
                    left.push(entry?.path());
                }
            }
        }
        for path in &self.fresh {
            let copy = self.copied.get(path).map(|known| &known.1);
            if !copy.is_some_and(|copy| is_equal(path, copy).unwrap_or(false)) {
                return Ok(false);
            }
        }
        Ok(count == self.copied.len())
    }
    /// Copy to a name that nothing has.
    fn copy(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        let found = match self.ways.moves {
            true => fs::symlink_metadata(from)?,
            false => fs::metadata(from)?,
        };
        if found.is_symlink() {
            let leads_to = fs::read_link(from)?;
            std::os::unix::fs::symlink(&leads_to, to)?;
            self.note(from, to, mark(&found, Some(leads_to)), id(to)?);
            return Ok(());
        }
        if found.is_dir() {
            return self.copy_folder(from, to, &found);
        }
        let mut options = OpenOptions::new();
        // One that has become a pipe meanwhile does not hold the server up.
        options
            .read(true)
            .custom_flags(bu_sys::OpenFlags::NONBLOCK as i32);
        let file = options.open(from)?;
        let found = file.metadata()?;
        if !found.is_file() {
            return Err(io::Error::other(format!("{from:?} is not a regular file")));
        }
        let mut options = OpenOptions::new();
        let new = options.write(true).create_new(true).mode(0o600).open(to)?;
        self.note(from, to, mark(&found, None), id_of(&new.metadata()?));
        if is_fresh(&found) {
            self.fresh.push(from.into());
        }
        io::copy(&mut &file, &mut &new)?;
        dress(&new, found.mode(), found.modified().ok())
    }
    fn copy_folder(&mut self, from: &Path, to: &Path, found: &fs::Metadata) -> io::Result<()> {
        let number = (found.dev(), found.ino());
        if self.around.contains(&number) {
            return Err(io::Error::other(format!(
                "{from:?} leads back to a folder around it"
            )));
        }
        DirBuilder::new().mode(0o700).create(to)?;
        self.note(from, to, mark(found, None), id(to)?);
        let new = File::open(to)?;
        if self.around.is_empty() {
            // The copy has no part in itself, by whatever link.
            let new = new.metadata()?;
            self.around.push((new.dev(), new.ino()));
        }
        self.around.push(number);
        let most = if self.ways.is_bare { 0 } else { usize::MAX };
        for entry in fs::read_dir(from)?.take(most) {
            let entry = entry?;
            // What another request has not done yet is no part of a copy. A move removes all that is
            // there, so it takes that along, as a rename does.
            if !self.ways.moves && entry.file_name().as_bytes().starts_with(UNDONE) {
                continue;
            }
            let path = entry.path();
            match self.copy(&path, &to.join(entry.file_name())) {
                Err(error)
                    if error.kind() == ErrorKind::NotFound && entry.file_type()?.is_symlink() =>
                {
                    self.skipped
                        .push(failure("stat()", path.as_os_str().as_bytes(), &error));
                }
                result => result?,
            }
        }
        self.around.pop();
        dress(&new, found.mode(), found.modified().ok())
    }
}

/// The system takes the lock from a process that dies with it.
#[test]
fn a_worker_that_dies_leaves_the_turn_to_others() {
    use bu_sys::{
        process,
        shell::{fork, wait, Fork},
    };
    use std::io::{Read, Write};
    let folder = std::env::temp_dir().join(format!("teapot-turn-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let names = Names::default();
    names
        .prepare(folder.join("pid").as_os_str().as_bytes())
        .unwrap();
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
    let (mut reports, mut report) = io::pipe().unwrap();
    let pid = match fork().unwrap() {
        Fork::Parent(pid) => pid,
        Fork::Child => {
            let _turn = names.turn();
            let _ = report.write_all(b"x");
            std::thread::sleep(Duration::from_secs(60));
            std::process::abort()
        }
    };
    reports.read_exact(&mut [0]).unwrap();
    let file = names.0.file.get().unwrap().as_fd();
    assert!(!bu_sys::accounts::try_lock_whole_file(file).unwrap());
    process::kill(pid, 9).unwrap();
    drop(names.turn().unwrap());
    wait(pid, true, false).unwrap();
    fs::remove_dir(folder).unwrap();
}

/// What other clients do while a copy is made counts as if it had come before, and nothing of it is
/// lost or taken for something else.
#[test]
fn what_came_meanwhile_counts() {
    let folder = std::env::temp_dir().join(format!("teapot-meanwhile-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    let (left, right) = (folder.join("left"), folder.join("right"));
    let (from, to, kept) = (left.join("from"), right.join("to"), folder.join("kept"));
    let write = |path: &Path, text: &str| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    // What is in a folder, with the text of each, or where it leads.
    fn all(folder: &Path) -> String {
        let entries = fs::read_dir(folder).unwrap();
        let mut texts: Vec<_> = entries.map(|entry| text(&entry.unwrap().path())).collect();
        texts.sort();
        texts.join(" ")
    }
    fn text(path: &Path) -> String {
        let name = path.file_name().unwrap().to_str().unwrap();
        match fs::read_link(path) {
            Ok(link) => format!("{name}>{}", link.display()),
            Err(_) if path.is_dir() => format!("{name}[{}]", all(path)),
            Err(_) => format!("{name}={}", fs::read_to_string(path).unwrap()),
        }
    }
    let names = Names::default();
    fs::create_dir_all(&folder).unwrap();
    let pid = folder.join("pid");
    names.prepare(pid.as_os_str().as_bytes()).unwrap();
    let [mut file, mut target] = [&from, &to].map(|path| path.display().to_string());
    // The end of a MOVE or a COPY behind what happens during the copy: the code, and both sides.
    let mut run = |is_folder, moves, overwrites, meanwhile: &dyn Fn()| {
        for name in [&mut file, &mut target] {
            name.truncate(name.trim_end_matches('/').len());
            name.push_str(if is_folder { "/" } else { "" });
        }
        fs::create_dir_all(&right).unwrap();
        let files = [file.as_bytes(), target.as_bytes()];
        let ways = Ways {
            uris: files,
            files,
            from: &from,
            to: &to,
            is_folder,
            is_bare: false,
            moves,
            verb: "",
            overwrites,
            names: &names,
        };
        let tree = Tree::new(&ways);
        meanwhile();
        let mut notes = Vec::new();
        let _turn = names.turn().unwrap();
        let old = ways.look();
        let finish = |old| ways.finish(tree, old, &mut notes);
        let result = old.and_then(|old| finish(old).map_err(|error| ways.failed(&error)));
        assert_eq!(notes, Vec::<String>::new());
        let code = result.map_or_else(|(code, _)| code, |()| 0);
        format!("{code}: {} | {}", all(&left), all(&right))
    };

    let file = || write(&from, "old");
    let tree = || write(&from.join("a/b"), "old");
    let link = |text: &str| std::os::unix::fs::symlink(text, &from).unwrap();
    let swap = || {
        fs::rename(&from, &kept).unwrap();
        fs::write(&from, "new").unwrap();
    };
    let back = || {
        fs::remove_file(&from).unwrap();
        fs::rename(&kept, &from).unwrap();
    };
    let more = || write(&to.join("x"), "new");
    let mut check = |name: &str, before: &dyn Fn(), meanwhile: &dyn Fn(), wanted: [&str; 2]| {
        let (is_folder, overwrites) = (name.contains('/'), !name.contains('F'));
        for (moves, wanted) in [true, false].into_iter().zip(wanted) {
            fs::create_dir_all(&left).unwrap();
            before();
            let got = run(is_folder, moves, overwrites, meanwhile);
            assert_eq!(got, wanted, "{name} {moves}");
            for path in [&left, &right, &kept] {
                let _ = remove(path);
            }
        }
    };
    let whole = ["0:  | to[a[b=old]]", "0: from[a[b=old]] | to[a[b=old]]"];
    check("", &file, &|| (), ["0:  | to=old", "0: from=old | to=old"]);
    check("/", &tree, &|| (), whole);
    // An upload to the other end stays with Overwrite: F, and with it a folder in a file's way.
    let new = || write(&to, "new");
    check("F", &file, &new, ["412: from=old | to=new"; 2]);
    check("/F", &tree, &more, ["412: from[a[b=old]] | to[x=new]"; 2]);
    check("/", &tree, &more, whole);
    check("", &file, &more, ["409: from=old | to[x=new]"; 2]);
    // One to the source goes along, and what is deleted there does not.
    let new = || write(&from, "new");
    check("", &file, &new, ["0:  | to=new", "0: from=new | to=old"]);
    let change = || {
        write(&from.join("c"), "new");
        remove(&from.join("a")).unwrap();
    };
    let changed = ["0:  | to[c=new]", "0: from[c=new] | to[a[b=old]]"];
    check("/", &tree, &change, changed);
    // A client deleted a part of the copy with the folder around it, which has more that stays.
    let cut = || {
        let copy = fs::read_dir(&right).unwrap().next().unwrap().unwrap();
        remove(&copy.path().join("a")).unwrap();
    };
    check("/", &tree, &cut, whole);
    // One moved that folder to another file system and back while a file in it was written, so another
    // one has its name, with the part that was there then.
    let away = || {
        let copy = fs::read_dir(&right).unwrap().next().unwrap().unwrap();
        fs::write(&kept, "o").unwrap();
        fs::rename(&kept, copy.path().join("a/b")).unwrap();
    };
    check("/", &tree, &away, whole);
    check("", &file, &|| remove(&from).unwrap(), ["404:  | "; 2]);
    // A name like those of this server can be that of a file from before. A move loses none.
    let named = || {
        tree();
        write(&from.join(".teapot-notes"), "old");
        write(&from.join("a/.teapot-1/x"), "old");
    };
    let wanted = [
        "0:  | to[.teapot-notes=old a[.teapot-1[x=old] b=old]]",
        "0: from[.teapot-notes=old a[.teapot-1[x=old] b=old]] | to[a[b=old]]",
    ];
    check("/", &named, &|| (), wanted);
    // Another file has the name only while it is copied. A file has that of a folder then, or from
    // then on, and a folder that of a file.
    let other = |before: &dyn Fn()| {
        before();
        swap();
    };
    let moved = ["0:  | to=old", "0: from=old | to=new"];
    check("", &|| other(&file), &back, moved);
    check("/", &|| other(&tree), &back, whole);
    check("/", &tree, &swap, ["404: from=new | "; 2]);
    let turn = || {
        remove(&from).unwrap();
        tree();
    };
    check("", &file, &turn, ["400: from[a[b=old]] | "; 2]);
    // A link led to a name without a slash while it was copied. A copy has the file.
    let short = || {
        write(&left.join("f"), "old");
        link("f");
    };
    let long = || {
        remove(&from).unwrap();
        link("f/");
    };
    let moved = ["0: f=old | to>f/", "0: f=old from>f/ | to=old"];
    check("", &short, &long, moved);

    // A copy that cannot be made changes nothing, and nothing of it stays.
    tree();
    let socket = from.join("s");
    // The path can be too long for one.
    if std::os::unix::net::UnixListener::bind(&socket).is_ok() {
        let got = run(true, true, true, &|| remove(&socket).unwrap());
        assert_eq!(got, "500: from[a[b=old]] | ");
    }
    // Neither does one whose source cannot go, or whose other end cannot. Only root can do it here.
    for shut in [&left, &from.join("a"), &to] {
        tree();
        more();
        fs::set_permissions(shut, Permissions::from_mode(0o555)).unwrap();
        let got = run(true, true, true, &|| ());
        let _ = fs::set_permissions(shut, Permissions::from_mode(0o755));
        assert!(
            got == "403: from[a[b=old]] | to[x=new]" || got == whole[0],
            "{got}"
        );
    }
    clear(&folder).unwrap();
}

/// The path of the source can lead through what a move replaces, and then to something else. That
/// is not what the move removes.
#[test]
fn a_move_removes_only_its_own_source() {
    use std::os::unix::fs::symlink;
    let folder = std::env::temp_dir().join(format!("teapot-source-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    let (dav, disk) = (folder.join("dav"), folder.join("disk"));
    let names = Names::default();
    for is_folder in [true, false] {
        // The source has a link to the uploads, or is one. They have a folder, or a file, by its name.
        let (upload, link, to, from) = match is_folder {
            true => (
                "uploads/release/kept",
                "release/remote",
                "current",
                "current/remote/release",
            ),
            false => ("uploads/release", "release", "remote", "remote/release"),
        };
        let (upload, link, to, from) = (
            dav.join(upload),
            disk.join(link),
            dav.join(to),
            dav.join(from),
        );
        for path in [&upload, &link] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
        }
        names
            .prepare(folder.join("pid").as_os_str().as_bytes())
            .unwrap();
        fs::write(&upload, "kept").unwrap();
        symlink(dav.join("uploads"), &link).unwrap();
        fs::create_dir_all(from.parent().unwrap().parent().unwrap()).unwrap();
        symlink(&disk, from.parent().unwrap()).unwrap();
        let slash = if is_folder { "/" } else { "" };
        let files = [&from, &to].map(|path| format!("{}{slash}", path.display()));
        let files = [files[0].as_bytes(), files[1].as_bytes()];
        let ways = Ways {
            uris: files,
            files,
            from: &from,
            to: &to,
            is_folder,
            is_bare: false,
            moves: true,
            verb: "",
            overwrites: true,
            names: &names,
        };
        let mut notes = Vec::new();
        let tree = Tree::new(&ways);
        let old = ways.look().map_err(|(code, _)| code).unwrap();
        ways.finish(tree, old, &mut notes).unwrap();
        assert_eq!(notes, Vec::<String>::new());
        assert_eq!(fs::read_to_string(&upload).unwrap(), "kept");
        let moved = if is_folder { to.join("remote") } else { to };
        assert_eq!(fs::read_link(moved).unwrap(), dav.join("uploads"));
        assert_eq!(fs::read_dir(&disk).unwrap().count(), 0);
        clear(&folder).unwrap();
    }
}
