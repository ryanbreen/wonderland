//! The changes that wait until every file of a Git patch has been read, and the backups.
//!
//! No file is touched before all of the results are there. Each new text and each backup is
//! first written under its own name, in a folder of ours beside its place. So it is the
//! file system that says whether it can hold a name, and whether two names are one.
use crate::write::{own_name, stage, Look};
use crate::{invalid, GARBAGE};
use bu_opt::Parsed;
use std::{
    cell::OnceCell,
    collections::{HashMap, HashSet},
    ffi::OsStr,
    fs, io,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

type Id = (u64, u64);
fn id_of(meta: &fs::Metadata) -> Id {
    (meta.dev(), meta.ino())
}
/// The file that a name holds, without following a link.
fn id(path: &Path) -> Option<Id> {
    path.symlink_metadata().ok().as_ref().map(id_of)
}
/// The same, if the file has no other name. Two names for it are then one entry in a
/// directory that takes no account of case.
fn only_id(path: &Path) -> Option<Id> {
    let meta = path.symlink_metadata().ok()?;
    (meta.nlink() == 1).then(|| id_of(&meta))
}
fn folder(path: &Path) -> &Path {
    path.parent().map_or(Path::new("."), or_here)
}
fn or_here(dir: &Path) -> &Path {
    if dir.as_os_str().is_empty() {
        return Path::new(".");
    }
    dir
}
fn name(path: &Path) -> io::Result<&OsStr> {
    path.file_name().ok_or_else(|| invalid(GARBAGE))
}
/// Whether two names are one entry of a directory, as README and Readme can be.
pub(crate) fn same_entry(a: &Path, b: &Path) -> io::Result<bool> {
    if a == b {
        return Ok(true);
    }
    let same = |a: Option<Id>, b: Option<Id>| a.is_some() && a == b;
    if !same(id(a), id(b)) {
        return Ok(false);
    }
    if only_id(a).is_some() {
        return Ok(true);
    }
    // They are two links of one file, or two spellings of one link.
    let above = |path| fs::metadata(folder(path)).ok().as_ref().map(id_of);
    if !same(above(a), above(b)) {
        return Ok(false);
    }
    let mut room = Room::default();
    let result = room.hold(a);
    let there = result.and_then(|place| {
        let there = place.with_file_name(name(b)?).symlink_metadata().is_ok();
        Ok(there)
    });
    room.undo();
    there
}
pub(crate) fn make_parent(path: &Path) -> io::Result<()> {
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => fs::create_dir_all(dir),
        _ => Ok(()),
    }
}
/// Remove the directories above `path` that are empty now. Return them.
fn remove_empty(path: &Path) -> Vec<PathBuf> {
    let above = path.ancestors().skip(1);
    above
        .take_while(|dir| !dir.as_os_str().is_empty() && fs::remove_dir(dir).is_ok())
        .map(Path::to_owned)
        .collect()
}
fn one_place(path: &Path) -> io::Error {
    invalid(format!("Two results have one place: {}", path.display()))
}

/// Say where the old text of a file is, when it cannot go back or go away.
fn left(file: &Path, old: &Path) {
    let (old, file) = (old.display(), file.display());
    eprintln!("patch: The text for {old} is in {file}");
}

/// The folders in which files wait, one in each directory that gets or loses some.
#[derive(Default)]
struct Room {
    /// Whether only one file waits. It needs no folder, as its name can meet no other.
    alone: bool,
    folders: HashMap<Id, PathBuf>,
    /// The files that wait, each with its place.
    ready: Vec<(PathBuf, PathBuf)>,
    /// Empty files, for places whose files stay.
    held: Vec<PathBuf>,
    /// What was done to the files in their places, in order.
    done: Vec<Step>,
    /// The directories that were made for new files.
    made: Vec<PathBuf>,
}
enum Step {
    /// An old file has left its place.
    Aside { file: PathBuf, old: PathBuf },
    /// A new file has replaced an old one, which has this second name.
    Over { file: PathBuf, target: PathBuf },
    /// A new file has come to a free place.
    Placed(PathBuf),
    /// A file has another mode than this one.
    Mode(PathBuf, fs::Permissions),
}
impl Room {
    /// Where the file for `target` waits.
    fn beside(&mut self, target: &Path) -> io::Result<PathBuf> {
        let dir = folder(target);
        let missing = dir.ancestors().take_while(|dir| {
            let above = dir.as_os_str().is_empty();
            !above && dir.symlink_metadata().is_err()
        });
        for dir in missing.collect::<Vec<_>>().into_iter().rev() {
            fs::create_dir(dir)?;
            self.made.push(dir.to_owned());
        }
        if self.alone {
            return Ok(target.with_file_name(own_name()));
        }
        let id = id_of(&fs::metadata(dir)?);
        let folder = match self.folders.get(&id) {
            Some(folder) => folder,
            None => {
                let folder = target.with_file_name(own_name());
                fs::DirBuilder::new().mode(0o700).create(&folder)?;
                self.folders.entry(id).or_insert(folder)
            }
        };
        Ok(folder.join(name(target)?))
    }
    /// Write what `target` is to hold.
    fn stage(&mut self, target: &Path, bytes: &[u8], look: Look) -> io::Result<()> {
        let place = self.beside(target)?;
        stage(&place, bytes, look)?;
        self.ready.push((place, target.to_owned()));
        Ok(())
    }
    /// Let no other file have the place of `target`.
    fn hold(&mut self, target: &Path) -> io::Result<PathBuf> {
        let place = self.beside(target)?;
        fs::File::create_new(&place)?;
        self.held.push(place.clone());
        Ok(place)
    }
    /// A free name for the old file at `path`.
    fn spare(&mut self, path: &Path) -> io::Result<PathBuf> {
        let place = self.beside(path)?;
        let mut names = std::iter::repeat_with(|| place.with_file_name(own_name()));
        let free = names.find(|place| place.symlink_metadata().is_err());
        Ok(free.unwrap_or(place))
    }
    /// Move the file at `old` out of the way.
    fn put_aside(&mut self, old: &Path) -> io::Result<()> {
        let file = self.spare(old)?;
        match fs::rename(old, &file) {
            Ok(()) => self.done.push(Step::Aside {
                file,
                old: old.to_owned(),
            }),
            // It has left under another spelling of its name.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }
    /// Move the files that wait to their places, the last one first.
    fn publish(&mut self) -> io::Result<()> {
        while let Some((file, target)) = self.ready.pop() {
            if let Err(e) = self.put(&file, &target) {
                let what = "rename to file";
                let error = crate::session::os_reason(what, target.as_os_str(), &e);
                self.ready.push((file, target));
                return Err(error);
            }
        }
        Ok(())
    }
    /// Move `file` to `target`. An old file there gets a second name first, so that it can
    /// come back. That is not needed for one file alone, as nothing can fail after it.
    fn put(&mut self, file: &Path, target: &Path) -> io::Result<()> {
        let there = target.symlink_metadata().is_ok_and(|meta| !meta.is_dir());
        if there && !self.alone {
            let old = self.spare(target)?;
            if fs::hard_link(target, &old).is_ok() {
                if let Err(e) = fs::rename(file, target) {
                    let _ = fs::remove_file(old);
                    return Err(e);
                }
                let target = target.to_owned();
                self.done.push(Step::Over { file: old, target });
                return Ok(());
            }
            // Some file systems have no second names.
            self.put_aside(target)?;
        }
        fs::rename(file, target)?;
        self.done.push(Step::Placed(target.to_owned()));
        Ok(())
    }
    fn set_mode(&mut self, target: &Path, bits: u32) -> io::Result<()> {
        let before = fs::metadata(target)?.permissions();
        fs::set_permissions(target, fs::Permissions::from_mode(bits))
            .map_err(|e| crate::session::os_reason("set mode of file", target.as_os_str(), &e))?;
        self.done.push(Step::Mode(target.to_owned(), before));
        Ok(())
    }
    /// Take back all that was done, the last step first.
    fn undo(&mut self) {
        while let Some(step) = self.done.pop() {
            match step {
                Step::Aside { file, old } | Step::Over { file, target: old } => {
                    if fs::rename(&file, &old).is_err() {
                        left(&file, &old);
                    }
                }
                Step::Placed(target) => {
                    let _ = fs::remove_file(target);
                }
                Step::Mode(target, before) => {
                    let _ = fs::set_permissions(target, before);
                }
            }
        }
        for (file, _) in self.ready.drain(..) {
            let _ = fs::remove_file(file);
        }
        self.leave();
        for dir in self.made.drain(..).rev() {
            let _ = fs::remove_dir(dir);
        }
    }
    /// Remove the old files, and return the names of those that left their places.
    fn finish(&mut self) -> io::Result<Vec<PathBuf>> {
        let mut gone = vec![];
        let mut result = Ok(());
        for step in std::mem::take(&mut self.done) {
            let (file, old) = match step {
                Step::Aside { file, old } => {
                    gone.push(old.clone());
                    (file, old)
                }
                Step::Over { file, target } => (file, target),
                Step::Placed(_) | Step::Mode(..) => continue,
            };
            if let Err(e) = fs::remove_file(&file) {
                left(&file, &old);
                result = result.and(Err(e));
            }
        }
        self.leave();
        result.map(|()| gone)
    }
    /// Remove the folders. One with an old file that could not go back stays.
    fn leave(&mut self) {
        for file in self.held.drain(..) {
            let _ = fs::remove_file(file);
        }
        for (_, folder) in self.folders.drain() {
            let _ = fs::remove_dir(folder);
        }
    }
}

/// Keeps the old contents of files.
pub(crate) struct Keeper<'a> {
    options: &'a Parsed<'a>,
    plan: bu_copy::Backup,
    quoting: bu_quote::Style,
    /// The names in the patch. No backup takes the place of these files, whose text it
    /// would replace.
    names: Vec<PathBuf>,
    /// The same as `entry` gives them.
    named: OnceCell<HashSet<String>>,
    /// The files that have their backup, and its name.
    saved: HashMap<PathBuf, Option<PathBuf>>,
    /// The backups that this run made.
    made: HashSet<Id>,
    waiting: Vec<Backup>,
}
struct Backup {
    path: PathBuf,
    text: Vec<u8>,
    look: Look,
}
impl<'a> Keeper<'a> {
    pub fn new(
        options: &'a Parsed<'a>,
        plan: bu_copy::Backup,
        quoting: bu_quote::Style,
        names: Vec<PathBuf>,
    ) -> Keeper<'a> {
        Self {
            options,
            plan,
            quoting,
            names,
            named: OnceCell::new(),
            saved: HashMap::new(),
            made: HashSet::new(),
            waiting: vec![],
        }
    }
    /// Whether the patch names the file at `path`, in this or another spelling.
    pub fn names(&self, path: &Path) -> bool {
        let named = || self.names.iter().map(|name| entry(name)).collect();
        self.named.get_or_init(named).contains(&entry(path))
    }
    /// Where to keep the old contents of `target`.
    fn place(&self, target: &Path) -> io::Result<Option<PathBuf>> {
        let value = |key| crate::session::value(self.options, key);
        let (prefix, base, suffix) = (value("prefix"), value("basename-prefix"), value("suffix"));
        if prefix.or(base).or(suffix).is_none() {
            return self.plan.name(target);
        }
        let mut name = base.map(OsStr::to_owned).unwrap_or_default();
        name.push(target.file_name().ok_or_else(|| invalid(GARBAGE))?);
        name.push(suffix.unwrap_or_default());
        let place = target.with_file_name(name);
        let mut path = prefix.map(OsStr::to_owned).unwrap_or_default();
        path.push(place);
        Ok(Some(path.into()))
    }
    /// Keep `text`, which `target` has if it `exists`. A second patch for the file finds the
    /// results of the first, so the first text stays. If that is about `another` file, which
    /// got the name since, both are kept. The result is false when nothing was kept now.
    pub fn keep(
        &mut self,
        target: &Path,
        text: &[u8],
        exists: bool,
        another: bool,
    ) -> io::Result<bool> {
        let mut path = self.place(target)?;
        let ours = |path: &&PathBuf| id(path).is_some_and(|id| self.made.contains(&id));
        let first = self.saved.get(target).map(Option::as_ref);
        let first = first.or(path.as_ref().filter(ours).map(Some));
        if let Some(first) = first {
            let same = |first| fs::read(first).is_ok_and(|kept| kept == text);
            if !another || first.is_none_or(same) {
                return Ok(false);
            }
        }
        if first.is_some() || path.as_ref().is_some_and(|path| self.names(path)) {
            path = bu_copy::Backup::Numbered.name(target)?;
        }
        if let Some(path) = path.as_ref().filter(|path| self.names(path)) {
            return Err(one_place(path));
        }
        self.saved.insert(target.to_owned(), path.clone());
        let Some(path) = path else {
            return Ok(true);
        };
        if same_entry(&path, target)? {
            return Err(invalid("backup file is the input file"));
        }
        let like = exists.then(|| fs::metadata(target)).transpose()?;
        let look = Look {
            time: like.as_ref().and_then(|meta| meta.modified().ok()),
            like,
            mode: None,
        };
        let text = text.to_vec();
        self.waiting.push(Backup { path, text, look });
        Ok(true)
    }
}
/// One name for all of the paths that lead to a place: from the root, without links, and in
/// lower case. What is missing yet stays as it is.
fn entry(path: &Path) -> String {
    let real = path.ancestors().skip(1).find_map(|dir| {
        let above = or_here(dir).canonicalize().ok()?;
        Some(above.join(path.strip_prefix(dir).ok()?))
    });
    let real = real.as_deref().unwrap_or(path);
    real.to_string_lossy().to_lowercase()
}

/// What a patch makes of one file.
pub(crate) struct Change {
    pub target: PathBuf,
    pub what: What,
    /// The old name of a file that was renamed.
    pub old: Option<PathBuf>,
    /// The target can hold a file that this part of the patch did not read.
    pub over: bool,
}
pub(crate) enum What {
    Write { bytes: Vec<u8>, look: Look },
    Mode(u32),
    Remove,
}
impl Change {
    /// The name that goes, unless another change makes a file with it.
    fn gone(&self) -> Option<&PathBuf> {
        match self.what {
            What::Remove => Some(&self.target),
            _ => self.old.as_ref(),
        }
    }
}
/// The changes that wait. The names in one Git patch are those before all of it, so
/// `a` can become `b` while `b` becomes `a`.
#[derive(Default)]
pub(crate) struct Later<'a> {
    pub keeper: Option<Keeper<'a>>,
    changes: Vec<Change>,
    /// The names that the changes make a file of.
    made: HashSet<PathBuf>,
    /// The names that go.
    gone: HashSet<PathBuf>,
    /// The files that change under their own names.
    edited: HashSet<PathBuf>,
    /// All of the files that the changes are about.
    ids: HashSet<Id>,
    /// What to say about the files that are gone, at the end.
    pub removed: Vec<Vec<u8>>,
}
impl Later<'_> {
    pub fn push(&mut self, change: Change, edits: bool) {
        for path in [Some(&change.target), change.old.as_ref()] {
            self.ids.extend(path.and_then(|path| only_id(path)));
        }
        if !matches!(change.what, What::Remove) {
            self.made.insert(change.target.clone());
        }
        self.gone.extend(change.gone().cloned());
        if edits {
            self.edited.insert(change.target.clone());
        }
        self.changes.push(change);
    }
    /// Whether a change that waits makes `path`, or removes a file in its way.
    pub fn needed(&self, path: &Path) -> bool {
        let mut above = path.ancestors().skip(1);
        !self.changes.is_empty()
            && (self.made.contains(path) || above.any(|dir| self.gone.contains(dir)))
    }
    /// Whether a change that waits makes or removes `path`.
    pub fn touches(&self, path: &Path) -> bool {
        !self.changes.is_empty()
            && (self.needed(path)
                || self.gone.contains(path)
                || only_id(path).is_some_and(|id| self.ids.contains(&id)))
    }
    /// Whether the file at `path` waits for a change that leaves it its name. One Git patch
    /// does not rename it too, so another patch starts where it is renamed.
    pub fn edits(&self, path: &Path) -> bool {
        self.edited.contains(path)
    }
    /// Make the changes and the backups, or none of them.
    pub fn flush(&mut self) -> io::Result<()> {
        let changes = std::mem::take(&mut self.changes);
        for names in [&mut self.made, &mut self.gone, &mut self.edited] {
            names.clear();
        }
        self.ids.clear();
        let Some(keeper) = &mut self.keeper else {
            return Ok(());
        };
        let mut room = Room::default();
        let backups = match make(&changes, keeper, &mut room) {
            Ok(backups) => backups,
            Err(e) => {
                room.undo();
                keeper.waiting.clear();
                return Err(e);
            }
        };
        keeper.made.extend(backups.iter().filter_map(|b| id(b)));
        for old in room.finish()? {
            // The name can belong to another file by now.
            if id(&old).is_some() {
                continue;
            }
            let quoted = |path: &Path| keeper.quoting.quote_bytes(path.as_os_str().as_bytes());
            let mut say =
                |what: &[u8], path: &Path| self.removed.push([what, &quoted(path)].concat());
            say(b"Removing file ", &old);
            for dir in remove_empty(&old) {
                say(b"Removed empty directory ", &dir);
            }
        }
        Ok(())
    }
}
/// Write all of the results, and move them to their places when they are all there. Return
/// the names of the backups.
fn make(changes: &[Change], keeper: &mut Keeper, room: &mut Room) -> io::Result<Vec<PathBuf>> {
    save(changes, keeper)?;
    let results = changes.iter().filter(|c| !matches!(c.what, What::Remove));
    room.alone = results.count() + keeper.waiting.len() <= 1;
    for change in changes {
        let target = &change.target;
        let result = match &change.what {
            What::Write { bytes, look } => room.stage(target, bytes, look.clone()),
            What::Mode(_) => room.hold(target).map(drop),
            What::Remove => Ok(()),
        };
        result.map_err(|e| unmade(target, e))?;
    }
    let mut backups = vec![];
    for Backup { path, text, look } in keeper.waiting.drain(..) {
        if fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
            return Err(invalid("not a regular file"));
        }
        room.stage(&path, &text, look)
            .map_err(|e| unmade(&path, e))?;
        backups.push(path);
    }
    for old in changes.iter().filter_map(Change::gone) {
        room.put_aside(old)?;
    }
    // The backups go first.
    room.publish()?;
    for change in changes {
        if let What::Mode(bits) = change.what {
            room.set_mode(&change.target, bits)?;
        }
    }
    Ok(backups)
}
fn unmade(path: &Path, e: io::Error) -> io::Error {
    if e.kind() == io::ErrorKind::AlreadyExists {
        return one_place(path);
    }
    crate::session::os_reason("create file", path.as_os_str(), &e)
}
/// Keep the files that others replace, unless the changes rename or delete them.
fn save(changes: &[Change], keeper: &mut Keeper) -> io::Result<()> {
    let mut gone: HashMap<Id, Vec<&PathBuf>> = HashMap::new();
    for path in changes.iter().filter_map(Change::gone) {
        if let Some(id) = id(path) {
            gone.entry(id).or_default().push(path);
        }
    }
    for change in changes.iter().filter(|c| c.over) {
        let target = &change.target;
        let What::Write { bytes, .. } = &change.what else {
            continue;
        };
        let mut goes = false;
        for path in id(target)
            .and_then(|id| gone.get(&id))
            .into_iter()
            .flatten()
        {
            goes |= same_entry(path, target)?;
        }
        if goes {
            continue;
        }
        let before = fs::read(target)?;
        if before != *bytes {
            keeper.keep(target, &before, true, true)?;
        }
    }
    Ok(())
}
