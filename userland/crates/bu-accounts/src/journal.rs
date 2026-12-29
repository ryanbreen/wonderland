//! The journal of an account edit, and the recovery of an edit whose writer
//! stopped before the end.
//!
//! # The invariant
//!
//! The recovery copies are deleted only after a restore or a commit has been
//! verified by reading the published files back. Every other outcome keeps
//! every copy, takes no destructive step, and fails with a message that names
//! the journal directory. That holds for any error, for an unknown state of the
//! writer, and for unexpected file content. Recovery may refuse. It may never
//! guess. userland/crates/bu-shadow/src/commands/tests.rs injects the errors and the states.
//!
//! # The states
//!
//! A writer keeps its journal in a private directory under etc. It holds
//! `.pwd.lock` from before it creates that directory until after it removes it.
//! The holder of that lock therefore knows that the writer of any such directory
//! has stopped, and `reclaim` is the only code that ends a journal.
//!
//! The directory has exactly one state file. It is the first file there and the
//! last, and one rename takes it from each state to the next:
//!
//! | State file | Meaning | Recovery |
//! |---|---|---|
//! | `editing` | The writer had not replaced a database. | Check that each copy is the same as its database, and rename the file to `settled`. |
//! | `publishing` | The writer may have replaced a database. The file lists the saved files. | Put the originals back, verify them, and rename the file to `settled`. |
//! | `settled` | A commit, a restore, or that check was verified. | Delete the copies, and this file last. |
//!
//! # On FreeBSD
//!
//! The system's own programs know nothing of this journal, only the flock(2) of the files,
//! which ends with its holder. So after the loss of a writer they go on, and change files
//! that a set has replaced in part. Such a change stays. `finished-NAME` says that the set
//! had replaced that file: then the change came after the set, whose other files follow.
//! Without it the change came before, and the set is undone in the others.
//!
//! A home that moves is renamed before the first database changes. The file `moved`
//! says so from before that rename, and every recovery but that of `settled` gives
//! the home its old place again.
//!
//! A saved file gets its name when it is whole, so recovery has no use for a copy
//! that is cut short. A directory that is not empty and has no state file, or
//! that lacks any other file that its state implies, is a refusal.
use crate::store::{flush, keep_old};
use crate::{master, replace_set, Result};
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// Runs before each file operation, and again after one that changes a
/// directory. Tests use it to stop the writer or to return an I/O error.
pub type Hook<'a> = &'a mut dyn FnMut(&'static str) -> io::Result<()>;

/// The hook outside the tests.
pub fn no_hook(_: &'static str) -> io::Result<()> {
    Ok(())
}

fn failure(e: io::Error) -> String {
    bu_sys::errno::reason(&e)
}

/// Each is a link to the PID file of the writer that holds it.
const LOCKS: [&str; 4] = ["passwd.lock", "shadow.lock", "group.lock", "gshadow.lock"];
const PRIVATE: &str = ".account-edit-";
const ORIGINAL: &str = "original-";
const REPLACEMENT: &str = "replacement-";
/// A saved file that is not whole yet.
const PARTIAL: &str = "saving";
/// A lock file that is being replaced, before its name.
const STALE: &str = "stale-";
const PID: &str = "pid";
/// Before the name of a database that the set has replaced, on FreeBSD.
const FINISHED: &str = "finished-";
/// What an editor got to change, before its name. The copy that it changes has the name alone.
const SHOWN: &str = "shown-";
/// The old and the new place of a home, and which directory it is.
const MOVED: &str = "moved";
const EDITING: &str = "editing";
const PENDING: &str = "publishing";
const SETTLED: &str = "settled";

/// The databases, where the accounts are in shadow(5) and where they are in master.passwd(5).
fn databases(root: &Path) -> &'static [(&'static str, u32)] {
    match master::used(root) {
        true => &[(master::NAME, master::MODE), ("group", 0o644), ("subuid", 0o644), ("subgid", 0o644)],
        false => &TABLES,
    }
}
const TABLES: [(&str, u32); 6] = [
    ("shadow", 0o600),
    ("gshadow", 0o600),
    ("group", 0o644),
    ("passwd", 0o644),
    ("subuid", 0o644),
    ("subgid", 0o644),
];
/// Not every system has these, and few sets change them. The journal has a copy
/// of one only in a set that does, and takes its lock only then.
const RANGES: [(&str, &str); 2] = [("subuid", "subuid.lock"), ("subgid", "subgid.lock")];
/// The lock of one of those.
fn lock_of_range(name: &str) -> Option<&'static str> {
    RANGES.iter().find(|range| range.0 == name).map(|range| range.1)
}

/// The private directory of this process.
fn own(root: &Path) -> PathBuf {
    root.join("etc")
        .join(format!("{PRIVATE}{}", std::process::id()))
}

/// The copy of a database from before the set.
fn original(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{ORIGINAL}{name}"))
}

/// On FreeBSD, note that the set has replaced a file, or that the original is back. This is
/// a link, so that a full disk does not stop it. Without it, a lost set counts as undone.
pub(crate) fn finished(root: &Path, name: &str, done: bool) {
    let dir = own(root);
    let note = dir.join(format!("{FINISHED}{name}"));
    if master::used(root) {
        let _ = match done {
            true => fs::hard_link(dir.join(PID), note),
            false => fs::remove_file(note),
        };
    }
}

/// The new contents of a database that the set replaces.
fn replacement(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{REPLACEMENT}{name}"))
}

fn lookup(path: &Path, hook: Hook) -> Result<Option<fs::Metadata>> {
    match hook("look up").and_then(|()| fs::symlink_metadata(path)) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(failure(e)),
    }
}

fn list(dir: &Path, hook: Hook) -> Result<Vec<OsString>> {
    hook("list")
        .and_then(|()| fs::read_dir(dir))
        .and_then(|entries| entries.map(|e| e.map(|e| e.file_name())).collect())
        .map_err(failure)
}

fn sync(path: &Path, hook: Hook) -> Result<()> {
    hook("sync")
        .and_then(|()| flush(&File::open(path)?))
        .map_err(failure)
}

/// Remove a file that may be absent.
fn unlink(path: &Path, hook: Hook) -> Result<()> {
    match hook("unlink").and_then(|()| fs::remove_file(path)) {
        Ok(()) => hook("unlink").map_err(failure),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(failure(e)),
    }
}

/// A saved copy. Its directory is open to its owner only, so this does not check
/// who owns it: a set-user-ID command creates files in the group of its caller.
fn copy(path: &Path, hook: Hook) -> Result<Option<Vec<u8>>> {
    match lookup(path, hook)? {
        None => Ok(None),
        Some(m) if m.is_file() => hook("read")
            .and_then(|()| fs::read(path))
            .map(Some)
            .map_err(failure),
        Some(_) => Err("a saved copy is not a file".into()),
    }
}

fn published(root: &Path, name: &str, mode: u32, hook: Hook) -> Result<Option<Vec<u8>>> {
    hook("read").map_err(failure)?;
    read(root, name, mode)
}

const INCOMPLETE: &str = "the saved files are not those that the account journal lists";

struct Table {
    name: &'static str,
    mode: u32,
    now: Option<Vec<u8>>,
    original: Option<Vec<u8>>,
    replacement: Option<Vec<u8>>,
}
impl Table {
    /// Whether the file is neither as the set found it nor as the set wrote it.
    fn changed(&self) -> bool {
        self.now.is_some() && self.now != self.original && (self.replacement.is_none() || self.now != self.replacement)
    }
    /// Whether the set had replaced the file. A writer can be lost before it notes that, and then
    /// the lines that the set added to the file are still there.
    fn finished(&self, dir: &Path) -> bool {
        let lines = |text: &Option<Vec<u8>>| -> HashSet<Vec<u8>> {
            text.iter().flat_map(|text| text.split(|b| *b == b'\n').map(<[u8]>::to_vec)).collect()
        };
        let old = lines(&self.original);
        let added: Vec<_> = lines(&self.replacement).into_iter().filter(|line| !old.contains(line)).collect();
        let now = lines(&self.now);
        dir.join(format!("{FINISHED}{}", self.name)).exists()
            || !added.is_empty() && added.iter().all(|line| now.contains(line))
    }
}

/// Read the databases and both copies of each.
fn survey(root: &Path, dir: &Path, hook: Hook) -> Result<Vec<Table>> {
    let mut tables = Vec::new();
    for &(name, mode) in databases(root) {
        let original = copy(&original(dir, name), hook)?;
        let replacement = copy(&replacement(dir, name), hook)?;
        let apart = lock_of_range(name).is_some() && original.is_none() && replacement.is_none();
        tables.push(Table {
            name,
            mode,
            now: match apart {
                true => None,
                false => published(root, name, mode, hook)?,
            },
            original,
            replacement,
        });
    }
    Ok(tables)
}

/// What `publishing` says: the name and the length of each saved file.
fn listing(tables: &[Table]) -> Vec<u8> {
    let mut text = String::new();
    for t in tables {
        for (kind, bytes) in [(ORIGINAL, &t.original), (REPLACEMENT, &t.replacement)] {
            if let Some(bytes) = bytes {
                text += &format!("{kind}{} {}\n", t.name, bytes.len());
            }
        }
    }
    text.into_bytes()
}

/// The same as `survey`, for a set that may be published in part. It has each
/// saved file that the state file lists, and no other.
fn pending(root: &Path, dir: &Path, hook: Hook) -> Result<Vec<Table>> {
    let tables = survey(root, dir, hook)?;
    if copy(&dir.join(PENDING), hook)? != Some(listing(&tables)) {
        return Err(INCOMPLETE.into());
    }
    Ok(tables)
}

/// Why `open` does not have all of the locks.
#[derive(Debug, PartialEq, Eq)]
pub enum Unopened {
    /// Another program has the lock of a database.
    Busy {
        /// The name of the database under etc.
        database: &'static str,
        path: PathBuf,
        why: String,
    },
    Failed(String),
}
impl From<String> for Unopened {
    fn from(why: String) -> Self {
        Self::Failed(why)
    }
}

/// Create the private directory of this process, and take the four database
/// locks, without those of the subordinate IDs. The caller holds .pwd.lock, and
/// calls `reclaim` before it lets go.
pub fn open(root: &Path, hook: Hook) -> std::result::Result<PathBuf, Unopened> {
    let (etc, dir) = (root.join("etc"), own(root));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(failure)?;
    create(&dir.join(EDITING), b"", hook)?;
    sync(&dir, hook)?;
    let marker = dir.join(PID);
    create(
        &marker,
        format!("{}\n", std::process::id()).as_bytes(),
        hook,
    )?;
    for name in LOCKS {
        take(&dir, &etc, name)?;
    }
    Ok(dir)
}

/// Link the PID file to the name of a lock. The programs of shadow and an
/// administrator's own can have it. A lock whose process is gone is replaced.
fn take(dir: &Path, etc: &Path, name: &'static str) -> std::result::Result<(), Unopened> {
    let path = etc.join(name);
    match fs::hard_link(dir.join(PID), &path) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let database = name.trim_end_matches(".lock");
            let free = held(&path, &path).and_then(|()| supplant(dir, &path));
            free.map_err(|why| Unopened::Busy {
                database,
                path: etc.join(database),
                why,
            })
        }
        linked => linked.map_err(|e| {
            Unopened::Failed(format!("cannot acquire {name}: {}", bu_sys::errno::reason(&e)))
        }),
    }
}

/// Put a link to the PID file in the place of a stale lock. Another program can
/// do the same since `held` looked, and an unlink would then remove its lock. So
/// this exchanges the two names and looks at what was there. A live lock goes back,
/// after the loss of this process too, so the file here has the name of its lock.
fn supplant(dir: &Path, path: &Path) -> Result<()> {
    let old = displaced(dir, path);
    let marker = dir.join(PID);
    fs::hard_link(&marker, &old).map_err(failure)?;
    let taken = match bu_sys::storage::exchange(&old, path) {
        // Such as UFS of FreeBSD.
        Err(e) if matches!(e.kind(), io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput) => {
            fs::remove_file(&old).map_err(failure)?;
            return supplant_stepwise(dir, path);
        }
        swapped => swapped,
    };
    let taken = taken
        .map_err(|e| format!("cannot replace lock {}: {}", path.display(), failure(e)))
        .and_then(|()| held(&old, path));
    if taken.is_err() {
        let marker = fs::symlink_metadata(marker).map_err(failure)?;
        give_back(dir, path, &marker, &mut no_hook)?;
    }
    fs::remove_file(&old).map_err(failure)?;
    taken
}

/// The same on a file system that cannot exchange two names. The lock is away for a
/// moment. No program that takes .pwd.lock can use that, as this process has it, and
/// a program without it finds its own lock here and gets it back. The file has a name
/// of its own, by which `give_back` knows what is missing after the loss of this process.
fn supplant_stepwise(dir: &Path, path: &Path) -> Result<()> {
    let old = away(dir, path);
    let marker = dir.join(PID);
    let failed = |e| format!("cannot replace lock {}: {}", path.display(), failure(e));
    fs::rename(path, &old).map_err(failed)?;
    let free = held(&old, path);
    let put = if free.is_ok() { &marker } else { &old };
    let linked = fs::hard_link(put, path).map_err(failed);
    fs::remove_file(&old).map_err(failure)?;
    free.and(linked)
}

/// Where the lock file at `path` is while it is being replaced.
fn displaced(dir: &Path, path: &Path) -> PathBuf {
    let mut name = OsString::from(STALE);
    name.push(path.file_name().unwrap_or_default());
    dir.join(name)
}

/// Where it is while its place is empty.
fn away(dir: &Path, path: &Path) -> PathBuf {
    let mut name = OsString::from(format!("{STALE}away-"));
    name.push(path.file_name().unwrap_or_default());
    dir.join(name)
}

/// Put a displaced lock back in the place of the PID file, unless its program is
/// gone. When another file is there, or none, that program has let go of the lock
/// already. The answer is whether the lock is back.
fn give_back(dir: &Path, path: &Path, marker: &fs::Metadata, hook: Hook) -> Result<bool> {
    // Here nobody can tell whether the program let go of its lock while that was away.
    // Until the program ends, the lock counts.
    let gone = away(dir, path);
    if lookup(&gone, hook)?.is_some() && held(&gone, path).is_err() && lookup(path, hook)?.is_none() {
        hook("rename")
            .and_then(|()| fs::hard_link(&gone, path))
            .map_err(failure)?;
        return Ok(true);
    }
    let old = displaced(dir, path);
    if lookup(&old, hook)?.is_none()
        || linked(&old, marker, hook)?
        || held(&old, path).is_ok()
        || !linked(path, marker, hook)?
    {
        return Ok(false);
    }
    hook("rename")
        .and_then(|()| bu_sys::storage::exchange(&old, path))
        .map_err(failure)?;
    Ok(true)
}

/// Fails unless the lock is that of a process that is gone. A file that names
/// no process may be anyone's, so it stays. Messages have the name `shown`.
fn held(path: &Path, shown: &Path) -> Result<()> {
    let shown = shown.display();
    if !fs::symlink_metadata(path).map_err(failure)?.is_file() {
        return Err(format!("lock {shown} is not a file"));
    }
    let mut text = Vec::new();
    File::open(path)
        .and_then(|f| f.take(32).read_to_end(&mut text))
        .map_err(failure)?;
    if text.is_empty() {
        return Err(format!("existing lock file {shown} without a PID"));
    }
    let digits = std::str::from_utf8(&text).ok().filter(|t| t.bytes().all(|b| b.is_ascii_digit()));
    match digits.and_then(|t| t.parse::<i32>().ok()).filter(|pid| *pid > 0) {
        None => Err(format!(
            "existing lock file {shown} with an invalid PID '{}'",
            text.escape_ascii()
        )),
        // A number that this process has now was another's when the lock was made.
        Some(pid) if pid as u32 == std::process::id() || gone(pid) => Ok(()),
        Some(pid) => Err(format!("lock {shown} already used by PID {pid}")),
    }
}

/// Whether kill(2) finds no such process.
fn gone(pid: i32) -> bool {
    bu_sys::process::kill(pid, 0).is_err_and(|e| e.raw_os_error() == Some(bu_sys::errno::ESRCH))
}

fn create(path: &Path, bytes: &[u8], hook: Hook) -> Result<()> {
    hook("create").map_err(failure)?;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(failure)?;
    f.write_all(bytes)
        .and_then(|()| flush(&f))
        .map_err(failure)
}

/// Write a file under another name, and rename it when it is whole.
fn save(dir: &Path, path: &Path, bytes: &[u8], hook: Hook) -> Result<()> {
    let partial = dir.join(PARTIAL);
    create(&partial, bytes, hook)?;
    rename(&partial, path, hook)
}

fn rename(from: &Path, to: &Path, hook: Hook) -> Result<()> {
    hook("rename")
        .and_then(|()| fs::rename(from, to))
        .and_then(|()| hook("rename"))
        .map_err(failure)
}

/// Save the databases and the new contents before the first rename of a set.
/// The copies are on the disk before the new contents are, and those before
/// `publishing`. That file and the directory are there before a database changes.
pub fn begin(
    root: &Path,
    writes: &[(&str, u32, Vec<u8>, Vec<u8>)],
    hook: Hook,
) -> std::result::Result<(), Unopened> {
    let dir = own(root);
    // An earlier set of this process has put a new file in the place of a locked one.
    master::lock(root).map_err(Unopened::Failed)?;
    for (_, lock) in RANGES.iter().filter(|range| writes.iter().any(|w| w.0 == range.0)) {
        take(&dir, &root.join("etc"), lock)?;
    }
    save_set(root, &dir, writes, hook).map_err(Unopened::Failed)
}

fn save_set(
    root: &Path,
    dir: &Path,
    writes: &[(&str, u32, Vec<u8>, Vec<u8>)],
    hook: Hook,
) -> Result<()> {
    let mut tables = Vec::new();
    for &(name, mode) in databases(root) {
        let write = writes.iter().find(|w| w.0 == name);
        let new = write.map(|w| w.2.clone());
        let range = lock_of_range(name).is_some();
        if range && new.is_none() {
            continue;
        }
        let now = published(root, name, mode, hook)?;
        // The new contents were made of these, maybe before their lock was taken.
        let made = write.is_some() && (range || master::used(root));
        if made && now.as_ref() != write.map(|w| &w.3) {
            return Err(format!("{name} changed in the meantime"));
        }
        let optional = matches!(name, "shadow" | "gshadow");
        if now.is_none() && (!optional || new.is_some()) {
            return Err(format!("missing {name}"));
        }
        tables.push(Table {
            name,
            mode,
            original: now.clone(),
            now,
            replacement: new,
        });
    }
    for t in &tables {
        if let Some(bytes) = &t.original {
            save(dir, &original(dir, t.name), bytes, hook)?
        }
    }
    sync(dir, hook)?;
    for t in &tables {
        if let Some(bytes) = &t.replacement {
            save(dir, &replacement(dir, t.name), bytes, hook)?
        }
    }
    save(dir, &dir.join(EDITING), &listing(&tables), hook)?;
    sync(dir, hook)?;
    rename(&dir.join(EDITING), &dir.join(PENDING), hook)?;
    sync(dir, hook)?;
    sync(&root.join("etc"), hook)
}

/// Keep the published set, if the databases read back as intended. Before this
/// returns, the loss of the writer leads to the original files.
pub fn commit(root: &Path, hook: Hook) -> Result<()> {
    let dir = own(root);
    for t in pending(root, &dir, hook)? {
        // Somebody without a lock may have changed a file since, and that stays.
        if t.changed() && t.finished(&dir) {
            continue;
        }
        if t.now != t.replacement.or(t.original) {
            return Err(format!("{} is not as it was written", t.name));
        }
    }
    settle(&dir, PENDING, hook)
}

/// After a commit, keep each database that the set replaced as `NAME-`. The copies
/// have no other use then. The answer is what could not be kept, which does not
/// undo the set.
pub fn keep_originals(root: &Path) -> Vec<String> {
    let dir = own(root);
    let replaced = databases(root).iter().filter(|(name, _)| replacement(&dir, name).exists());
    let kept = replaced.map(|(name, mode)| {
        keep_old(&root.join("etc"), name, *mode, &original(&dir, name))
            .map_err(|why| format!("the old {name} is not kept as {name}-: {why}"))
    });
    kept.filter_map(|kept| kept.err()).collect()
}

/// Before the home of an account moves, say where from and where to. Both are below
/// `root`. Until a commit, the loss of the writer leads to the old place.
pub fn moving(root: &Path, from: &Path, to: &Path) -> Result<()> {
    let (dir, m) = (own(root), fs::symlink_metadata(from).map_err(failure)?);
    let mut text = format!("{} {}", m.dev(), m.ino()).into_bytes();
    for place in [from, to] {
        let place = place.strip_prefix(root).map_err(|_| "a home outside of the root directory")?;
        text.push(0);
        text.extend(place.as_os_str().as_bytes());
    }
    save(&dir, &dir.join(MOVED), &text, &mut no_hook)?;
    sync(&dir, &mut no_hook)
}

/// Before an old home is removed, make sure that the loss of the system cannot
/// lead to the originals, which name that home.
pub fn committed(root: &Path) -> Result<()> {
    sync(&own(root), &mut no_hook)
}

/// Give a home that a lost writer moved its old place again. One that somebody has
/// put elsewhere since, or whose old place is taken, stays where it is. The answer
/// says so where the account may have no home now.
fn move_back(root: &Path, dir: &Path, hook: Hook) -> Result<Option<String>> {
    let Some(text) = copy(&dir.join(MOVED), hook)? else {
        return Ok(None);
    };
    let mut fields = text.split(|b| *b == 0).map(<[u8]>::to_vec).map(OsString::from_vec);
    let (Some(id), Some(from), Some(to)) = (fields.next(), fields.next(), fields.next()) else {
        return Err("the account journal has a damaged place of a home".into());
    };
    let (from, to) = (root.join(from), root.join(to));
    let same = |m: &fs::Metadata| m.is_dir() && id == *format!("{} {}", m.dev(), m.ino()).as_str();
    let state = match (lookup(&from, hook)?, lookup(&to, hook)?) {
        // It had not moved.
        (Some(_), None) => return Ok(None),
        (None, Some(home)) if same(&home) => {
            rename(&to, &from, hook)?;
            for place in [&from, &to] {
                sync(place.parent().unwrap_or(root), hook)?;
            }
            return Ok(None);
        }
        // A copy to another file system, or a name that was taken since.
        (Some(_), Some(_)) => "both exist, and the account has the first",
        // The number of a device can change when the system starts.
        (None, Some(_)) => "the account has the first, but only the second exists",
        (None, None) => "neither exists, or its file system is not mounted",
    };
    let (from, to) = (from.display(), to.display());
    Ok(Some(format!("an edit that did not end was moving the home {from} to {to}: {state}")))
}

/// Do that, and say what is left to do by hand.
fn give_home_back(root: &Path, dir: &Path, hook: Hook) -> Result<()> {
    if let Some(why) = move_back(root, dir, hook)? {
        let tool = std::env::args_os().next().unwrap_or_default();
        let tool = Path::new(&tool).file_name().unwrap_or_default();
        bu_sys::eprintln!("{}: warning: {why}", tool.display());
    }
    Ok(())
}

/// Only for a commit, a restore, or a check that was just verified. One rename
/// decides it.
fn settle(dir: &Path, state: &str, hook: Hook) -> Result<()> {
    rename(&dir.join(state), &dir.join(SETTLED), hook)
}

/// Whether a path is a link to the PID file.
fn linked(path: &Path, marker: &fs::Metadata, hook: Hook) -> Result<bool> {
    let found = lookup(path, hook)?;
    Ok(found.is_some_and(|m| (m.dev(), m.ino()) == (marker.dev(), marker.ino())))
}

/// Whether the four lock files are still links to the PID file, and also that of
/// each other database that the journal has a copy of. If one is not, someone
/// removed it, or another program has that lock and the staged files.
fn holds_locks(root: &Path, dir: &Path, hook: Hook) -> Result<bool> {
    let Some(marker) = lookup(&dir.join(PID), hook)? else {
        return Ok(false);
    };
    let mut locks = LOCKS.to_vec();
    for (name, lock) in RANGES {
        if lookup(&original(dir, name), hook)?.is_some() {
            locks.push(lock);
        }
    }
    for name in locks {
        if !linked(&root.join("etc").join(name), &marker, hook)? {
            return Ok(false);
        }
    }
    Ok(true)
}

const UNLOCKED: &str = "a lock file of a lost edit is missing";

/// Put back the databases that a lost writer replaced. Anything that this does
/// not account for is a refusal, before the first change.
fn restore(root: &Path, dir: &Path, hook: Hook) -> Result<()> {
    let mut writes = Vec::new();
    let tables = pending(root, dir, hook)?;
    let shared = master::used(root);
    if shared && tables.iter().any(|t| t.changed() && t.finished(dir)) {
        return complete(root, dir, tables, hook);
    }
    for t in tables {
        if shared && t.changed() {
            continue;
        }
        // The lost writer may not have come to what is made of the file.
        if t.now == t.original && (t.name != master::NAME || t.replacement.is_none()) {
            continue;
        }
        match (t.now, t.original, t.replacement) {
            (Some(now), Some(original), _) if now == original => {
                writes.push((t.name, t.mode, original, now))
            }
            (Some(now), Some(original), Some(new)) if now == new => {
                writes.push((t.name, t.mode, original, now))
            }
            _ => return Err(format!("{} changed after a lost edit", t.name)),
        }
    }
    if !holds_locks(root, dir, hook)? {
        return Err(UNLOCKED.into());
    }
    scratch(root, dir, hook)?;
    replace_set(root, &writes, &mut || hook("publish").map_err(failure))?;
    for t in pending(root, dir, hook)? {
        if t.now != t.original && !(shared && t.changed()) {
            return Err(format!("{} is not as it was restored", t.name));
        }
        if t.now.is_some() {
            // An administrator, or an earlier attempt, may have put it back.
            sync(&root.join("etc").join(t.name), hook)?;
        }
    }
    sync(&root.join("etc"), hook)?;
    give_home_back(root, dir, hook)?;
    settle(dir, PENDING, hook)
}

/// Another program has built on the set of a lost writer, so what is left of the set is done.
fn complete(root: &Path, dir: &Path, tables: Vec<Table>, hook: Hook) -> Result<()> {
    if !holds_locks(root, dir, hook)? {
        return Err(UNLOCKED.into());
    }
    scratch(root, dir, hook)?;
    let left = |t: Table| match (t.now, t.original, t.replacement) {
        (Some(now), Some(original), Some(new)) if now == original => Some((t.name, t.mode, new, now)),
        _ => None,
    };
    let writes: Vec<_> = tables.into_iter().filter_map(left).collect();
    replace_set(root, &writes, &mut || hook("publish").map_err(failure))?;
    sync(&root.join("etc"), hook)?;
    settle(dir, PENDING, hook)
}

/// `editing` says that the writer had not replaced a database. It makes
/// the copies in the order of `databases`, and the new contents after them. So each
/// table up to the last copy must be the same as its copy, and with new contents
/// that is the last table. A refusal comes before the first change.
fn unused(root: &Path, dir: &Path, names: &[OsString], hook: Hook) -> Result<()> {
    let locked = holds_locks(root, dir, hook)?;
    // Any other file came after the locks.
    let early = |name: &&OsString| {
        *name == EDITING || *name == PID || name.as_encoded_bytes().starts_with(STALE.as_bytes())
    };
    if !locked && !names.iter().all(|name| early(&name)) {
        return Err(UNLOCKED.into());
    }
    let any = |kind: &str| {
        let mut names = names.iter().map(|name| name.as_encoded_bytes());
        names.any(|name| name.starts_with(kind.as_bytes()))
    };
    let list = copy(&dir.join(EDITING), hook)?.ok_or(STATELESS)?;
    // On FreeBSD another program may have changed a file since, and that stays.
    if (any(ORIGINAL) || any(REPLACEMENT) || !list.is_empty()) && !master::used(root) {
        let tables = survey(root, dir, hook)?;
        if !list.is_empty() && list != listing(&tables) {
            return Err(INCOMPLETE.into());
        }
        let saved = if any(REPLACEMENT) {
            tables.len()
        } else {
            let last = tables.iter().rposition(|t| t.original.is_some());
            last.map_or(0, |last| last + 1)
        };
        for t in &tables[..saved] {
            if t.original.is_none() && t.now.is_some() {
                return Err(format!("the saved copy of {} is missing", t.name));
            }
            if t.now != t.original {
                return Err(format!("{} is not the same as its saved copy", t.name));
            }
        }
    }
    if locked {
        scratch(root, dir, hook)?;
        give_home_back(root, dir, hook)?;
    }
    settle(dir, EDITING, hook)
}

/// Delete a settled journal.
fn discard(root: &Path, dir: &Path, hook: Hook) -> Result<()> {
    let etc = root.join("etc");
    sync(dir, hook)?;
    if let Some(marker) = lookup(&dir.join(PID), hook)? {
        for name in LOCKS.into_iter().chain(RANGES.map(|range| range.1)) {
            let path = etc.join(name);
            if !give_back(dir, &path, &marker, hook)? && linked(&path, &marker, hook)? {
                unlink(&path, hook)?
            }
        }
        sync(&etc, hook)?;
    }
    keep_edited(root, dir, hook)?;
    for name in list(dir, hook)? {
        let path = dir.join(&name);
        if name == SETTLED {
            continue;
        }
        // An editor can leave a directory.
        if lookup(&path, hook)?.is_some_and(|m| m.is_dir()) {
            hook("unlink")
                .and_then(|()| fs::remove_dir_all(&path))
                .map_err(failure)?
        } else {
            unlink(&path, hook)?
        }
    }
    sync(dir, hook)?;
    unlink(&dir.join(SETTLED), hook)?;
    remove_empty(dir, hook)
}

/// Before an editor gets a copy, note what it holds. Until `accepted`, a copy that somebody
/// has changed is not lost with the journal, whatever happens.
pub fn shown(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    create(&dir.join(format!("{SHOWN}{name}")), bytes, &mut no_hook)
}
/// What was edited is in the databases, or it changes nothing.
pub fn accepted(dir: &Path, names: &[&str]) -> Result<()> {
    names.iter().try_for_each(|name| unlink(&dir.join(format!("{SHOWN}{name}")), &mut no_hook))
}

/// Give each edited copy that did not become a database a place beside it, and say where.
/// It is renamed, which also works on a disk that is full.
fn keep_edited(root: &Path, dir: &Path, hook: Hook) -> Result<()> {
    let etc = root.join("etc");
    let mut files = list(dir, hook)?;
    files.sort_unstable();
    for file in files {
        let Some(name) = file.to_str().and_then(|file| file.strip_prefix(SHOWN)) else {
            continue;
        };
        let edited = dir.join(name);
        let is_file = lookup(&edited, hook)?.is_some_and(|m| m.is_file());
        if is_file && copy(&edited, hook)? != copy(&dir.join(&file), hook)? {
            let mut kept = format!("{name}.edited");
            for number in 2.. {
                if lookup(&etc.join(&kept), hook)?.is_none() {
                    break;
                }
                kept = format!("{name}.edited-{number}");
            }
            let private = std::os::unix::fs::PermissionsExt::from_mode(0o600);
            fs::set_permissions(&edited, private).map_err(failure)?;
            rename(&edited, &etc.join(&kept), hook)?;
            sync(&etc, hook)?;
            let tool = std::env::args_os().next().unwrap_or_default();
            let tool = Path::new(&tool).file_name().unwrap_or_default();
            let place = etc.join(&kept);
            // Another root can be named from here, and so can the file then.
            let here = std::env::current_dir().ok().filter(|here| here.parent().is_some());
            let place = here.and_then(|here| place.strip_prefix(here).ok()).unwrap_or(&place);
            bu_sys::eprintln!("{}: the edited copy is kept in {}", tool.display(), place.display());
        }
        unlink(&dir.join(&file), hook)?;
    }
    Ok(())
}

fn remove_empty(dir: &Path, hook: Hook) -> Result<()> {
    match hook("unlink").and_then(|()| fs::remove_dir(dir)) {
        Ok(()) => Ok(()),
        // BreenFS refuses a directory that another process has open, such as a
        // listing of /etc. It stays empty, and a later writer removes it.
        Err(e) if e.kind() == io::ErrorKind::ResourceBusy && list(dir, hook)?.is_empty() => Ok(()),
        Err(e) => Err(failure(e)),
    }
}

const STATELESS: &str = "the account journal does not have one state file";

/// The directory listing gives the state. A lookup that misses a file cannot
/// turn one state into another.
fn recover(root: &Path, dir: &Path, hook: Hook) -> Result<()> {
    if !lookup(dir, hook)?.is_some_and(|m| m.is_dir()) {
        return Err("the account journal is not a directory".into());
    }
    let names = list(dir, hook)?;
    if names.is_empty() {
        return remove_empty(dir, hook);
    }
    match [EDITING, PENDING, SETTLED].map(|state| names.iter().any(|name| name == state)) {
        [true, false, false] => unused(root, dir, &names, hook)?,
        [false, true, false] => restore(root, dir, hook)?,
        [false, false, true] => {}
        _ => return Err(STATELESS.into()),
    }
    discard(root, dir, hook)
}

/// Whether this is the private directory of a writer. Another spelling of a number
/// is not a name that one uses.
fn is_private(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix(PRIVATE))
        .is_some_and(|pid| pid.parse::<u32>().is_ok_and(|n| n.to_string() == pid))
}

/// Whether a writer stopped, or is, in the middle of a set. The databases can then
/// be of two sets until `reclaim`. One that only edits has changed none.
pub fn unfinished(root: &Path) -> bool {
    let etc = root.join("etc");
    list(&etc, &mut no_hook).is_ok_and(|names| {
        names.iter().any(|name| {
            is_private(name) && fs::symlink_metadata(etc.join(name).join(EDITING)).is_err()
        })
    })
}

/// Under .pwd.lock, end the journal of each writer that stopped. `Lock` calls
/// this before its holder reads a database. After an error the caller must not
/// edit one. A later call starts again from the state on the disk.
pub fn reclaim(root: &Path, hook: Hook) -> Result<()> {
    let etc = root.join("etc");
    let context = |dir: &Path, e| {
        let dir = dir.as_os_str();
        match dir.to_str() {
            Some(dir) => format!("{e}; the account journal is in {dir}"),
            None => {
                let dir = dir.as_encoded_bytes().escape_ascii();
                format!("{e}; the account journal is in {dir}")
            }
        }
    };
    let names = list(&etc, hook).map_err(|e| context(&etc.join(format!("{PRIVATE}*")), e))?;
    for name in names {
        if is_private(&name) {
            let dir = etc.join(name);
            recover(root, &dir, hook).map_err(|e| context(&dir, e))?;
        }
    }
    Ok(())
}

/// Under .pwd.lock and the four others, remove the staged files of a lost writer.
/// Those of the subordinate IDs are another program's, unless it had their lock.
fn scratch(root: &Path, dir: &Path, hook: Hook) -> Result<()> {
    let etc = root.join("etc");
    let marker = lookup(&dir.join(PID), hook)?;
    for &(name, _) in databases(root) {
        if let (Some(lock), Some(marker)) = (lock_of_range(name), &marker) {
            if !linked(&etc.join(lock), marker, hook)? {
                continue;
            }
        }
        unlink(&etc.join(format!("{name}+")), hook)?
    }
    match master::used(root) {
        true => master::clear(&etc.join(master::BUILD)),
        false => Ok(()),
    }
}

/// The bytes of a file under etc, if it exists with this mode and a safe owner. Where the
/// accounts are in master.passwd(5), passwd and shadow are what an edit sees of that.
pub fn read(root: &Path, name: &str, mode: u32) -> Result<Option<Vec<u8>>> {
    if matches!(name, "passwd" | "shadow") && master::used(root) {
        return master::part(root, name);
    }
    let path = root.join("etc").join(name);
    let m = match fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(failure(e)),
    };
    let uid = bu_sys::user_ids().1;
    let exact = m.is_file()
        && m.uid() == uid
        && (uid != 0 || m.gid() == 0)
        && m.nlink() == 1
        && m.mode() & 0o7777 == mode;
    if !exact && !crate::store::readable_secret(name, mode, &m, uid) {
        return Err(format!(
            "unsafe {name} ownership, type, link count, or mode"
        ));
    }
    let mut file = File::open(path).map_err(failure)?;
    let opened = file.metadata().map_err(failure)?;
    if (m.dev(), m.ino()) != (opened.dev(), opened.ino()) {
        return Err("account database changed".into());
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(failure)?;
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Another program can replace a stale lock after `take` looked at it.
    #[test]
    fn a_lock_that_came_meanwhile_goes_back() {
        let dir = std::env::temp_dir().join(format!("bu-accounts-lock-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("passwd.lock");
        fs::write(dir.join(PID), "own").unwrap();
        for replace in [supplant, supplant_stepwise] {
            // Process 1 always runs. The other number is over the kernel's limit.
            fs::write(&path, "1").unwrap();
            let theirs = fs::metadata(&path).unwrap().ino();
            let why = replace(&dir, &path).unwrap_err();
            assert_eq!(why, format!("lock {} already used by PID 1", path.display()));
            assert_eq!(fs::metadata(&path).unwrap().ino(), theirs);
            assert!(!displaced(&dir, &path).exists());
            fs::write(&path, "2147483646").unwrap();
            replace(&dir, &path).unwrap();
            assert_eq!(fs::read(&path).unwrap(), b"own");
            assert!(!displaced(&dir, &path).exists());
            fs::remove_file(&path).unwrap();
        }
        fs::remove_dir_all(dir).unwrap();
    }

    /// A home that does not get its old place again must not be lost in silence.
    #[test]
    fn a_home_that_cannot_go_back_is_named() {
        let root = std::env::temp_dir().join(format!("bu-accounts-home-{}", std::process::id()));
        let (dir, from, to) = (root.join("journal"), root.join("home/ann"), root.join("srv/ann"));
        let named = |id: &str| {
            fs::write(dir.join(MOVED), format!("{id}\0home/ann\0srv/ann")).unwrap();
            let why = move_back(&root, &dir, &mut no_hook).unwrap();
            why.map(|why| why.rsplit_once(": ").unwrap().1.to_string())
        };
        for new in [&dir, &root.join("home"), &to] {
            fs::create_dir_all(new).unwrap();
        }
        let m = fs::metadata(&to).unwrap();
        let (id, restarted) = (
            format!("{} {}", m.dev(), m.ino()),
            format!("{} {}", m.dev() + 1, m.ino()),
        );
        let only_second = "the account has the first, but only the second exists";
        assert_eq!(named(&restarted).as_deref(), Some(only_second));
        assert!(to.exists() && !from.exists());
        assert_eq!(named(&id), None);
        assert!(from.exists() && !to.exists());
        assert_eq!(named(&id), None);
        fs::create_dir(&to).unwrap();
        assert!(named(&id).unwrap().starts_with("both exist"));
        fs::remove_dir(&to).unwrap();
        fs::remove_dir(&from).unwrap();
        assert!(named(&id).unwrap().starts_with("neither exists"));
        fs::remove_dir_all(&root).unwrap();
    }

    /// The loss of the writer between the two exchanges, or while the place of the
    /// lock is empty, leaves the live lock of another program in the journal.
    #[test]
    fn a_displaced_lock_goes_back_after_the_loss_of_the_writer() {
        let root = std::env::temp_dir().join(format!("bu-accounts-lost-{}", std::process::id()));
        let (etc, dir) = (root.join("etc"), root.join("etc/.account-edit-2147483646"));
        let lost = [("1", true), ("2147483645", false)];
        for (exchanged, (holder, kept)) in lost.map(|lost| [(true, lost), (false, lost)]).into_iter().flatten() {
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(EDITING), "").unwrap();
            fs::write(dir.join(PID), "2147483646").unwrap();
            let (one, two) = (dir.join(PID), dir.join(EDITING));
            let swap = || bu_sys::storage::exchange(&one, &two);
            // Nothing was ever exchanged on a file system that cannot, such as FreeBSD's UFS.
            if exchanged && swap().and_then(|()| swap()).is_err() {
                fs::remove_dir_all(&root).unwrap();
                continue;
            }
            // The first lock is taken, and the second was being taken.
            for name in &LOCKS[..if exchanged { 2 } else { 1 }] {
                fs::hard_link(dir.join(PID), etc.join(name)).unwrap();
            }
            let place = if exchanged { displaced } else { away };
            fs::write(place(&dir, &etc.join(LOCKS[1])), holder).unwrap();
            reclaim(&root, &mut no_hook).unwrap();
            assert!(!dir.exists() && !etc.join(LOCKS[0]).exists());
            let lock = fs::read(etc.join(LOCKS[1]));
            assert_eq!(lock.is_ok_and(|text| text == b"1"), kept);
            fs::remove_dir_all(&root).unwrap();
        }
    }
}
